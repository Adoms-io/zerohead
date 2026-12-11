//! The owner's OpenRouter API key (`plan/15`): checking it with OpenRouter, and sealing it.
//!
//! zerohead itself only asks OpenRouter whether a key is good (`GET /api/v1/key`); the agents'
//! own tools (Pi, OpenCode) talk to OpenRouter with it. The address is fixed: a release build
//! has no way to send the key anywhere else. Only the `test-support` feature adds
//! [`OpenRouterClient::for_test`], for a stand-in on loopback.

use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderValue};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{Limits, Secret, SecretKey, VaultError};

const OPENROUTER_BASE_URL: &str = "https://openrouter.ai";
/// What the key is sealed to in `instance.sqlite`.
const KEY_CONTEXT: [&str; 2] = ["instance", "openrouter_key"];
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 64 * 1024;
/// Maximum response body size for `GET /api/v1/models` (4 MiB).
const MAX_MODELS_BODY: usize = 4 * 1024 * 1024;
/// The longest key zerohead accepts (OpenRouter's are about 70 characters).
const MAX_KEY_LEN: usize = 1024;

/// One model entry returned by OpenRouter's `GET /api/v1/models` (`plan/30`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRouterModel {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub context_length: Option<u32>,
    pub supports_reasoning: bool,
}

/// What OpenRouter said of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    /// OpenRouter knows the key.
    Accepted,
    /// OpenRouter refused it (401 or 403).
    Refused,
    /// No answer that says either: a timeout, a 429, a 5xx, a body that is not OpenRouter's.
    Unreachable,
}

/// Why a typed key cannot be a key, or `None` when it can.
pub fn openrouter_key_problem(key: &str) -> Option<&'static str> {
    if key.len() < crate::MIN_SECRET_LEN || key.len() > MAX_KEY_LEN {
        return Some("an OpenRouter key is 8 to 1024 characters");
    }
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("an OpenRouter key has no spaces or line breaks");
    }
    None
}

/// Seals a key for `instance.sqlite`.
pub fn seal_openrouter_key(key: &SecretKey, secret: &Secret) -> Result<String, VaultError> {
    crate::seal(key, &KEY_CONTEXT, secret)
}

/// Opens the sealed key, only to put it in a run's environment.
pub fn open_openrouter_key(key: &SecretKey, sealed: &str) -> Result<Zeroizing<String>, VaultError> {
    let secret = crate::open(key, &KEY_CONTEXT, sealed)?;
    Ok(Zeroizing::new(secret.expose().to_owned()))
}

/// Opens the sealed key as a [`Secret`], to check it with OpenRouter.
pub fn open_openrouter_secret(key: &SecretKey, sealed: &str) -> Result<Secret, VaultError> {
    crate::open(key, &KEY_CONTEXT, sealed)
}

#[derive(Clone, Debug)]
pub struct OpenRouterClient {
    http: reqwest::Client,
    base_url: String,
}

impl OpenRouterClient {
    pub fn new(limits: &Limits) -> Result<Self, String> {
        let http = crate::upstream::http_client(limits).map_err(|e| e.to_string())?;
        Ok(Self {
            http,
            base_url: OPENROUTER_BASE_URL.to_owned(),
        })
    }

    #[cfg(feature = "test-support")]
    pub fn for_test(base_url: String, limits: &Limits) -> Result<Self, String> {
        let mut client = Self::new(limits)?;
        client.base_url = base_url.trim_end_matches('/').to_owned();
        Ok(client)
    }

