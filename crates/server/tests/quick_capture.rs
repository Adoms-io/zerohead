//! End-to-end integration tests for the shared voice service, Quick Capture chunked uploads,
//! `capture.create`, `people.resolve`, and MCP `people_resolve`.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use common::{HoldingAdapter, TestServer, next_run, post as http_post};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use zerohead_core::{
    API_LEVEL, ChatBridgeConfig, ChatPlatform, ChatVoiceMode, ErrorCode, RpcError, now_ms,
};
use zerohead_link::testing::{FakeChannel, FakeService};
use zerohead_link::{
    ConnectConfig, LoginPoll, account_info, generate_computer_keys, poll_device_login,
    register_computer, start_device_login,
};
use zerohead_server::connect_link::{self, StoredLink};

fn minimal_wav() -> Vec<u8> {
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&36u32.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&16000u32.to_le_bytes());
    wav.extend_from_slice(&32000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&0u32.to_le_bytes());
    wav
}

struct VoiceApiStandin {
    url: String,
    seen_auth: Arc<Mutex<Option<String>>>,
    handle: tokio::task::JoinHandle<()>,
}

type StandinState = (String, String, Arc<Mutex<Option<String>>>);

impl VoiceApiStandin {
    async fn start(expected_key: &str, transcript: &str) -> Self {
        let seen_auth = Arc::new(Mutex::new(None));
        let state = (
            expected_key.to_owned(),
            transcript.to_owned(),
            seen_auth.clone(),
        );
        let app = Router::new()
            .route(
                "/v1/models",
                get(
                    |State((expected, _, seen)): State<StandinState>, headers: HeaderMap| async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        *seen.lock().unwrap() = auth.clone();
                        if auth.as_deref() == Some(&format!("Bearer {expected}")) {
                            (axum::http::StatusCode::OK, Json(json!({"data": []})))
                        } else {
                            (axum::http::StatusCode::UNAUTHORIZED, Json(json!({})))
                        }
                    },
                ),
            )
            .route(
                "/v1/audio/transcriptions",
                post(
                    |State((expected, transcript, seen)): State<StandinState>,
                     headers: HeaderMap| async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        *seen.lock().unwrap() = auth.clone();
                        if auth.as_deref() == Some(&format!("Bearer {expected}")) {
                            (
                                axum::http::StatusCode::OK,
                                Json(json!({"text": transcript})),
                            )
                        } else {
                            (axum::http::StatusCode::UNAUTHORIZED, Json(json!({})))
                        }
                    },
                ),
            )
            .with_state(state);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            url: format!("http://{addr}/v1/audio/transcriptions"),
            seen_auth,
            handle,
        }
    }
}

struct RemoteRpc {
    channel: FakeChannel,
    next_id: u64,
}

impl RemoteRpc {
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let text = json!({"id": id, "method": method, "params": params}).to_string();
        let mut piece = vec![0x00u8];
        piece.extend_from_slice(text.as_bytes());
        self.channel.send(&piece);
        loop {
            let mut full = Vec::new();
            loop {
                let msg = self
                    .channel
                    .recv(Duration::from_secs(10))
                    .await
                    .expect("remote channel closed");
                let (&flag, body) = msg.split_first().unwrap();
                full.extend_from_slice(body);
                if flag == 0x00 {
                    break;
                }
            }
            for item in zerohead_link::testing::envelopes(&full).unwrap() {
                if item.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                    continue;
                }
                return match item["ok"].as_bool() {
                    Some(true) => Ok(item["result"].clone()),
                    _ => Err(serde_json::from_value(item["error"].clone()).unwrap()),
                };
            }
        }
    }
}

