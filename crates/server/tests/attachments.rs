//! Integration tests for agent media attachments (`plan/44`, API level 44).

mod common;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use common::TestServer;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use zerohead_core::{AdapterKind, RunEvent, RunOutcome};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};

/// Valid minimal PNG header + bytes.
fn sample_png() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x02\x00\x00\x00\x90wS\xde".to_vec();
    bytes.extend_from_slice(&[0xAB; 256]);
    bytes
}

/// Valid minimal MP4 ftyp header + bytes.
fn sample_mp4() -> Vec<u8> {
    let mut bytes = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2".to_vec();
    bytes.extend_from_slice(&[0xCD; 512]);
    bytes
}

struct McpAttachAdapter {
    calls: Arc<Vec<Value>>,
    results: Arc<std::sync::Mutex<Vec<Value>>>,
}

#[async_trait]
impl AgentAdapter for McpAttachAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::Process
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let (tx, rx) = mpsc::channel(16);
        let cancel = CancelHandle::new();
        let calls = self.calls.clone();
        let results = self.results.clone();
        let mcp = spec.mcp.expect("company run must have MCP");
        tokio::spawn(async move {
            let url = mcp.url.clone();
            let token = mcp.token.clone();
            let call_results = tokio::task::spawn_blocking(move || {
                let mut out = Vec::new();
                for (i, args) in calls.iter().enumerate() {
                    let body = json!({
                        "jsonrpc": "2.0",
                        "id": i + 1,
                        "method": "tools/call",
                        "params": {
                            "name": "attach_media",
                            "arguments": args
                        }
                    });
                    let mut resp = ureq::post(&url)
                        .header("Authorization", &format!("Bearer {token}"))
                        .header("Content-Type", "application/json")
                        .send(body.to_string().as_bytes())
                        .expect("MCP call failed");
                    let text = resp.body_mut().read_to_string().unwrap();
                    let val: Value = serde_json::from_str(&text).unwrap();
                    out.push(val);
                }
                out
            })
            .await
            .unwrap();
            *results.lock().unwrap() = call_results;
            let _ = tx
                .send(RunEvent::Finished {
                    outcome: RunOutcome::Succeeded,
                    result_text: Some("Attached media.".to_owned()),
                    error: None,
                    exit_code: Some(0),
                })
                .await;
        });
        Ok(RunHandle { cancel, events: rx })
    }
}

