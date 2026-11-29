//! The `http` adapter: posts one JSON request to an HTTP(S) endpoint and reads its answer.

use std::collections::BTreeMap;

use async_trait::async_trait;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;
use url::{Host, Url};

use crate::process::truncate_to;
use crate::redact::{for_run, redact, strip_partial_secret};
use crate::{
    AdapterKind, AgentAdapter, CancelHandle, RunEvent, RunHandle, RunOutcome, RunSpec, RunnerError,
};

/// Keep this in step with [`Config`]. Named in the error when a config sets `args`.
const CONFIG_KEYS: &str = "url, headers, secrets";

/// Maximum response body size accepted from an HTTP agent (1 MiB).
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// Maximum error body snippet kept in `Finished.error` on non-2xx responses.
const ERROR_SNIPPET_CAP: usize = 4 * 1024;

pub struct Http;

/// What `RunSpec::config` may hold for this adapter.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Required `http` or `https` endpoint URL.
    url: Option<String>,
    /// Optional request headers. Values are treated as secrets and redacted from events and errors.
    headers: BTreeMap<String, String>,
    /// Extra secrets redacted from output, in addition to the MCP token and header values.
    secrets: Vec<String>,
}

struct ParsedConfig {
    url: Url,
    headers: HeaderMap,
    secrets: Vec<String>,
}

impl std::fmt::Debug for ParsedConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedConfig")
            .field("url", &self.url.as_str())
            .field("headers_count", &self.headers.len())
            .field("secrets_count", &self.secrets.len())
            .finish()
    }
}

#[derive(Serialize)]
struct RequestBody<'a> {
    run_id: &'a str,
    prompt: &'a str,
    system_append: Option<&'a str>,
    cwd: String,
    agent_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mcp: Option<RequestMcp<'a>>,
}

#[derive(Serialize)]
struct RequestMcp<'a> {
    url: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<&'a str>,
}

/// Whether zerohead may include the per-run MCP bearer token in a request to `url`.
///
/// Only `https` URLs and plain `http` loopback addresses (`localhost`, `127.0.0.0/8`, `::1`)
/// may receive the token. Plain `http` to any other host withholds the token.
pub fn may_send_token(url: &Url) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
            None => false,
        },
        _ => false,
    }
}

#[async_trait]
impl AgentAdapter for Http {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Http
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let parsed = parse_config(&spec.config)?;
        let client = reqwest::Client::builder()
            // Never follow redirects: the request body carries the per-run MCP token.
            .redirect(reqwest::redirect::Policy::none())
            // Always connect directly. A proxy named by the environment or the system is not the
            // agent the token was made for, and it would see the whole request.
            .no_proxy()
            .build()
            .map_err(|error| {
                RunnerError::InvalidConfig(format!("could not build HTTP client: {error}"))
            })?;
        let secrets = for_run(&spec, &parsed.secrets);
        let (events, receiver) = mpsc::channel(16);
        let cancel = CancelHandle::new();
        tokio::spawn(run_http(
            client,
            parsed,
            spec,
            secrets,
            events,
            cancel.clone(),
        ));
        Ok(RunHandle {
            events: receiver,
            cancel,
        })
    }
}

fn parse_config(config: &Value) -> Result<ParsedConfig, RunnerError> {
    if config.get("args").is_some() {
        return Err(RunnerError::InvalidConfig(format!(
            "free-form arguments are not supported; the config keys are {CONFIG_KEYS}"
        )));
    }
    if config.is_null() {
        return Err(RunnerError::InvalidConfig(
            "`url` is required for the http adapter".to_owned(),
        ));
    }
    let config = Config::deserialize(config)
        .map_err(|error| RunnerError::InvalidConfig(error.to_string()))?;
    let Some(raw_url) = config.url.as_deref() else {
        return Err(RunnerError::InvalidConfig(
            "`url` is required for the http adapter".to_owned(),
        ));
    };
    let raw_url = raw_url.trim();
    if raw_url.is_empty() {
        return Err(RunnerError::InvalidConfig(
            "`url` must not be empty".to_owned(),
        ));
    }
    let url = Url::parse(raw_url)
        .map_err(|error| RunnerError::InvalidConfig(format!("invalid `url`: {error}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(RunnerError::InvalidConfig(format!(
            "`url` scheme `{}` must be `http` or `https`",
            url.scheme()
        )));
    }
    if url.host().is_none() {
        return Err(RunnerError::InvalidConfig(
            "`url` must include a host".to_owned(),
        ));
    }
    let mut headers = HeaderMap::new();
    let mut secrets = config.secrets;
    for (name, value) in config.headers {
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| RunnerError::InvalidConfig(format!("invalid header name `{name}`")))?;
        // Never echo the header value in errors: header values are secrets.
        let header_value = HeaderValue::from_str(&value).map_err(|_| {
            RunnerError::InvalidConfig(format!("invalid header value for `{name}`"))
        })?;
        headers.insert(header_name, header_value);
        secrets.push(value);
    }
    Ok(ParsedConfig {
        url,
        headers,
        secrets,
    })
}

