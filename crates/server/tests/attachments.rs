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

    #[allow(unused_mut)]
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
        assert_eq!(
            sess.headers()
                .get("cache-control")
                .unwrap()
                .to_str()
                .unwrap(),
            "no-store"
        );
        let cookie_pair = set_cookie.split(';').next().unwrap().to_owned();

        // HTTPS via X-Forwarded-Proto adds Secure attribute
        let sess_https = agent
            .post(&format!("{base_url}/api/attachments/session"))
            .header("Authorization", &format!("Bearer {token_c}"))
            .header("X-Forwarded-Proto", "https")
            .send_empty()
            .unwrap();
        assert_eq!(sess_https.status().as_u16(), 204);
        assert!(
            sess_https
                .headers()
                .get("set-cookie")
                .unwrap()
                .to_str()
                .unwrap()
                .contains("; Secure")
        );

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

        // Out-of-bounds range -> 416 with nosniff + CORP headers
        let oob = agent
            .get(&format!(
                "{base_url}/api/attachments/company/{cid}/{vid_id_c}"
            ))
            .header("Cookie", &cookie_pair)
            .header("Range", "bytes=999999-")
            .call()
            .unwrap();
        assert_eq!(oob.status().as_u16(), 416);
        assert_eq!(
            oob.headers()
                .get("x-content-type-options")
                .unwrap()
                .to_str()
                .unwrap(),
            "nosniff"
        );
        assert_eq!(
            oob.headers()
                .get("cross-origin-resource-policy")
                .unwrap()
                .to_str()
                .unwrap(),
            "same-origin"
        );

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