#[tokio::test]
async fn voice_configure_test_legacy_fallback_and_orphan_sweep() {
    let dir_setup = tempfile::tempdir().unwrap();
    let home = dir_setup.path().join("data");
    let tmp = home.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let orphan_voice = tmp.join("voice-deadbeef.wav");
    let orphan_stage = tmp.join("capture-stage-deadbeef.tmp");
    let keep_other = tmp.join("unrelated.txt");
    std::fs::write(&orphan_voice, b"old").unwrap();
    std::fs::write(&orphan_stage, b"old").unwrap();
    std::fs::write(&keep_other, b"keep").unwrap();

    // Seed a legacy chat_bridges voice config before server start.
    {
        let store = zerohead_store::Store::open(&home).unwrap();
        let cfg = ChatBridgeConfig {
            voice_mode: ChatVoiceMode::Local,
            whisper_path: Some("/nonexistent/whisper-cli".into()),
            ..Default::default()
        };
        store
            .upsert_chat_bridge_credentials(
                ChatPlatform::Telegram,
                None,
                None,
                None,
                None,
                Some(&cfg),
            )
            .unwrap();
    }

    let server = TestServer::start_with(|c| {
        c.home = home.clone();
    })
    .await;

    // Startup sweep cleaned orphaned voice-* and capture-stage-* files only.
    assert!(!orphan_voice.exists());
    assert!(!orphan_stage.exists());
    assert!(keep_other.exists());

    let mut client = server.client().await;
    // Quick Capture remains available on later API levels.
    let info = client.ok("connect.status", json!({})).await;
    assert!(info.is_object());
    assert_eq!(zerohead_core::QUICK_CAPTURE_API_LEVEL, 53);
    const { assert!(API_LEVEL >= zerohead_core::QUICK_CAPTURE_API_LEVEL) };

    // Legacy fallback surfaces through voice.status.
    let st = client.ok("voice.status", json!({})).await;
    assert_eq!(st["mode"], "local");
    assert_eq!(st["whisper_path"], "/nonexistent/whisper-cli");
    assert_eq!(st["whisper_detected"], false);
    assert_eq!(st["api_key_set"], false);

    // Unsupported provider rejected.
    let err = client
        .call(
            "voice.configure",
            json!({"provider": "unsupported_provider"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Configure API mode with loopback stand-in.
    let standin = VoiceApiStandin::start("sk-live-secret-42", "hello world").await;
    let updated = client
        .ok(
            "voice.configure",
            json!({
                "mode": "api",
                "api_url": standin.url,
                "api_key": "sk-live-secret-42"
            }),
        )
        .await;
    assert_eq!(updated["mode"], "api");
    assert_eq!(updated["api_key_set"], true);
    assert!(updated.get("api_key").is_none());
    assert!(!updated.to_string().contains("sk-live-secret-42"));

    // Broadcast event fired with redacted status.
    let ev = client.event_named("voice.changed").await;
    assert_eq!(ev["data"]["status"]["api_key_set"], true);
    assert!(!ev.to_string().contains("sk-live-secret-42"));

    // voice.test succeeds against stand-in.
    let tested = client.ok("voice.test", json!({})).await;
    assert_eq!(tested["ok"], true, "{tested}");
    assert_eq!(
        standin.seen_auth.lock().unwrap().as_deref(),
        Some("Bearer sk-live-secret-42")
    );

    // Clearing the key works.
    let cleared = client.ok("voice.configure", json!({"api_key": null})).await;
    assert_eq!(cleared["api_key_set"], false);

    standin.handle.abort();
    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn local_whisper_binary_transcribes_and_cleans_up_temp_files() {
    use std::os::unix::fs::PermissionsExt as _;

    let server = TestServer::start().await;
    let script_path = server.dir.path().join("fake-whisper.sh");
    std::fs::write(
        &script_path,
        "#!/bin/sh\nif [ \"$1\" = \"--help\" ]; then echo ok; exit 0; fi\nif [ \"$1\" = \"-f\" ] && [ -f \"$2\" ]; then echo \"Local transcript from whisper\"; exit 0; fi\necho bad args >&2\nexit 2\n",
    )
    .unwrap();
    let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script_path, perms).unwrap();

    let mut client = server.client().await;
    let cfg = client
        .ok(
            "voice.configure",
            json!({
                "mode": "local",
                "whisper_path": script_path.to_str().unwrap()
            }),
        )
        .await;
    assert_eq!(cfg["mode"], "local");
    assert_eq!(cfg["whisper_detected"], true);

    let tested = client.ok("voice.test", json!({})).await;
    assert_eq!(tested["ok"], true, "{tested}");

    let wav = minimal_wav();
    let started = client
        .ok("capture.audio_start", json!({"total_bytes": wav.len()}))
        .await;
    let uid = started["upload_id"].as_str().unwrap().to_owned();
    client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": uid,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&wav)
            }),
        )
        .await;
    let finished = client
        .ok("capture.audio_finish", json!({"upload_id": uid}))
        .await;
    assert_eq!(finished["transcript"], "Local transcript from whisper");

    // Failing binary also leaves no leftover voice-* or capture-stage-* temp files.
    std::fs::write(&script_path, "#!/bin/sh\necho boom >&2\nexit 1\n").unwrap();
    let started2 = client
        .ok("capture.audio_start", json!({"total_bytes": wav.len()}))
        .await;
    let uid2 = started2["upload_id"].as_str().unwrap().to_owned();
    client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": uid2,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&wav)
            }),
        )
        .await;
    assert!(
        client
            .call("capture.audio_finish", json!({"upload_id": uid2}))
            .await
            .is_err()
    );

    let tmp = server.dir.path().join("data/tmp");
    let leftovers: Vec<_> = std::fs::read_dir(&tmp)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

    server.stop().await;
}