fn build_request_body(
    spec: &RunSpec,
    url: &Url,
) -> Result<(String, Option<String>), serde_json::Error> {
    let send_token = may_send_token(url);
    let mcp = spec.mcp.as_ref().map(|mcp| RequestMcp {
        url: &mcp.url,
        token: send_token.then_some(mcp.token.as_str()),
    });
    let warning = (spec.mcp.is_some() && !send_token).then(|| {
        "MCP token withheld: plain http to a non-loopback host does not receive the bearer \
         token; use https or a loopback address"
            .to_owned()
    });
    let payload = RequestBody {
        run_id: &spec.run_id,
        prompt: &spec.prompt,
        system_append: spec.system_append.as_deref(),
        cwd: spec.cwd.to_string_lossy().into_owned(),
        agent_id: &spec.agent_id,
        task_id: spec.task_id.as_deref(),
        mcp,
    };
    Ok((serde_json::to_string(&payload)?, warning))
}

async fn run_http(
    client: reqwest::Client,
    parsed: ParsedConfig,
    spec: RunSpec,
    secrets: Vec<String>,
    events: mpsc::Sender<RunEvent>,
    cancel: CancelHandle,
) {
    let (body, warning) = match build_request_body(&spec, &parsed.url) {
        Ok(built) => built,
        Err(error) => {
            let _ = events
                .send(RunEvent::Finished {
                    outcome: RunOutcome::Failed,
                    exit_code: None,
                    result_text: None,
                    error: Some(redact(
                        &format!("could not encode request body: {error}"),
                        &secrets,
                    )),
                })
                .await;
            return;
        }
    };
    if let Some(line) = warning {
        let _ = events.send(RunEvent::Stderr { line }).await;
    }

    let request = execute_request(&client, parsed.url, parsed.headers, body, &secrets);
    let finished = tokio::select! {
        outcome = request => match outcome {
            Ok(result_text) => {
                let result_text = result_text.map(|text| redact(&text, &secrets));
                if let Some(text) = &result_text {
                    let _ = events.send(RunEvent::Text { text: text.clone() }).await;
                }
                RunEvent::Finished {
                    outcome: RunOutcome::Succeeded,
                    exit_code: None,
                    result_text,
                    error: None,
                }
            }
            Err(error) => RunEvent::Finished {
                outcome: RunOutcome::Failed,
                exit_code: None,
                result_text: None,
                error: Some(redact(&error, &secrets)),
            },
        },
        () = cancel.cancelled() => RunEvent::Finished {
            outcome: RunOutcome::Cancelled,
            exit_code: None,
            result_text: None,
            error: Some("cancelled".to_owned()),
        },
        () = events.closed() => return,
        () = tokio::time::sleep(spec.timeout) => RunEvent::Finished {
            outcome: RunOutcome::TimedOut,
            exit_code: None,
            result_text: None,
            error: Some(format!("timed out after {} s", spec.timeout.as_secs())),
        },
    };
    let _ = events.send(finished).await;
}

async fn execute_request(
    client: &reqwest::Client,
    url: Url,
    headers: HeaderMap,
    body: String,
    secrets: &[String],
) -> Result<Option<String>, String> {
    let mut request = client.post(url);
    if !headers.contains_key(CONTENT_TYPE) {
        request = request.header(CONTENT_TYPE, "application/json");
    }
    let mut response = request
        .headers(headers)
        .body(body)
        .send()
        .await
        .map_err(|error| format!("HTTP request failed: {error}"))?;

    let status = response.status();
    if status.is_redirection() {
        return Err(format!("HTTP {} redirect not followed", status.as_u16()));
    }
    if !status.is_success() {
        let snippet = error_snippet(&mut response, secrets).await;
        let snippet = snippet.trim();
        return if snippet.is_empty() {
            Err(format!("HTTP {}", status.as_u16()))
        } else {
            Err(format!("HTTP {}: {snippet}", status.as_u16()))
        };
    }

    if response
        .content_length()
        .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
    {
        return Err("response exceeded 1 MiB limit".to_owned());
    }
    let body_text = read_bounded_body(&mut response, MAX_RESPONSE_BYTES).await?;
    Ok(extract_result(body_text))
}