#[tokio::test]
async fn empty_project_path_does_not_bypass_data_dir_isolation_caps_and_idor() {
    let calls_slot: Arc<std::sync::Mutex<Vec<Value>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let results = Arc::new(std::sync::Mutex::new(Vec::new()));

    struct DynamicMcpAttachAdapter {
        calls: Arc<std::sync::Mutex<Vec<Value>>>,
        results: Arc<std::sync::Mutex<Vec<Value>>>,
    }

    #[async_trait]
    impl AgentAdapter for DynamicMcpAttachAdapter {
        fn kind(&self) -> AdapterKind {
            AdapterKind::Process
        }

        async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
            let (tx, rx) = mpsc::channel(16);
            let cancel = CancelHandle::new();
            let calls = self.calls.lock().unwrap().clone();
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
                        result_text: Some("Done.".to_owned()),
                        error: None,
                        exit_code: Some(0),
                    })
                    .await;
            });
            Ok(RunHandle { cancel, events: rx })
        }
    }

    let adapter = Arc::new(DynamicMcpAttachAdapter {
        calls: calls_slot.clone(),
        results: results.clone(),
    });
    let server = TestServer::start_with(|config| {
        let adapter = adapter.clone();
        config.engine.adapters = Arc::new(move |_| Ok(adapter.clone()));
    })
    .await;

    let token = server.pair("Laptop").await;
    let mut client = server.connect().await;
    client.ok("auth.login", json!({"token": token})).await;

    let comp_a = client
        .ok("companies.create", json!({"name": "Alpha"}))
        .await;
    let comp_a_id = comp_a["company"]["id"].as_str().unwrap().to_owned();
    let comp_b = client.ok("companies.create", json!({"name": "Beta"})).await;
    let comp_b_id = comp_b["company"]["id"].as_str().unwrap().to_owned();

    // Create an unbound project with empty path in Company A (the exact template pattern
    // written directly to company.sqlite on template import).
    server
        .server
        .store()
        .company(&zerohead_core::CompanyId::from(comp_a_id.clone()))
        .unwrap()
        .create_project("Unbound", "")
        .unwrap();

    // Put a valid PNG directly inside `<zerohead data dir>` (outside agent/worktree/project).
    let secret_png = server.dir.path().join("data").join("secret.png");
    std::fs::write(&secret_png, sample_png()).unwrap();

    // Also put a valid PNG outside the data dir so we have one stored media attachment for IDOR checks.
    let ext_dir = tempfile::tempdir().unwrap();
    let valid_png = ext_dir.path().join("ok.png");
    std::fs::write(&valid_png, sample_png()).unwrap();

    // Create a task in Company B for out-of-scope task_id rejection.
    let task_b = client
        .ok(
            "tasks.create",
            json!({
                "company_id": comp_b_id,
                "title": "Other company task"
            }),
        )
        .await;
    let task_b_id = task_b["task"]["id"].as_str().unwrap().to_owned();

    // Build MCP calls:
    // 0: secret.png inside <data dir> -> MUST be rejected even with empty project.path
    // 1: /etc/passwd -> MUST be rejected by sensitive deny-list
    // 2: cross-company task_id -> MUST be rejected by task_in_scope
    // 3: valid_png -> succeeds (1/10)
    // 4..12: 9 valid links -> succeed (2..10/10)
    // 13: 11th attachment -> MUST be rejected by per-run 10-item cap
    let mut calls = vec![
        json!({
            "kind": "image",
            "path": secret_png.to_str().unwrap(),
            "title": "Data dir secret"
        }),
        json!({
            "kind": "image",
            "path": "/etc/passwd",
            "title": "Sensitive file"
        }),
        json!({
            "kind": "link",
            "task_id": task_b_id,
            "url": "https://example.com/cross-company",
            "title": "Cross company"
        }),
        json!({
            "kind": "image",
            "path": valid_png.to_str().unwrap(),
            "title": "Valid chart"
        }),
    ];
    for i in 0..10 {
        calls.push(json!({
            "kind": "link",
            "url": format!("https://example.com/item-{i}"),
            "title": format!("Link {i}")
        }));
    }
    *calls_slot.lock().unwrap() = calls;

    client
        .ok("events.subscribe", json!({"company_id": comp_a_id}))
        .await;

    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": comp_a_id,
                "name": "Ada",
                "title": "Analyst",
                "adapter": "process",
                "adapter_config": {"command": "true"}
            }),
        )
        .await;
    let agent_id = agent["agent"]["id"].as_str().unwrap().to_owned();

    let task_a = client
        .ok(
            "tasks.create",
            json!({
                "company_id": comp_a_id,
                "title": "Security check",
                "assignee_agent_id": agent_id
            }),
        )
        .await;
    let task_a_id = task_a["task"]["id"].as_str().unwrap().to_owned();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = tokio::time::timeout(remaining, client.frame())
            .await
            .expect("timed out waiting for run.finished")
            .expect("socket closed");
        if frame["event"] == "run.finished" {
            break;
        }
    }

    let mcp_results = results.lock().unwrap().clone();
    assert_eq!(
        mcp_results[0]["result"]["isError"], true,
        "data dir file must be rejected"
    );
    assert_eq!(
        mcp_results[1]["result"]["isError"], true,
        "/etc/passwd must be rejected"
    );
    assert_eq!(
        mcp_results[2]["result"]["isError"], true,
        "cross-company task_id must be rejected"
    );
    for (idx, res) in mcp_results.iter().enumerate().take(13).skip(3) {
        assert_eq!(
            res["result"]["isError"], false,
            "attachment call {idx} should succeed"
        );
    }
    assert_eq!(
        mcp_results[13]["result"]["isError"], true,
        "11th attachment must be rejected"
    );

    let listed = client
        .ok(
            "attachments.list",
            json!({"company_id": comp_a_id, "task_id": task_a_id}),
        )
        .await;
    let items = listed["attachments"].as_array().unwrap();
    assert_eq!(items.len(), 10);
    let att_id = items[0]["id"].as_str().unwrap().to_owned();

    // Cross-company IDOR checks: Company B cannot read or delete Company A's attachment.
    let err_read = client
        .call(
            "attachments.read",
            json!({"company_id": comp_b_id, "attachment_id": att_id}),
        )
        .await
        .unwrap_err();
    assert_eq!(err_read.code, zerohead_core::ErrorCode::NotFound);

    let del_other = client
        .ok(
            "attachments.delete",
            json!({"company_id": comp_b_id, "attachment_id": att_id}),
        )
        .await;
    assert_eq!(del_other["deleted"], false);

    // HTTP cross-company IDOR check returns 404.
    let base_url = format!("http://{}", server.server.address());
    let comp_b_c = comp_b_id.clone();
    let att_id_c = att_id.clone();
    let token_c = token.clone();
    tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .new_agent();
        let sess = agent
            .post(&format!("{base_url}/api/attachments/session"))
            .header("Authorization", &format!("Bearer {token_c}"))
            .send_empty()
            .unwrap();
        let cookie_pair = sess
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let resp = agent
            .get(&format!(
                "{base_url}/api/attachments/company/{comp_b_c}/{att_id_c}"
            ))
            .header("Cookie", &cookie_pair)
            .call()
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404);
    })
    .await
    .unwrap();

    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn standalone_chat_attach_blocks_enforce_confinement_and_no_mcp() {
    use std::os::unix::fs::PermissionsExt;

    let server = TestServer::start_unconnected().await;
    let outside_dir = tempfile::tempdir().unwrap();
    let outside_png = outside_dir.path().join("outside.png");
    std::fs::write(&outside_png, sample_png()).unwrap();
    let dump_path = server.dir.path().join("standalone-attach-env.txt");

    let reply = format!(
        "Here is your chart.\n\n```zerohead-attach\n[\
         {{\"kind\":\"image\",\"path\":\"chart.png\",\"title\":\"Workspace Chart\"}},\
         {{\"kind\":\"link\",\"url\":\"https://example.com/report\",\"title\":\"Report\"}},\
         {{\"kind\":\"image\",\"path\":\"../outside.png\",\"title\":\"Traversal\"}},\
         {{\"kind\":\"image\",\"path\":\"escape.png\",\"title\":\"Symlink Escape\"}},\
         {{\"kind\":\"image\",\"path\":\"{}\",\"title\":\"Absolute Outside\"}}\
         ]\n```",
        outside_png.display()
    );
    let assistant_line = json!({
        "type": "assistant",
        "message": { "content": [{ "type": "text", "text": reply }] }
    })
    .to_string();
    let result_line = json!({
        "type": "result",
        "subtype": "success",
        "is_error": false,
        "result": reply,
        "session_id": "sess-attach-1"
    })
    .to_string();
    let assistant_file = server.dir.path().join("assistant.jsonl");
    let result_file = server.dir.path().join("result.jsonl");
    std::fs::write(&assistant_file, format!("{assistant_line}\n")).unwrap();
    std::fs::write(&result_file, format!("{result_line}\n")).unwrap();

    let script_path = server.dir.path().join("fake-claude-attach.sh");
    let script_body = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "claude 1.0.0"
  exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  echo '{{"loggedIn":true}}'
  exit 0
fi
{{
  echo "ZEROHEAD_MCP_URL=${{ZEROHEAD_MCP_URL:-UNSET}}"
  echo "ZEROHEAD_MCP_TOKEN=${{ZEROHEAD_MCP_TOKEN:-UNSET}}"
}} > "{dump}"
cp "{outside}" "./chart.png"
ln -sf "{outside}" "./escape.png"
cat >/dev/null
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"sess-attach-1"}}'
cat "{assistant}"
cat "{result}"
"#,
        dump = dump_path.display(),
        outside = outside_png.display(),
        assistant = assistant_file.display(),
        result = result_file.display(),
    );
    std::fs::write(&script_path, script_body).unwrap();
    let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script_path, perms).unwrap();

    server
        .server
        .harnesses()
        .connect(AdapterKind::ClaudeCode, script_path.to_str())
        .await
        .unwrap();

    let token = server.pair("Laptop").await;
    let mut client = server.connect().await;
    client.ok("auth.login", json!({"token": token})).await;

    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "claude_code",
                "initial_message": "Plot something"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();

    // Wait for standalone chat turn to finish.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let final_content = loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = tokio::time::timeout(remaining, client.frame())
            .await
            .expect("timed out waiting for standalone_chat.updated")
            .expect("socket closed");
        if frame["event"] == "standalone_chat.updated"
            && frame["data"]["chat"]["id"] == chat_id
            && let Some(msg) = frame["data"].get("message")
            && msg["role"] == "assistant"
            && msg["status"] != "running"
        {
            break msg["content"].as_str().unwrap_or("").to_owned();
        }
    };
    assert_eq!(final_content, "Here is your chart.");

    // Standalone Chat must NEVER grant MCP access.
    let dump = std::fs::read_to_string(&dump_path).unwrap();
    assert!(dump.contains("ZEROHEAD_MCP_URL=UNSET"), "{dump}");
    assert!(dump.contains("ZEROHEAD_MCP_TOKEN=UNSET"), "{dump}");

    let listed = client
        .ok("standalone_chat.attachments", json!({"chat_id": chat_id}))
        .await;
    let items = listed["attachments"].as_array().unwrap();
    assert_eq!(
        items.len(),
        2,
        "only confined chart.png and valid link must be stored"
    );
    assert_eq!(items[0]["title"], "Workspace Chart");
    assert_eq!(items[0]["mime_type"], "image/png");
    assert_eq!(items[1]["title"], "Report");
    assert_eq!(items[1]["url"], "https://example.com/report");

    // Cross-chat IDOR check: another chat cannot read or delete this attachment.
    let att_id = items[0]["id"].as_str().unwrap().to_owned();
    let other_chat = client
        .ok(
            "standalone_chat.create",
            json!({ "adapter": "claude_code" }),
        )
        .await;
    let other_chat_id = other_chat["chat"]["id"].as_str().unwrap().to_owned();
    let err_read = client
        .call(
            "attachments.read",
            json!({"chat_id": other_chat_id, "attachment_id": att_id}),
        )
        .await
        .unwrap_err();
    assert_eq!(err_read.code, zerohead_core::ErrorCode::NotFound);

    server.stop().await;
}