#[tokio::test]
async fn voice_mutations_are_refused_over_remote_connect() {
    let service = FakeService::start().await;
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("expected approval");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    let keys = generate_computer_keys();
    let computer = register_computer(&cfg, &session, "desk", &keys)
        .await
        .unwrap();
    let stored = StoredLink {
        service_url: service.url.as_str().trim_end_matches('/').to_owned(),
        computer,
        keys,
        account,
        linked_at: now_ms(),
    };
    let server = TestServer::start_with(|c| {
        connect_link::save(&c.home, &stored).unwrap();
    })
    .await;

    let mut local = server.client().await;
    for _ in 0..80 {
        if local.ok("connect.status", json!({})).await["relay"] == "online" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let phone = service.add_device("phone");
    let mut remote = RemoteRpc {
        channel: service.connect(&phone),
        next_id: 0,
    };

    // voice.status is remote-readable.
    let st = remote.call("voice.status", json!({})).await.unwrap();
    assert_eq!(st["mode"], "off");

    // voice.configure and voice.test are refused remotely with Conflict.
    for (method, params) in [
        ("voice.configure", json!({"mode": "local"})),
        ("voice.test", json!({})),
    ] {
        let err = remote.call(method, params).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict, "{method}: {err:?}");
    }

    server.stop().await;
}

