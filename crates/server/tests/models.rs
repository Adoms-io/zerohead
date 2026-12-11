//! Model discovery, caching, coalesced refreshes, fallback preservation, and OpenRouter model
//! listing over `/ws` (`plan/30`, API level 32). Nothing here runs real CLIs or contacts the
//! internet.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::{Router, routing::get};
use common::TestServer;
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[cfg(unix)]
fn write_executable(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

#[tokio::test]
async fn harness_models_returns_curated_fallbacks_when_unconnected() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;

    let res = client.ok("harness.models", json!({})).await;
    let catalogs = res["catalogs"].as_array().unwrap();
    assert_eq!(catalogs.len(), 5);
    for cat in catalogs {
        assert_eq!(cat["source"], "fallback");
        assert!(!cat["models"].as_array().unwrap().is_empty());
    }

    let claude = client
        .ok("harness.models", json!({"harness": "claude_code"}))
        .await;
    let claude_models = claude["catalogs"][0]["models"].as_array().unwrap();
    assert_eq!(claude_models[0]["id"], "opus");
    assert_eq!(claude_models[0]["label"], "Claude Opus");
    assert!(claude_models[0]["is_default"].as_bool().unwrap());

    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn connect_discovers_models_caches_them_and_preserves_discovered_on_failure() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;

    let bin_dir = server.dir.path().join("standin-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let counter_file = bin_dir.join("discover.count");
    let fail_flag = bin_dir.join("fail.flag");
    let claude_bin = bin_dir.join("claude");

    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    echo "2.1.345 (Claude Code)"
    exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
    echo '{{"loggedIn": true}}'
    exit 0
fi
echo 1 >> "{counter}"
if [ -f "{fail}" ]; then
    echo "auth failed with sk-ant-api03-supersecret123456" >&2
    exit 1
fi
read -r _line
printf '%s\n' '{{"type":"control_response","response":{{"subtype":"success","request_id":"init-1","response":{{"claude_code_version":"2.1.345","account":{{"email":"owner@example.com","subscriptionType":"Claude Max"}},"models":[{{"value":"default","resolvedModel":"claude-opus-5-5","displayName":"Default (recommended)"}},{{"value":"opus","resolvedModel":"claude-opus-5-5","displayName":"Opus 5.5","supportsEffort":true,"supportedEffortLevels":["low","medium","high","xhigh","max"]}},{{"value":"claude-haiku-4-5-20251001","displayName":"Haiku 4.5","overflow":true}}]}}}}}}'
"#,
        counter = counter_file.display(),
        fail = fail_flag.display(),
    );
    write_executable(&claude_bin, &script);

    // Connecting triggers automatic discovery without spending tokens.
    let connected = client
        .ok(
            "harness.connect",
            json!({
                "harness": "claude_code",
                "path": claude_bin.to_string_lossy(),
            }),
        )
        .await;
    assert_eq!(connected["harness"]["state"], "connected");

    // Reading without refresh returns the cached discovered models without re-running the CLI.
    let before = std::fs::read_to_string(&counter_file)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(before, 1);

    let cached = client
        .ok("harness.models", json!({"harness": "claude_code"}))
        .await;
    let cat = &cached["catalogs"][0];
    assert_eq!(cat["source"], "discovered");
    assert_eq!(cat["account_note"], "Claude Max");
    assert!(cat["fetched_at"].as_i64().is_some());
    assert!(cat.get("problem").is_none());
    let models = cat["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["id"], "opus");
    assert_eq!(models[0]["label"], "Claude Opus 5.5");
    assert_eq!(models[0]["is_default"], true);
    assert_eq!(models[1]["id"], "claude-haiku-4-5-20251001");
    assert_eq!(models[1]["secondary"], true);
    assert!(models[1].get("effort_levels").is_none());

    let after_read = std::fs::read_to_string(&counter_file)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(after_read, 1, "cached read must not run the CLI");

    // When a refresh fails, previously discovered models are preserved and secrets are scrubbed.
    std::fs::write(&fail_flag, "1").unwrap();
    let refreshed = client
        .ok(
            "harness.models",
            json!({"harness": "claude_code", "refresh": true}),
        )
        .await;
    let cat = &refreshed["catalogs"][0];
    assert_eq!(cat["source"], "discovered");
    assert_eq!(cat["models"].as_array().unwrap().len(), 2);
    let problem = cat["problem"].as_str().expect("problem should be recorded");
    assert!(
        !problem.contains("sk-ant-api03"),
        "secret leaked: {problem}"
    );
    assert!(problem.contains("[redacted]"), "{problem}");

    // Disconnecting the harness clears its cached model catalog so stale account models don't linger.
    client
        .ok("harness.disconnect", json!({"harness": "claude_code"}))
        .await;
    let after_disconnect = client
        .ok("harness.models", json!({"harness": "claude_code"}))
        .await;
    assert_eq!(after_disconnect["catalogs"][0]["source"], "fallback");

    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_harness_refreshes_coalesce_to_one_probe() {
    let server = TestServer::start_unconnected().await;
    let mut c1 = server.client().await;
    let mut c2 = server.client().await;

    let bin_dir = server.dir.path().join("coalesce-bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let counter_file = bin_dir.join("cursor.count");
    let cursor_bin = bin_dir.join("cursor-agent");

    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    echo "2026.11.22"
    exit 0
fi
if [ "$1" = "status" ]; then
    echo "Logged in as user"
    exit 0
fi
if [ "$1" = "about" ]; then
    echo "Subscription Tier   Premium"
    exit 0
fi
if [ "$1" = "models" ]; then
    echo 1 >> "{counter}"
    sleep 0.25
    printf 'Available models\n\nauto - Auto (current, default)\ngpt-5.3-codex-low - Codex 5.3 Low\ngpt-5.3-codex-high - Codex 5.3 High\ngpt-5.3-codex-high-fast - Codex 5.3 High Fast\n'
    exit 0
fi
exit 0
"#,
        counter = counter_file.display(),
    );
    write_executable(&cursor_bin, &script);

    // Connect cursor first (runs 1 probe).
    c1.ok(
        "harness.connect",
        json!({"harness": "cursor", "path": cursor_bin.to_string_lossy()}),
    )
    .await;
    // Reset counter before testing concurrent refreshes.
    std::fs::write(&counter_file, "").unwrap();

    let (r1, r2) = tokio::join!(
        c1.ok(
            "harness.models",
            json!({"harness": "cursor", "refresh": true})
        ),
        c2.ok(
            "harness.models",
            json!({"harness": "cursor", "refresh": true})
        ),
    );
    assert_eq!(r1["catalogs"][0]["source"], "discovered");
    assert_eq!(r2["catalogs"][0]["source"], "discovered");
    assert_eq!(r1["catalogs"][0]["account_note"], "Cursor Premium");

    let probes = std::fs::read_to_string(&counter_file)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(probes, 1, "concurrent refreshes should coalesce");

    server.stop().await;
}

#[tokio::test]
async fn openrouter_models_fetches_from_standin_caches_and_preserves_on_failure() {
    let fail = Arc::new(AtomicUsize::new(0));
    let saw_auth = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fail_route = fail.clone();
    let saw_auth_route = saw_auth.clone();
    let app = Router::new()
        .route(
            "/api/v1/key",
            get(|| async { (axum::http::StatusCode::OK, r#"{"data":{"label":"ok"}}"#) }),
        )
        .route(
            "/api/v1/models",
            get(move |headers: axum::http::HeaderMap| {
                let fail = fail_route.clone();
                let saw_auth = saw_auth_route.clone();
                async move {
                    if headers.contains_key(axum::http::header::AUTHORIZATION) {
                        saw_auth.store(true, Ordering::SeqCst);
                    }
                    if fail.load(Ordering::SeqCst) != 0 {
                        return (
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            "upstream down".to_owned(),
                        );
                    }
                    (
                        axum::http::StatusCode::OK,
                        r#"{
                            "data": [
                                {
                                    "id": "anthropic/claude-sonnet-5.5",
                                    "name": "Anthropic: Claude Sonnet 5.5",
                                    "context_length": 200000,
                                    "supported_parameters": ["reasoning"]
                                },
                                {
                                    "id": "meta-llama/llama-3.3-70b",
                                    "name": "Meta: Llama 3.3 70B",
                                    "context_length": 131072,
                                    "supported_parameters": ["temperature"]
                                }
                            ]
                        }"#
                        .to_owned(),
                    )
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let standin = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let server = TestServer::start().await;
    server
        .server
        .point_openrouter_at(&format!("http://{addr}"))
        .unwrap();
    let mut client = server.client().await;

    // Initial read returns curated fallback.
    let initial: Value = client.ok("openrouter.models", json!({})).await;
    assert_eq!(initial["source"], "fallback");
    assert!(!initial["models"].as_array().unwrap().is_empty());

    // Save an OpenRouter key so we can prove /api/v1/models STILL sends no Authorization header.
    client
        .ok(
            "openrouter.set_key",
            json!({"api_key": "sk-or-v1-testkey1234567890"}),
        )
        .await;

    // Refresh fetches from stand-in, caches, and maps reasoning -> effort_levels.
    let refreshed: Value = client
        .ok("openrouter.models", json!({"refresh": true}))
        .await;
    assert!(
        !saw_auth.load(Ordering::SeqCst),
        "openrouter.models must never send Authorization header even when a key is saved"
    );
    assert_eq!(refreshed["source"], "discovered");
    let models = refreshed["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["id"], "anthropic/claude-sonnet-5.5");
    assert_eq!(models[0]["label"], "Anthropic: Claude Sonnet 5.5");
    assert_eq!(models[0]["effort_levels"], json!(["low", "medium", "high"]));
    assert!(models[1].get("effort_levels").is_none());

    // On subsequent error, cached discovered models are preserved with problem set.
    fail.store(1, Ordering::SeqCst);
    let degraded: Value = client
        .ok("openrouter.models", json!({"refresh": true}))
        .await;
    assert_eq!(degraded["source"], "discovered");
    assert_eq!(degraded["models"].as_array().unwrap().len(), 2);
    assert!(degraded["problem"].as_str().unwrap().contains("500"));

    standin.abort();
    server.stop().await;
}

#[tokio::test]
async fn cached_model_reads_succeed_when_slow_test_slots_are_full() {
    let release = Arc::new(tokio::sync::Notify::new());
    let release_route = release.clone();
    let entered = Arc::new(AtomicUsize::new(0));
    let entered_route = entered.clone();

    let app = Router::new().route(
        "/api/v1/models",
        get(move || {
            let release = release_route.clone();
            let entered = entered_route.clone();
            async move {
                entered.fetch_add(1, Ordering::SeqCst);
                release.notified().await;
                (
                    axum::http::StatusCode::OK,
                    r#"{"data":[{"id":"openai/gpt-5","name":"OpenAI: GPT-5"}]}"#.to_owned(),
                )
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let standin = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let server = TestServer::start_unconnected().await;
    server
        .server
        .point_openrouter_at(&format!("http://{addr}"))
        .unwrap();
    let mut client = server.client().await;

    // Occupy all 4 MAX_CONCURRENT_TESTS slow slots with refresh:true requests.
    for i in 1..=4 {
        let req = json!({
            "id": format!("slow-{i}"),
            "method": "openrouter.models",
            "params": {"refresh": true}
        });
        client.send_text(&req.to_string()).await;
    }

    // A 5th refresh:true request is rejected because all slow slots are full.
    let fifth = json!({
        "id": "slow-5",
        "method": "openrouter.models",
        "params": {"refresh": true}
    });
    client.send_text(&fifth.to_string()).await;
    let frame = client.frame().await.expect("conflict frame");
    assert_eq!(frame["id"], "slow-5");
    assert_eq!(frame["ok"], false);
    assert_eq!(frame["error"]["code"], "conflict");

    // Cache reads (refresh omitted or false) use the fast path and succeed immediately.
    let fast_harness = json!({
        "id": "fast-h",
        "method": "harness.models",
        "params": {}
    });
    client.send_text(&fast_harness.to_string()).await;
    let frame = client.frame().await.expect("harness.models fast response");
    assert_eq!(frame["id"], "fast-h");
    assert_eq!(frame["ok"], true);

    let fast_or = json!({
        "id": "fast-or",
        "method": "openrouter.models",
        "params": {"refresh": false}
    });
    client.send_text(&fast_or.to_string()).await;
    let frame = client
        .frame()
        .await
        .expect("openrouter.models fast response");
    assert_eq!(frame["id"], "fast-or");
    assert_eq!(frame["ok"], true);

    // Release the blocked slow requests and clean up.
    release.notify_waiters();
    standin.abort();
    server.stop().await;
}