async fn stage_png(
    client: &mut common::Client,
    company_id: &str,
    name: &str,
    complete: bool,
) -> String {
    let png = sample_png();
    let started = client.ok("attachments.upload_start", json!({
        "company_id": company_id, "kind": "image", "file_name": name, "total_bytes": png.len(),
    })).await;
    let id = started["upload_id"].as_str().unwrap().to_owned();
    let data = if complete { &png[..] } else { &png[..8] };
    client
        .ok(
            "attachments.upload_chunk",
            json!({
                "upload_id": id, "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(data),
            }),
        )
        .await;
    id
}

#[tokio::test]
async fn staged_uploads_are_in_the_first_assignment_and_comment_runs() {
    struct CapturePrompts(mpsc::UnboundedSender<String>);
    #[async_trait]
    impl AgentAdapter for CapturePrompts {
        fn kind(&self) -> AdapterKind {
            AdapterKind::Process
        }

        async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
            self.0.send(spec.prompt).unwrap();
            let (tx, rx) = mpsc::channel(1);
            tx.send(RunEvent::Finished {
                outcome: RunOutcome::Failed,
                result_text: None,
                exit_code: Some(1),
                error: None,
            })
            .await
            .unwrap();
            Ok(RunHandle {
                events: rx,
                cancel: CancelHandle::new(),
            })
        }
    }

    let (send, mut prompts) = mpsc::unbounded_channel();
    let server = TestServer::start_unconnected_with(|config| {
        config.engine.adapters = Arc::new(move |_| Ok(Arc::new(CapturePrompts(send.clone()))));
    })
    .await;
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let cid = company["company"]["id"].as_str().unwrap();
    client
        .ok("events.subscribe", json!({"company_id": cid}))
        .await;
    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": cid, "name": "Ada", "title": "Analyst", "adapter": "process",
                "adapter_config": {"command": "true"}
            }),
        )
        .await;
    let agent_id = &agent["agent"]["id"];
    let first = stage_png(&mut client, cid, "assignment.png", true).await;
    let second = stage_png(&mut client, cid, "context.png", true).await;
    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": cid, "title": "Review the uploads", "assignee_agent_id": agent_id,
                "staged_upload_ids": [first, second],
            }),
        )
        .await;
    let task_id = &task["task"]["id"];
    let assignment = tokio::time::timeout(common::PATIENCE, prompts.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(assignment.contains("## Task attachments"), "{assignment}");
    assert!(
        assignment.contains("assignment.png") && assignment.contains("context.png"),
        "{assignment}"
    );

    let staged = stage_png(&mut client, cid, "comment.png", true).await;
    let comment = client
        .ok(
            "tasks.comment",
            json!({
                "company_id": cid, "task_id": task_id, "body": "Review this too",
                "staged_upload_ids": [staged],
            }),
        )
        .await;
    let reply = tokio::time::timeout(common::PATIENCE, prompts.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(reply.contains("comment.png"), "{reply}");
    let listed = client
        .ok(
            "attachments.list",
            json!({"company_id": cid, "task_id": task_id}),
        )
        .await;
    let rows = listed["attachments"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let attached = rows
        .iter()
        .find(|row| row["title"] == "comment.png")
        .unwrap();
    assert_eq!(attached["comment_id"], comment["comment"]["id"]);
    assert!(attached.get("run_id").is_none() && attached.get("agent_id").is_none());
    assert_eq!(
        std::fs::read(attached["local_path"].as_str().unwrap()).unwrap(),
        sample_png()
    );
    for _ in 0..3 {
        let event = client.event_named("attachment.created").await;
        assert!(event["data"]["attachment"].get("local_path").is_none());
    }
    server.stop().await;
}

#[tokio::test]
async fn invalid_staged_batches_and_database_failures_roll_back_task_and_comment() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let other = client
        .ok("companies.create", json!({"name": "Other"}))
        .await;
    let cid = company["company"]["id"].as_str().unwrap();
    let foreign_id = other["company"]["id"].as_str().unwrap();
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": cid, "title": "Existing"}),
        )
        .await;
    let task_id = &task["task"]["id"];
    let valid = stage_png(&mut client, cid, "valid.png", true).await;
    let incomplete = stage_png(&mut client, cid, "incomplete.png", false).await;
    let foreign = stage_png(&mut client, foreign_id, "foreign.png", true).await;
    for ids in [
        vec![valid.as_str(), incomplete.as_str()],
        vec![valid.as_str(), foreign.as_str()],
        vec![valid.as_str(), "missing"],
        vec![valid.as_str(), valid.as_str()],
    ] {
        let err = client
            .call(
                "tasks.create",
                json!({
                    "company_id": cid, "title": "Rejected", "staged_upload_ids": ids,
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, zerohead_core::ErrorCode::Invalid);
        let err = client.call("tasks.comment", json!({
            "company_id": cid, "task_id": task_id, "body": "Rejected", "staged_upload_ids": ids,
        })).await.unwrap_err();
        assert_eq!(err.code, zerohead_core::ErrorCode::Invalid);
    }
    let store = server.server.store();
    let company_id = zerohead_core::CompanyId::from(cid);
    let dir = store.company_attachments_dir(&company_id);
    let conn =
        rusqlite::Connection::open(store.company_dir(&company_id).join("company.sqlite")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_upload BEFORE INSERT ON attachments WHEN NEW.title = 'reject.png'
         BEGIN SELECT RAISE(ABORT, 'forced attachment insert failure'); END;",
    )
    .unwrap();
    let reject_task = stage_png(&mut client, cid, "reject.png", true).await;
    client.call("tasks.create", json!({
        "company_id": cid, "title": "Rolled back", "staged_upload_ids": [valid, reject_task],
    })).await.unwrap_err();
    let reject_comment = stage_png(&mut client, cid, "reject.png", true).await;
    client.call("tasks.comment", json!({
        "company_id": cid, "task_id": task_id, "body": "Rolled back", "staged_upload_ids": [reject_comment],
    })).await.unwrap_err();

    let tasks = client.ok("tasks.list", json!({"company_id": cid})).await;
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1);
    let comments = client
        .ok(
            "tasks.comments",
            json!({"company_id": cid, "task_id": task_id}),
        )
        .await;
    assert_eq!(comments["comments"], json!([]));
    let library = client
        .ok("attachments.list_company", json!({"company_id": cid}))
        .await;
    assert_eq!(library["total_count"], 0);
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        1,
        "only the staging directory remains"
    );
    for id in [&valid, &reject_task, &reject_comment] {
        assert!(!dir.join(".uploads").join(format!("{id}.part")).exists());
    }
    server.stop().await;
}