    /// Asks OpenRouter about the key. The answer's `label`, which can hold part of the key, is
    /// never read.
    pub async fn check_key(&self, key: &Secret, cancel: &CancellationToken) -> KeyCheck {
        let Ok(mut bearer) = HeaderValue::from_str(&format!("Bearer {}", key.expose())) else {
            return KeyCheck::Refused;
        };
        bearer.set_sensitive(true);
        let request = self
            .http
            .get(format!("{}/api/v1/key", self.base_url))
            .header(AUTHORIZATION, bearer)
            .header(ACCEPT, "application/json")
            .timeout(TIMEOUT);
        let work = async {
            let mut response = request.send().await.ok()?;
            let status = response.status().as_u16();
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.ok()? {
                if body.len() + chunk.len() > MAX_BODY {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            Some((status, body))
        };
        let answer = tokio::select! {
            () = cancel.cancelled() => None,
            answer = tokio::time::timeout(TIMEOUT, work) => answer.ok().flatten(),
        };
        match answer {
            Some((401 | 403, _)) => KeyCheck::Refused,
            Some((200, body))
                if serde_json::from_slice::<Value>(&body).is_ok_and(|v| v["data"].is_object()) =>
            {
                KeyCheck::Accepted
            }
            _ => KeyCheck::Unreachable,
        }
    }

    /// Fetches the public OpenRouter model catalog (`GET /api/v1/models`), capped at 10 seconds and
    /// 4 MiB. Never sends an API key or `Authorization` header.
    pub async fn list_models(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<OpenRouterModel>, String> {
        let request = self
            .http
            .get(format!("{}/api/v1/models", self.base_url))
            .header(ACCEPT, "application/json")
            .timeout(TIMEOUT);
        let work = async {
            let mut response = request
                .send()
                .await
                .map_err(|_| "could not reach OpenRouter".to_owned())?;
            let status = response.status();
            if !status.is_success() {
                return Err(format!("OpenRouter returned HTTP {}", status.as_u16()));
            }
            let mut body = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| "OpenRouter closed the connection early".to_owned())?
            {
                if body.len() + chunk.len() > MAX_MODELS_BODY {
                    return Err("OpenRouter model list exceeded 4 MiB".to_owned());
                }
                body.extend_from_slice(&chunk);
            }
            parse_openrouter_models(&body)
        };
        tokio::select! {
            () = cancel.cancelled() => Err("OpenRouter model fetch was cancelled".to_owned()),
            res = tokio::time::timeout(TIMEOUT, work) => match res {
                Ok(inner) => inner,
                Err(_) => Err("OpenRouter model fetch timed out".to_owned()),
            },
        }
    }
}

/// Parses OpenRouter's `GET /api/v1/models` JSON payload.
pub fn parse_openrouter_models(body: &[u8]) -> Result<Vec<OpenRouterModel>, String> {
    let parsed: Value = serde_json::from_slice(body)
        .map_err(|_| "OpenRouter returned invalid JSON for models".to_owned())?;
    let data = parsed
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "OpenRouter models response had no data array".to_owned())?;
    let mut out = Vec::with_capacity(data.len());
    for item in data {
        let Some(id) = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_owned();
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let context_length = item
            .get("context_length")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let supports_reasoning = item
            .get("supported_parameters")
            .and_then(Value::as_array)
            .is_some_and(|params| {
                params.iter().any(|p| {
                    p.as_str() == Some("reasoning") || p.as_str() == Some("include_reasoning")
                })
            });
        out.push(OpenRouterModel {
            id: id.to_owned(),
            name,
            description,
            context_length,
            supports_reasoning,
        });
    }
    if out.is_empty() {
        return Err("OpenRouter returned an empty model list".to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn list_models_parses_reasoning_and_context_length_without_authorization() {
        let saw_auth = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_auth_route = saw_auth.clone();
        let app = Router::new().route(
            "/api/v1/models",
            get(move |headers: axum::http::HeaderMap| {
                let saw_auth = saw_auth_route.clone();
                async move {
                    if headers.contains_key(axum::http::header::AUTHORIZATION) {
                        saw_auth.store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    r#"{
                        "data": [
                            {
                                "id": "anthropic/claude-sonnet-5.5",
                                "name": "Anthropic: Claude Sonnet 5.5",
                                "description": "Fast reasoning model",
                                "context_length": 200000,
                                "supported_parameters": ["temperature", "reasoning"]
                            },
                            {
                                "id": "meta-llama/llama-3.3-70b",
                                "name": "Meta: Llama 3.3 70B",
                                "context_length": 131072,
                                "supported_parameters": ["temperature"]
                            }
                        ]
                    }"#
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = OpenRouterClient::for_test(format!("http://{addr}"), &Limits::default())
            .expect("client");
        let models = client
            .list_models(&CancellationToken::new())
            .await
            .expect("models");
        assert!(
            !saw_auth.load(std::sync::atomic::Ordering::SeqCst),
            "public /api/v1/models fetch must never send an Authorization header"
        );
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "anthropic/claude-sonnet-5.5");
        assert_eq!(models[0].name, "Anthropic: Claude Sonnet 5.5");
        assert_eq!(models[0].context_length, Some(200_000));
        assert!(models[0].supports_reasoning);
        assert!(!models[1].supports_reasoning);

        server.abort();
    }
}