#[tokio::test]
async fn capture_audio_chunked_flow_create_handoffs_and_people_resolve() {
    let mut specs = None;
    let server = TestServer::start_with(|c| {
        specs = Some(HoldingAdapter::install(c));
        c.engine.max_runs = 4;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;

    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    // Seed a person via capture.create.
    let seed = client
        .ok(
            "capture.create",
            json!({
                "company_id": company_id,
                "text": "Intro note for Sarah.",
                "source": "web_text",
                "create_people": [{
                    "name": "Sarah Chen",
                    "aliases": ["Sara"],
                    "email": "sarah@example.com",
                    "role": "Product Designer",
                    "handles": {"slack": "@sarah"}
                }]
            }),
        )
        .await;
    assert_eq!(seed["created_people"], json!(["people/sarah-chen.md"]));
    assert!(seed["note_path"].as_str().unwrap().starts_with("notes/"));
    let ev = client.event_named("memory.changed").await;
    assert!(ev["data"]["change"]["changed"] == true);

    // capture.audio_start fails while voice mode is off.
    let err = client
        .call("capture.audio_start", json!({"total_bytes": 44}))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);

    // Configure voice API against stand-in.
    let standin =
        VoiceApiStandin::start("sk-cap-key", "Follow up with Sarah Chen about Q1 roadmap.").await;
    client
        .ok(
            "voice.configure",
            json!({
                "mode": "api",
                "api_url": standin.url,
                "api_key": "sk-cap-key"
            }),
        )
        .await;

    // Bounds checks: > 10 MiB and > 300 s rejected.
    let err = client
        .call(
            "capture.audio_start",
            json!({"total_bytes": 10 * 1024 * 1024 + 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);
    let err = client
        .call(
            "capture.audio_start",
            json!({"total_bytes": 100, "duration_s": 301}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Bad magic bytes (SVG) rejected on finish and staged file removed.
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg'/>";
    let bad = client
        .ok("capture.audio_start", json!({"total_bytes": svg.len()}))
        .await;
    let bad_id = bad["upload_id"].as_str().unwrap().to_owned();
    let bad_stage = server
        .dir
        .path()
        .join("data/tmp")
        .join(format!("capture-stage-{bad_id}.tmp"));
    client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": bad_id,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(svg)
            }),
        )
        .await;
    let err = client
        .call("capture.audio_finish", json!({"upload_id": bad_id}))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);
    assert!(!bad_stage.exists());

    // Happy path chunked WAV upload + offset mismatch check + mention resolution.
    let wav = minimal_wav();
    let mid = wav.len() / 2;
    let started = client
        .ok(
            "capture.audio_start",
            json!({
                "company_id": company_id,
                "file_name": "note.wav",
                "mime_type": "audio/wav",
                "total_bytes": wav.len(),
                "duration_s": 14
            }),
        )
        .await;
    assert_eq!(started["chunk_size"], 524_288);
    let uid = started["upload_id"].as_str().unwrap().to_owned();
    let stage_path = server
        .dir
        .path()
        .join("data/tmp")
        .join(format!("capture-stage-{uid}.tmp"));
    assert!(stage_path.exists());

    // Wrong offset rejected.
    let err = client
        .call(
            "capture.audio_chunk",
            json!({
                "upload_id": uid,
                "offset": 5,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&wav[..mid])
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Send both chunks sequentially.
    let c1 = client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": uid,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&wav[..mid])
            }),
        )
        .await;
    assert_eq!(c1["received_bytes"], mid as u64);
    let c2 = client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": uid,
                "offset": mid as u64,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&wav[mid..])
            }),
        )
        .await;
    assert_eq!(c2["received_bytes"], wav.len() as u64);

    let finished = client
        .ok(
            "capture.audio_finish",
            json!({"upload_id": uid, "company_id": company_id}),
        )
        .await;
    assert_eq!(
        finished["transcript"],
        "Follow up with Sarah Chen about Q1 roadmap."
    );
    assert_eq!(finished["duration_s"], 14);
    assert_eq!(
        finished["people_matches"][0]["candidates"][0]["path"],
        "people/sarah-chen.md"
    );
    assert!(!stage_path.exists());

    // Abort deletes staged file immediately.
    let ab = client
        .ok("capture.audio_start", json!({"total_bytes": 16}))
        .await;
    let ab_id = ab["upload_id"].as_str().unwrap().to_owned();
    let ab_path = server
        .dir
        .path()
        .join("data/tmp")
        .join(format!("capture-stage-{ab_id}.tmp"));
    assert!(ab_path.exists());
    let ab_res = client
        .ok("capture.audio_abort", json!({"upload_id": ab_id}))
        .await;
    assert_eq!(ab_res["aborted"], true);
    assert!(!ab_path.exists());

    // Task handoff (team agent) + MCP people_resolve.
    let worker_id = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Worker",
                "title": "Engineer",
                "adapter": "claude_code"
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let handoff = client
        .ok(
            "capture.create",
            json!({
                "company_id": company_id,
                "title": "Roadmap follow-up",
                "text": "Follow up with Sarah Chen.",
                "source": "web_voice",
                "audio_duration_s": 14,
                "people_paths": ["people/sarah-chen.md"],
                "handoff_agent_id": worker_id,
                "handoff_mode": "task"
            }),
        )
        .await;
    let task_id = handoff["task_id"].as_str().unwrap();
    let task = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": task_id}),
        )
        .await["task"]
        .clone();
    assert_eq!(task["kind"], "work");
    assert!(
        task["description"]
            .as_str()
            .unwrap()
            .contains(handoff["note_path"].as_str().unwrap())
    );

    // people.resolve RPC.
    let resolved = client
        .ok(
            "people.resolve",
            json!({
                "company_id": company_id,
                "queries": ["Sarah Chen", "@sarah", "nobody"]
            }),
        )
        .await;
    assert_eq!(resolved["results"].as_array().unwrap().len(), 3);
    assert_eq!(resolved["results"][0]["candidates"][0]["tier"], "exact");
    assert_eq!(
        resolved["results"][1]["candidates"][0]["matched_field"],
        "handles.slack"
    );
    assert!(
        resolved["results"][2]["candidates"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // MCP people_resolve using the worker's run token.
    let spec = next_run(&mut specs).await;
    let token = spec.mcp.unwrap().token;
    let (status, body) = http_post(
        &server.url("/mcp"),
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "people_resolve",
                "arguments": {"query": "sarah@example.com"}
            }
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let tool_text = body["result"]["content"][0]["text"].as_str().unwrap();
    let parsed: Value = serde_json::from_str(tool_text).unwrap();
    assert_eq!(parsed["candidates"][0]["slug"], "sarah-chen");

    // Independent assistant handoff creates then appends to TaskKind::Chat thread.
    let indie_id = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Coach",
                "title": "Assistant",
                "adapter": "claude_code",
                "independent": true,
                "paused": true
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let chat1 = client
        .ok(
            "capture.create",
            json!({
                "company_id": company_id,
                "text": "First assistant thought.",
                "source": "web_text",
                "handoff_agent_id": indie_id,
                "handoff_mode": "assistant_thread"
            }),
        )
        .await;
    let thread_id = chat1["task_id"].as_str().unwrap().to_owned();
    let chat_task = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": thread_id}),
        )
        .await["task"]
        .clone();
    assert_eq!(chat_task["kind"], "chat");

    let chat2 = client
        .ok(
            "capture.create",
            json!({
                "company_id": company_id,
                "text": "Second assistant thought.",
                "source": "web_text",
                "handoff_agent_id": indie_id,
                "handoff_mode": "assistant_thread"
            }),
        )
        .await;
    assert_eq!(chat2["task_id"].as_str().unwrap(), thread_id);

    standin.handle.abort();
    server.stop().await;
}