async fn read_bounded_body(
    response: &mut reqwest::Response,
    limit: usize,
) -> Result<String, String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("failed reading HTTP response: {error}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err("response exceeded 1 MiB limit".to_owned());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The start of a non-2xx body, safe to store. It reads a little past the cap so that a secret
/// that starts inside the cap is whole when it is replaced. See [`snippet_text`] for the rest.
async fn error_snippet(response: &mut reqwest::Response, secrets: &[String]) -> String {
    let longest = secrets.iter().map(String::len).max().unwrap_or(0);
    let limit = ERROR_SNIPPET_CAP + longest;
    let mut bytes = Vec::new();
    let mut cut = false;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let take = chunk.len().min(limit - bytes.len());
                bytes.extend_from_slice(&chunk[..take]);
                if bytes.len() >= limit {
                    cut = true;
                    break;
                }
            }
            Ok(None) => break,
            // A broken connection ends the body early too, possibly inside a secret.
            Err(_) => {
                cut = true;
                break;
            }
        }
    }
    snippet_text(&bytes, cut, secrets)
}

/// Turns the bytes read from an error body into the text that is stored. Every cut is followed
/// by the removal of a partial secret at the cut, whatever the length is afterwards: `cut` says
/// the read stopped early (before redaction), and the cap cuts after redaction.
fn snippet_text(bytes: &[u8], cut: bool, secrets: &[String]) -> String {
    let mut text = String::from_utf8_lossy(bytes).into_owned();
    if cut {
        strip_partial_secret(&mut text, secrets);
    }
    let mut text = redact(&text, secrets);
    if text.len() > ERROR_SNIPPET_CAP {
        truncate_to(&mut text, ERROR_SNIPPET_CAP);
        strip_partial_secret(&mut text, secrets);
    }
    text
}