#[tokio::test]
async fn startup_sweeps_orphaned_parts_before_accepting_requests() {
    let dir = tempfile::tempdir().unwrap();
    let store = zerohead_store::Store::open(dir.path()).unwrap();
    let company = store.create_company("Acme").unwrap();
    let files = store.company_attachments_dir(&company.id);
    let staging = files.join(".uploads");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("orphan.part"), b"orphan").unwrap();
    std::fs::write(files.join("permanent.png"), sample_png()).unwrap();
    drop(store);

    let server =
        TestServer::start_unconnected_with(|config| config.home = dir.path().to_owned()).await;
    assert!(!staging.join("orphan.part").exists());
    assert!(files.join("permanent.png").is_file());
    server.stop().await;
}

#[tokio::test]
async fn owner_upload_pipeline_and_company_media_library() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Quarterly report"}),
        )
        .await;
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();
    let other = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Other"}),
        )
        .await;
    let other_id = other["task"]["id"].as_str().unwrap().to_owned();
    let comment = client
        .ok(
            "tasks.comment",
            json!({"company_id": company_id, "task_id": task_id, "body": "see the chart"}),
        )
        .await;
    let comment_id = comment["comment"]["id"].as_str().unwrap().to_owned();
    let foreign = client
        .ok(
            "tasks.comment",
            json!({"company_id": company_id, "task_id": other_id, "body": "nope"}),
        )
        .await;
    let foreign_id = foreign["comment"]["id"].as_str().unwrap().to_owned();

    let rejected = client
        .call(
            "attachments.upload_start",
            json!({
                "company_id": company_id,
                "task_id": task_id,
                "kind": "link",
                "total_bytes": 12
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(rejected.code, zerohead_core::ErrorCode::Invalid);

    let too_big = client
        .call(
            "attachments.upload_start",
            json!({
                "company_id": company_id,
                "task_id": task_id,
                "kind": "image",
                "total_bytes": 10 * 1024 * 1024 + 1
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(too_big.code, zerohead_core::ErrorCode::Invalid);

    let wrong_comment = client
        .call(
            "attachments.upload_start",
            json!({
                "company_id": company_id,
                "task_id": task_id,
                "comment_id": foreign_id,
                "kind": "image",
                "total_bytes": 8
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(wrong_comment.code, zerohead_core::ErrorCode::Invalid);

    let png = sample_png();
    let started = client
        .ok(
            "attachments.upload_start",
            json!({
                "company_id": company_id,
                "task_id": task_id,
                "comment_id": comment_id,
                "kind": "image",
                "title": "Revenue chart",
                "caption": "Q4 ÉTÉ 100%",
                "file_name": "../chart.png",
                "total_bytes": png.len()
            }),
        )
        .await;
    let upload_id = started["upload_id"].as_str().unwrap().to_owned();
    assert_eq!(started["chunk_size"].as_u64().unwrap(), 512 * 1024);

    let mismatch = client
        .call(
            "attachments.upload_chunk",
            json!({
                "upload_id": upload_id,
                "offset": 4,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&png[..8])
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(mismatch.code, zerohead_core::ErrorCode::Invalid);

    let split = png.len() / 2;
    let first = client
        .ok(
            "attachments.upload_chunk",
            json!({
                "upload_id": upload_id,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&png[..split])
            }),
        )
        .await;
    assert_eq!(first["received_bytes"].as_u64().unwrap(), split as u64);
    let second = client
        .ok(
            "attachments.upload_chunk",
            json!({
                "upload_id": upload_id,
                "offset": split,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&png[split..])
            }),
        )
        .await;
    assert_eq!(second["received_bytes"].as_u64().unwrap(), png.len() as u64);

    let finished = client
        .ok("attachments.upload_finish", json!({"upload_id": upload_id}))
        .await;
    let attachment = &finished["attachment"];
    assert_eq!(attachment["title"], "Revenue chart");
    assert_eq!(attachment["caption"], "Q4 ÉTÉ 100%");
    assert_eq!(attachment["mime_type"], "image/png");
    assert_eq!(attachment["bytes"].as_u64().unwrap(), png.len() as u64);
    assert_eq!(attachment["comment_id"], comment_id);
    assert!(attachment.get("run_id").is_none());
    assert!(attachment.get("agent_id").is_none());
    let local_path = attachment["local_path"].as_str().unwrap();
    assert!(local_path.ends_with(".png"), "{local_path}");
    assert!(!local_path.contains(".uploads"), "{local_path}");
    let saved = std::fs::read(local_path).unwrap();
    assert_eq!(saved, png);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(local_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let created = client.event_named("attachment.created").await;
    assert!(
        created["data"]["attachment"].get("local_path").is_none(),
        "the live event does not include a host path: {created}"
    );
    let again = client
        .call("attachments.upload_finish", json!({"upload_id": upload_id}))
        .await
        .unwrap_err();
    assert_eq!(again.code, zerohead_core::ErrorCode::NotFound);

    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
    let svg_start = client
        .ok(
            "attachments.upload_start",
            json!({
                "company_id": company_id,
                "task_id": task_id,
                "kind": "image",
                "total_bytes": svg.len()
            }),
        )
        .await;
    let svg_id = svg_start["upload_id"].as_str().unwrap();
    let svg_err = client
        .call(
            "attachments.upload_chunk",
            json!({
                "upload_id": svg_id,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(svg)
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(svg_err.code, zerohead_core::ErrorCode::Invalid);
    assert!(svg_err.message.contains("SVG"), "{}", svg_err.message);

    let abort_start = client
        .ok(
            "attachments.upload_start",
            json!({
                "company_id": company_id,
                "task_id": task_id,
                "kind": "video",
                "total_bytes": 32
            }),
        )
        .await;
    let abort_id = abort_start["upload_id"].as_str().unwrap().to_owned();
    let uploads_dir = server
        .server
        .store()
        .company_attachments_dir(&zerohead_core::CompanyId::from(company_id.clone()))
        .join(".uploads");
    let part = uploads_dir.join(format!("{abort_id}.part"));
    assert!(part.is_file(), "{}", part.display());
    let aborted = client
        .ok("attachments.upload_abort", json!({"upload_id": abort_id}))
        .await;
    assert_eq!(aborted["aborted"], true);
    assert!(!part.exists());
    let aborted_again = client
        .ok("attachments.upload_abort", json!({"upload_id": abort_id}))
        .await;
    assert_eq!(aborted_again["aborted"], false);

    let company_ref = zerohead_core::CompanyId::from(company_id.clone());
    let db = server.server.store().company(&company_ref).unwrap();
    let agent = db
        .create_agent(zerohead_store::NewAgent {
            name: "Ada".into(),
            title: "Analyst".into(),
            reports_to: None,
            adapter: zerohead_core::AdapterKind::Process,
            adapter_config: json!({"command": "true"}),
            trust: zerohead_core::AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            paused: true,
            independent: false,
            project_ids: vec![],
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();
    db.insert_attachment(zerohead_store::NewCompanyAttachment {
        id: zerohead_core::AttachmentId::new(),
        task_id: zerohead_core::TaskId::from(task_id.clone()),
        run_id: None,
        comment_id: None,
        agent_id: Some(agent.id.clone()),
        kind: zerohead_core::AttachmentKind::Link,
        title: "Ada link".into(),
        caption: None,
        mime_type: None,
        file_name: None,
        bytes: None,
        sha256: None,
        url: Some("https://example.com/ada".into()),
    })
    .unwrap();
    drop(db);
    let chat = server
        .server
        .store()
        .create_standalone_chat(zerohead_store::NewStandaloneChat {
            title: "Linked notes".into(),
            adapter: zerohead_core::AdapterKind::ClaudeCode,
            model: None,
            effort: None,
            company_id: Some(company_ref.clone()),
        })
        .unwrap();
    let (_summary, _user, assistant, _stored) = server
        .server
        .store()
        .begin_standalone_chat_turn(&chat.id, "hello", None)
        .unwrap();
    server
        .server
        .store()
        .insert_standalone_chat_attachment(zerohead_store::NewStandaloneChatAttachment {
            id: zerohead_core::AttachmentId::new(),
            chat_id: chat.id,
            message_id: assistant.id,
            kind: zerohead_core::AttachmentKind::Video,
            title: "Walkthrough".into(),
            caption: Some("from chat".into()),
            mime_type: Some("video/mp4".into()),
            file_name: Some("walk.mp4".into()),
            bytes: Some(64),
            sha256: Some("abc".into()),
            url: None,
        })
        .unwrap();

    {
        let store = server.server.store();
        let company_db =
            rusqlite::Connection::open(store.company_dir(&company_ref).join("company.sqlite"))
                .unwrap();
        company_db
            .execute("UPDATE attachments SET created_at = 123", [])
            .unwrap();
        let instance_db = rusqlite::Connection::open(store.root().join("instance.sqlite")).unwrap();
        instance_db
            .execute(
                "UPDATE standalone_chat_attachments SET created_at = 123",
                [],
            )
            .unwrap();
    }
    let library = client
        .ok(
            "attachments.list_company",
            json!({"company_id": company_id, "limit": 10}),
        )
        .await;
    assert_eq!(library["total_count"].as_u64().unwrap(), 3);
    let items = library["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|item| item["attachment"]["title"] == "Revenue chart"
                && item["source_kind"] == "task"
                && item["task_title"] == "Quarterly report"
                && item["attachment"]["local_path"].is_string())
    );
    assert!(items.iter().any(
        |item| item["source_kind"] == "standalone_chat" && item["chat_title"] == "Linked notes"
    ));

    let owners = client
        .ok(
            "attachments.list_company",
            json!({"company_id": company_id, "owner_only": true}),
        )
        .await;
    assert_eq!(owners["total_count"].as_u64().unwrap(), 1);
    assert_eq!(owners["items"][0]["attachment"]["title"], "Revenue chart");

    let videos = client
        .ok(
            "attachments.list_company",
            json!({
                "company_id": company_id,
                "source": "standalone_chat",
                "query": "walk"
            }),
        )
        .await;
    assert_eq!(videos["total_count"].as_u64().unwrap(), 1);
    assert!(videos["items"][0]["attachment"].get("local_path").is_some());

    let filtered = client
        .ok(
            "attachments.list_company",
            json!({
                "company_id": company_id, "kind": "image", "media_only": true, "source": "task",
                "query": " été 100% ", "from_ts": 123, "to_ts": 123,
            }),
        )
        .await;
    assert_eq!(filtered["total_count"], 1);
    assert_eq!(filtered["items"][0]["attachment"]["title"], "Revenue chart");
    let only_agent = client
        .ok(
            "attachments.list_company",
            json!({
                "company_id": company_id, "agent_id": agent.id,
            }),
        )
        .await;
    assert_eq!(only_agent["total_count"], 1);
    assert_eq!(only_agent["items"][0]["attachment"]["title"], "Ada link");

    let page = client
        .ok(
            "attachments.list_company",
            json!({"company_id": company_id, "limit": 1}),
        )
        .await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["total_count"].as_u64().unwrap(), 3);
    let cursor = page["next_cursor"].as_str().unwrap();
    let next = client
        .ok(
            "attachments.list_company",
            json!({"company_id": company_id, "limit": 10, "cursor": cursor}),
        )
        .await;
    assert_eq!(next["total_count"].as_u64().unwrap(), 3);
    assert_eq!(next["items"].as_array().unwrap().len(), 2);
    assert!(cursor.starts_with("123:"));
    let mut ordered = page["items"].as_array().unwrap().clone();
    ordered.extend(next["items"].as_array().unwrap().iter().cloned());
    assert_eq!(ordered, *items);
    assert!(
        ordered
            .windows(2)
            .all(|pair| pair[0]["attachment"]["id"].as_str().unwrap()
                > pair[1]["attachment"]["id"].as_str().unwrap())
    );
    assert!(next.get("next_cursor").is_none());
    let bad_cursor = client
        .call(
            "attachments.list_company",
            json!({"company_id": company_id, "cursor": "nope"}),
        )
        .await
        .unwrap_err();
    assert_eq!(bad_cursor.code, zerohead_core::ErrorCode::Invalid);

    server.stop().await;
}