#[tokio::test]
async fn graceful_shutdown_deletes_staged_audio_and_hardening_bounds_hold() {
    // Part 1: Graceful shutdown deletes partially uploaded staging file before stop() returns.
    let stage_path = {
        let server = TestServer::start().await;
        let mut client = server.client().await;
        client.ok("voice.configure", json!({"mode": "local"})).await;
        let started = client
            .ok("capture.audio_start", json!({"total_bytes": 100}))
            .await;
        let uid = started["upload_id"].as_str().unwrap().to_owned();
        client
            .ok(
                "capture.audio_chunk",
                json!({
                    "upload_id": uid,
                    "offset": 0,
                    "data_base64": base64::engine::general_purpose::STANDARD.encode(b"RIFF\x24\x00\x00\x00WAVE")
                }),
            )
            .await;
        let p = server
            .dir
            .path()
            .join("data/tmp")
            .join(format!("capture-stage-{uid}.tmp"));
        assert!(p.exists());
        // Keep data_dir alive while checking right after stop().
        let tmp_keep = server.dir.path().to_path_buf();
        server.server.shutdown().await;
        assert!(
            !p.exists(),
            "staged file must be deleted before shutdown returns"
        );
        let _ = tmp_keep;
        p
    };
    assert!(!stage_path.exists());

    // Part 2: Duration enforcement (omitted/understated), bounds, archived handoff, redirects,
    // mismatched company_id, and URL credential rejection.
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let c1 = client
        .ok("companies.create", json!({"name": "Alpha"}))
        .await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let c2 = client.ok("companies.create", json!({"name": "Beta"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // URL with embedded credentials rejected.
    let err = client
        .call(
            "voice.configure",
            json!({"api_url": "https://user:pass@api.example.com/v1/audio/transcriptions"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Redirecting voice API stand-in is never followed.
    let redirect_app = Router::new().route(
        "/v1/audio/transcriptions",
        post(|| async {
            (
                axum::http::StatusCode::FOUND,
                [("location", "https://example.com/evil")],
            )
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let raddr = listener.local_addr().unwrap();
    let rhandle = tokio::spawn(async move {
        let _ = axum::serve(listener, redirect_app).await;
    });
    client
        .ok(
            "voice.configure",
            json!({
                "mode": "api",
                "api_url": format!("http://{raddr}/v1/audio/transcriptions"),
                "api_key": "sk-test"
            }),
        )
        .await;

    let wav = minimal_wav();
    let s = client
        .ok("capture.audio_start", json!({"total_bytes": wav.len()}))
        .await;
    let uid = s["upload_id"].as_str().unwrap().to_owned();
    client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": uid,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&wav)
            }),
        )
        .await;
    let err = client
        .call("capture.audio_finish", json!({"upload_id": uid}))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Internal);
    assert!(err.message.contains("302"), "{err:?}");
    rhandle.abort();

    // Understated/omitted duration_s with a genuinely > 300s WAV header is rejected.
    // Build a valid-extent 8-bit mono 100 Hz PCM WAV of 301s (30,100 data bytes + 44-byte header).
    let data_bytes = 30_100u32;
    let mut long_wav = Vec::with_capacity(44 + data_bytes as usize);
    long_wav.extend_from_slice(b"RIFF");
    long_wav.extend_from_slice(&(36u32 + data_bytes).to_le_bytes());
    long_wav.extend_from_slice(b"WAVE");
    long_wav.extend_from_slice(b"fmt ");
    long_wav.extend_from_slice(&16u32.to_le_bytes());
    long_wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    long_wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    long_wav.extend_from_slice(&100u32.to_le_bytes()); // sample_rate
    long_wav.extend_from_slice(&100u32.to_le_bytes()); // byte_rate
    long_wav.extend_from_slice(&1u16.to_le_bytes()); // block_align
    long_wav.extend_from_slice(&8u16.to_le_bytes()); // bits_per_sample
    long_wav.extend_from_slice(b"data");
    long_wav.extend_from_slice(&data_bytes.to_le_bytes());
    long_wav.resize(44 + data_bytes as usize, 0);
    let s_long = client
        .ok(
            "capture.audio_start",
            json!({"total_bytes": long_wav.len(), "duration_s": 5}),
        )
        .await;
    let uid_long = s_long["upload_id"].as_str().unwrap().to_owned();
    client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": uid_long,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&long_wav)
            }),
        )
        .await;
    let err = client
        .call("capture.audio_finish", json!({"upload_id": uid_long}))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);
    assert!(err.message.contains("5 minutes"), "{err:?}");

    // Omitted duration_s with > 300s WAV is also rejected.
    let s_long2 = client
        .ok(
            "capture.audio_start",
            json!({"total_bytes": long_wav.len()}),
        )
        .await;
    let uid_long2 = s_long2["upload_id"].as_str().unwrap().to_owned();
    client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": uid_long2,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&long_wav)
            }),
        )
        .await;
    let err = client
        .call("capture.audio_finish", json!({"upload_id": uid_long2}))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Mismatched company_id between audio_start and audio_finish is rejected.
    let s_cid = client
        .ok(
            "capture.audio_start",
            json!({"company_id": c1, "total_bytes": wav.len()}),
        )
        .await;
    let uid_cid = s_cid["upload_id"].as_str().unwrap().to_owned();
    client
        .ok(
            "capture.audio_chunk",
            json!({
                "upload_id": uid_cid,
                "offset": 0,
                "data_base64": base64::engine::general_purpose::STANDARD.encode(&wav)
            }),
        )
        .await;
    let err = client
        .call(
            "capture.audio_finish",
            json!({"upload_id": uid_cid, "company_id": c2}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Over-limit base64 rejected before decode.
    let err = client
        .call(
            "capture.audio_chunk",
            json!({
                "upload_id": "nonexistent",
                "offset": 0,
                "data_base64": "A".repeat(699_053)
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Over-limit people.resolve queries rejected.
    let many_queries: Vec<String> = (0..65).map(|i| format!("q{i}")).collect();
    let err = client
        .call(
            "people.resolve",
            json!({"company_id": c1, "queries": many_queries}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Over-limit create_people rejected.
    let many_people: Vec<Value> = (0..33)
        .map(|i| json!({"name": format!("Person {i}")}))
        .collect();
    let err = client
        .call(
            "capture.create",
            json!({"company_id": c1, "text": "hi", "source": "web_text", "create_people": many_people}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Invalid handle key rejected.
    let err = client
        .call(
            "capture.create",
            json!({
                "company_id": c1,
                "text": "hi",
                "source": "web_text",
                "create_people": [{"name": "Alice", "handles": {"bad:key": "@alice"}}]
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Archived handoff_agent_id fails before writing memory (no note/person created).
    let agent_id = client
        .ok(
            "agents.create",
            json!({
                "company_id": c1,
                "name": "Temp",
                "title": "Worker",
                "adapter": "claude_code",
                "paused": true
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok(
            "agents.archive",
            json!({"company_id": c1, "agent_id": agent_id}),
        )
        .await;
    let err = client
        .call(
            "capture.create",
            json!({
                "company_id": c1,
                "text": "Should not be written.",
                "source": "web_text",
                "create_people": [{"name": "Ghost"}],
                "handoff_agent_id": agent_id
            }),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err.code, ErrorCode::Conflict | ErrorCode::NotFound),
        "{err:?}"
    );
    let pages = client.ok("memory.list", json!({"company_id": c1})).await["pages"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        pages.is_empty(),
        "memory must not be touched on archived agent: {pages:?}"
    );

    server.stop().await;
}