/// Parses a 2xx body: if it is a JSON object with a string `result`, returns that string;
/// otherwise returns the raw body text (or `None` if empty).
fn extract_result(body: String) -> Option<String> {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&body)
        && let Some(result) = map.get("result").and_then(Value::as_str)
    {
        return (!result.is_empty()).then(|| result.to_owned());
    }
    (!body.is_empty()).then_some(body)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn url_is_required_and_validated() {
        for bad in [
            json!(null),
            json!({}),
            json!({"url": ""}),
            json!({"url": "not a url"}),
            json!({"url": "ftp://example.com/agent"}),
            json!({"url": "file:///tmp/agent"}),
        ] {
            let err = parse_config(&bad).unwrap_err().to_string();
            assert!(err.contains("url"), "{bad}: {err}");
            assert!(err.contains("invalid adapter config"), "{bad}: {err}");
        }

        let err = parse_config(&json!({"url": "https://example.com", "args": ["--x"]}))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("free-form arguments are not supported"),
            "{err}"
        );
        for key in ["url", "headers", "secrets"] {
            assert!(err.contains(key), "{key} missing from {err}");
        }

        let err = parse_config(&json!({"url": "https://example.com", "typo": true}))
            .unwrap_err()
            .to_string();
        assert!(err.contains("typo"), "{err}");

        // Invalid header value must not leak the secret value in the error.
        let secret = "super-secret\r\ninjection";
        let err = parse_config(&json!({
            "url": "https://example.com",
            "headers": {"Authorization": secret},
        }))
        .unwrap_err()
        .to_string();
        assert!(!err.contains("super-secret"), "{err}");
        assert!(err.contains("Authorization"), "{err}");

        let ok = parse_config(&json!({
            "url": "https://example.com/run",
            "headers": {"Authorization": "Bearer abcdefgh123456"},
        }))
        .unwrap();
        assert_eq!(ok.url.as_str(), "https://example.com/run");
        assert!(ok.secrets.iter().any(|s| s == "Bearer abcdefgh123456"));
        assert!(parse_config(&Value::Null).is_err());
    }

    #[test]
    fn token_send_policy_allows_only_https_and_loopback() {
        let allowed = [
            "https://agent.example.com/run",
            "https://192.168.1.50:8443/run",
            "http://127.0.0.1:8080/run",
            "http://127.0.0.2/run",
            "http://[::1]:8080/run",
            "http://localhost:8080/run",
            "http://LOCALHOST/run",
        ];
        for raw in allowed {
            let url = Url::parse(raw).unwrap();
            assert!(may_send_token(&url), "should allow token for {raw}");
        }

        let withheld = [
            "http://agent.example.com/run",
            "http://192.168.1.50:8080/run",
            "http://10.0.0.1/run",
            "http://[::2]:8080/run",
            "http://localhost.evil.com/run",
            "http://evil-localhost/run",
        ];
        for raw in withheld {
            let url = Url::parse(raw).unwrap();
            assert!(!may_send_token(&url), "must withhold token for {raw}");
        }
    }

    #[test]
    fn a_cut_read_never_keeps_part_of_a_secret_whatever_redaction_leaves() {
        for secret in [
            "sekret-mcp-token-9f3c".to_owned(),
            "7f3a9c1e5b2d48a0".repeat(4),
            "Bearer top-secret-api-key-9f3c".to_owned(),
        ] {
            let secrets = [secret.clone()];
            // Whole copies shrink the text well under the cap; the last copy is cut mid-way.
            let body = format!("{secret} x {secret} x {}", &secret[..secret.len() - 3]);
            let text = snippet_text(body.as_bytes(), true, &secrets);
            assert_eq!(text, "[redacted] x [redacted] x ");
            // Not cut: a text that merely ends like the start of a secret is left alone.
            let text = snippet_text(body.as_bytes(), false, &secrets);
            assert!(text.ends_with(&secret[..secret.len() - 3]), "{text}");
        }
    }

    #[test]
    fn result_extraction_handles_json_result_plain_text_and_empty() {
        assert_eq!(
            extract_result(r#"{"result":"all done","extra":1}"#.into()),
            Some("all done".into())
        );
        assert_eq!(
            extract_result(r#"{"status":"ok"}"#.into()),
            Some(r#"{"status":"ok"}"#.into())
        );
        assert_eq!(
            extract_result("plain text".into()),
            Some("plain text".into())
        );
        assert_eq!(extract_result(String::new()), None);
    }

    #[test]
    fn non_loopback_plain_http_withholds_the_token_and_warns() {
        let spec = RunSpec {
            run_id: "r1".into(),
            agent_id: "agent-1".into(),
            task_id: Some("task-1".into()),
            adapter: AdapterKind::Http,
            config: json!({"url": "http://example.com/agent"}),
            cwd: std::path::PathBuf::from("/work"),
            prompt: "hello".into(),
            system_append: Some("extra".into()),
            mcp: Some(crate::McpEndpoint {
                url: "http://127.0.0.1:4747/mcp".into(),
                token: "sekret-token-should-not-leak".into(),
            }),
            env: Vec::new(),
            resume_session: None,
            timeout: std::time::Duration::from_secs(30),
        };
        let remote_http = Url::parse("http://example.com/agent").unwrap();
        let (body, warning) = build_request_body(&spec, &remote_http).unwrap();
        assert!(!body.contains("sekret-token-should-not-leak"), "{body}");
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["agent_id"], "agent-1");
        assert_eq!(parsed["task_id"], "task-1");
        assert_eq!(parsed["mcp"]["url"], "http://127.0.0.1:4747/mcp");
        assert!(parsed["mcp"].get("token").is_none(), "{parsed}");
        assert!(warning.as_deref().is_some_and(|w| w.contains("withheld")));

        let remote_https = Url::parse("https://example.com/agent").unwrap();
        let (body, warning) = build_request_body(&spec, &remote_https).unwrap();
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["mcp"]["token"], "sekret-token-should-not-leak");
        assert!(warning.is_none());
    }

    #[test]
    fn a_run_without_a_task_sends_the_agent_id_and_no_task_id() {
        let mut spec = RunSpec {
            run_id: "r1".into(),
            agent_id: "agent-1".into(),
            task_id: None,
            adapter: AdapterKind::Http,
            config: json!({"url": "https://example.com/agent"}),
            cwd: std::path::PathBuf::from("/work"),
            prompt: "hello".into(),
            system_append: None,
            mcp: None,
            env: Vec::new(),
            resume_session: None,
            timeout: std::time::Duration::from_secs(30),
        };
        let url = Url::parse("https://example.com/agent").unwrap();
        let (body, _) = build_request_body(&spec, &url).unwrap();
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["agent_id"], "agent-1");
        assert!(parsed.get("task_id").is_none(), "{parsed}");
        spec.task_id = Some("task-9".into());
        let (body, _) = build_request_body(&spec, &url).unwrap();
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["task_id"], "task-9");
    }
}