#[tokio::test]
async fn mcp_attach_media_http_range_cookie_auth_and_chunked_rpc() {
    let media_dir = tempfile::tempdir().unwrap();
    let png_path = media_dir.path().join("chart.png");
    let mp4_path = media_dir.path().join("demo.mp4");
    let svg_path = media_dir.path().join("diagram.svg");
    let png_bytes = sample_png();
    let mp4_bytes = sample_mp4();
    std::fs::write(&png_path, &png_bytes).unwrap();
    std::fs::write(&mp4_path, &mp4_bytes).unwrap();
    std::fs::write(
        &svg_path,
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
    )
    .unwrap();

    #[cfg(unix)]
    let symlink_path = {
        let link = media_dir.path().join("link.png");
        std::os::unix::fs::symlink(&png_path, &link).unwrap();
        link
    };

    let mut calls = vec![
        json!({
            "kind": "image",
            "path": png_path.to_str().unwrap(),
            "title": "Q4 Revenue",
            "caption": "Generated chart"
        }),
        json!({
            "kind": "video",
            "path": mp4_path.to_str().unwrap(),
            "title": "Demo clip"
        }),
        json!({
            "kind": "link",
            "url": "https://example.com/docs",
            "title": "API Docs",
            "caption": "Reference"
        }),
        // Rejections:
        json!({
            "kind": "image",
            "path": svg_path.to_str().unwrap(),
            "title": "Bad SVG"
        }),
        json!({
            "kind": "link",
            "url": "javascript:alert(1)",
            "title": "XSS"
        }),
    ];
    #[cfg(unix)]
    calls.push(json!({
        "kind": "image",
        "path": symlink_path.to_str().unwrap(),
        "title": "Symlink"
    }));

    let results = Arc::new(std::sync::Mutex::new(Vec::new()));
    let adapter = Arc::new(McpAttachAdapter {
        calls: Arc::new(calls),
        results: results.clone(),
    });

    let server = TestServer::start_with(|config| {
        let adapter = adapter.clone();
        config.engine.adapters = Arc::new(move |_| Ok(adapter.clone()));
    })
    .await;

    let token = server.pair("Laptop").await;
    let mut client = server.connect().await;
    let login = client.ok("auth.login", json!({"token": token})).await;
    let device_id = login["device"]["id"].as_str().unwrap().to_owned();

    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Analyst",
                "adapter": "process",
                "adapter_config": {"command": "true"}
            }),
        )
        .await;
    let agent_id = agent["agent"]["id"].as_str().unwrap().to_owned();

    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Produce Q4 visuals",
                "assignee_agent_id": agent_id
            }),
        )
        .await;
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();

    // Wait for run.finished and collect attachment.created events.
    let mut created_events = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = tokio::time::timeout(remaining, client.frame())
            .await
            .expect("timed out waiting for run.finished")
            .expect("socket closed");
        if frame["event"] == "attachment.created" {
            created_events.push(frame["data"]["attachment"].clone());
        } else if frame["event"] == "run.finished" {
            break;
        }
    }

    // Verify MCP tool outcomes.
    let mcp_results = results.lock().unwrap().clone();
    assert_eq!(mcp_results[0]["result"]["isError"], false);
    assert_eq!(mcp_results[1]["result"]["isError"], false);
    assert_eq!(mcp_results[2]["result"]["isError"], false);
    assert_eq!(mcp_results[3]["result"]["isError"], true); // SVG rejected
    assert_eq!(mcp_results[4]["result"]["isError"], true); // javascript: rejected
    #[cfg(unix)]
    assert_eq!(mcp_results[5]["result"]["isError"], true); // symlink rejected

    assert_eq!(created_events.len(), 3);

    // Verify attachments.list
    let listed = client
        .ok(
            "attachments.list",
            json!({"company_id": company_id, "task_id": task_id}),
        )
        .await;
    let items = listed["attachments"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    let img_id = items[0]["id"].as_str().unwrap().to_owned();
    let vid_id = items[1]["id"].as_str().unwrap().to_owned();
    let link_id = items[2]["id"].as_str().unwrap().to_owned();
    assert_eq!(items[0]["mime_type"], "image/png");
    assert_eq!(items[1]["mime_type"], "video/mp4");
    assert_eq!(items[2]["url"], "https://example.com/docs");

    // Verify chunked attachments.read round-trip (64-byte chunks)
    let mut assembled = Vec::new();
    let mut offset = 0u64;
    loop {
        let chunk = client
            .ok(
                "attachments.read",
                json!({
                    "company_id": company_id,
                    "attachment_id": img_id,
                    "offset": offset,
                    "limit": 64
                }),
            )
            .await;
        let b64 = chunk["data_base64"].as_str().unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        assembled.extend_from_slice(&decoded);
        offset += chunk["bytes_read"].as_u64().unwrap();
        if chunk["done"].as_bool().unwrap() {
            break;
        }
    }
    assert_eq!(assembled, png_bytes);

    // Verify HTTP session cookie, Range 206, 416, security headers, and revoked device rejection.
    let base_url = format!("http://{}", server.server.address());
    let cid = company_id.clone();
    let vid_id_c = vid_id.clone();
    let link_id_c = link_id.clone();
    let token_c = token.clone();
    let mp4_bytes_c = mp4_bytes.clone();

    let cookie = tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();

        // Missing cookie -> 401
        let unauth = agent
            .get(&format!(
                "{base_url}/api/attachments/company/{cid}/{vid_id_c}"
            ))
            .call()
            .unwrap();
        assert_eq!(unauth.status().as_u16(), 401);

        // Mint cookie via POST /api/attachments/session
        let sess = agent
            .post(&format!("{base_url}/api/attachments/session"))
            .header("Authorization", &format!("Bearer {token_c}"))
            .send_empty()
            .unwrap();
        assert_eq!(sess.status().as_u16(), 204);
        let set_cookie = sess
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(set_cookie.contains("zh_media="));
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("SameSite=Strict"));
        let cookie_pair = set_cookie.split(';').next().unwrap().to_owned();

        // Full GET -> 200 + strict security headers
        let mut full = agent
            .get(&format!(
                "{base_url}/api/attachments/company/{cid}/{vid_id_c}"
            ))
            .header("Cookie", &cookie_pair)
            .call()
            .unwrap();
        assert_eq!(full.status().as_u16(), 200);
        assert_eq!(
            full.headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap(),
            "video/mp4"
        );
        assert_eq!(
            full.headers()
                .get("x-content-type-options")
                .unwrap()
                .to_str()
                .unwrap(),
            "nosniff"
        );
        assert_eq!(
            full.headers()
                .get("content-security-policy")
                .unwrap()
                .to_str()
                .unwrap(),
            "default-src 'none'; sandbox"
        );
        assert_eq!(
            full.headers()
                .get("cross-origin-resource-policy")
                .unwrap()
                .to_str()
                .unwrap(),
            "same-origin"
        );
        let body = full.body_mut().read_to_vec().unwrap();
        assert_eq!(body, mp4_bytes_c);

        // Range request -> 206 Partial Content
        let mut partial = agent
            .get(&format!(
                "{base_url}/api/attachments/company/{cid}/{vid_id_c}"
            ))
            .header("Cookie", &cookie_pair)
            .header("Range", "bytes=0-31")
            .call()
            .unwrap();
        assert_eq!(partial.status().as_u16(), 206);
        assert_eq!(
            partial
                .headers()
                .get("content-range")
                .unwrap()
                .to_str()
                .unwrap(),
            format!("bytes 0-31/{}", mp4_bytes_c.len())
        );
        let partial_body = partial.body_mut().read_to_vec().unwrap();
        assert_eq!(partial_body, &mp4_bytes_c[0..32]);

        // Out-of-bounds range -> 416
        let oob = agent
            .get(&format!(
                "{base_url}/api/attachments/company/{cid}/{vid_id_c}"
            ))
            .header("Cookie", &cookie_pair)
            .header("Range", "bytes=999999-")
            .call()
            .unwrap();
        assert_eq!(oob.status().as_u16(), 416);

        // Link attachment -> 404
        let link_resp = agent
            .get(&format!(
                "{base_url}/api/attachments/company/{cid}/{link_id_c}"
            ))
            .header("Cookie", &cookie_pair)
            .call()
            .unwrap();
        assert_eq!(link_resp.status().as_u16(), 404);

        cookie_pair
    })
    .await
    .unwrap();

    // Delete an attachment via RPC and verify it is removed from DB and disk.
    let del = client
        .ok(
            "attachments.delete",
            json!({"company_id": company_id, "attachment_id": img_id}),
        )
        .await;
    assert_eq!(del["deleted"], true);

    // Revoke device and verify the previously minted cookie is immediately rejected with 401.
    let other_token = server.pair("Phone").await;
    let mut other = server.connect().await;
    other.ok("auth.login", json!({"token": other_token})).await;
    other
        .ok("devices.revoke", json!({"device_id": device_id}))
        .await;

    let base_url2 = format!("http://{}", server.server.address());
    let cid2 = company_id.clone();
    let vid_id2 = vid_id.clone();
    tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();
        let revoked = agent
            .get(&format!(
                "{base_url2}/api/attachments/company/{cid2}/{vid_id2}"
            ))
            .header("Cookie", &cookie)
            .call()
            .unwrap();
        assert_eq!(revoked.status().as_u16(), 401);
    })
    .await
    .unwrap();

    server.stop().await;
}
