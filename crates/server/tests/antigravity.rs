//! End-to-end integration tests for the Antigravity (`agy`) harness (`plan/38`, API level 37):
//! `harness.list`, `harness.connect`, `harness.models` discovery, agent creation, and a task run
//! through a stand-in `agy` CLI script. Nothing here runs the real `agy` binary or spends tokens.

mod common;

#[cfg(unix)]
use common::TestServer;
#[cfg(unix)]
use serde_json::json;

#[cfg(unix)]
fn write_executable(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn antigravity_connect_discover_and_run_task_end_to_end() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;

    // 1. harness.list includes Antigravity with program `agy`.
    let listed = client.ok("harness.list", json!({})).await;
    let harnesses = listed["harnesses"].as_array().unwrap();
    let agy_entry = harnesses
        .iter()
        .find(|h| h["harness"] == "antigravity")
        .expect("antigravity in harness.list");
    assert_eq!(agy_entry["label"], "Antigravity");
    assert_eq!(agy_entry["program"], "agy");
    assert_eq!(agy_entry["state"], "not_installed");

    // 2. Stand-in `agy` CLI script supporting --version, login --status, models, and stream-json.
    let bin_dir = server.dir.path().join("agy-standin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let args_log = bin_dir.join("args.log");
    let stdin_log = bin_dir.join("stdin.log");
    let agy_bin = bin_dir.join("agy");

    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    echo "1.5.29"
    exit 0
fi
if [ "$1" = "login" ] && [ "$2" = "--status" ]; then
    echo "Signed in as user@example.com (Google OAuth)."
    exit 0
fi
if [ "$1" = "models" ]; then
    printf 'gemini-4-neon-medium\tGemini 4 Neon (Medium)\n'
    printf 'gemini-4-neon-high\tGemini 4 Neon (High)\n'
    printf 'gemini-pro-orchestrator-neon\tOrchestrator (Neon)\n'
    exit 0
fi
printf '%s\n' "$@" > "{args_log}"
cat > "{stdin_log}"
printf '%s\n' '{{"event":"init","conversation_id":"agy-test-conv-1"}}'
printf '%s\n' '{{"event":"step_update","step_update":{{"step_index":1,"step_type":"agent_response","status":"ACTIVE","text_delta":"Antigravity finished the task."}}}}'
printf '%s\n' '{{"event":"result","result":{{"conversation_id":"agy-test-conv-1","status":"SUCCESS","response":"Antigravity finished the task.","duration_seconds":0.2,"num_turns":1,"usage":{{"input_tokens":111,"output_tokens":22,"total_tokens":133}}}}}}'
"#,
        args_log = args_log.display(),
        stdin_log = stdin_log.display(),
    );
    write_executable(&agy_bin, &script);

    // 3. Connect Antigravity and verify sign-in + automatic zero-token model discovery.
    let connected = client
        .ok(
            "harness.connect",
            json!({
                "harness": "antigravity",
                "path": agy_bin.to_string_lossy(),
            }),
        )
        .await;
    assert_eq!(connected["harness"]["state"], "connected");
    assert_eq!(connected["harness"]["version"], "1.5.29");
    assert_eq!(connected["harness"]["check"]["sign_in"], "signed_in");

    let models_res = client
        .ok("harness.models", json!({"harness": "antigravity"}))
        .await;
    let cat = &models_res["catalogs"][0];
    assert_eq!(cat["source"], "discovered");
    let models = cat["models"].as_array().unwrap();
    assert_eq!(models[0]["id"], "gemini-4-neon");
    assert_eq!(models[0]["label"], "Gemini 4 Neon");

    // 4. Create a company, an Antigravity agent with effort="off" (maps to --effort none), and a task.
    let company = client
        .ok(
            "companies.create",
            json!({
                "name": "Agy Co",
                "workspace": server.dir.path().to_string_lossy(),
            }),
        )
        .await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    let run_home = server.dir.path().join("agy-home");
    std::fs::create_dir_all(&run_home).unwrap();
    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Neon",
                "title": "Engineer",
                "adapter": "antigravity",
                "adapter_config": {
                    "model": "gemini-4-neon-high",
                    "effort": "off",
                    "mode": "auto",
                    "skip_permissions": true,
                    "env": {
                        "HOME": run_home.to_string_lossy(),
                        "USERPROFILE": run_home.to_string_lossy(),
                    },
                },
            }),
        )
        .await;
    let agent_id = agent["agent"]["id"].as_str().unwrap().to_owned();

    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Run with Antigravity",
                "assignee_agent_id": agent_id,
                "status": "todo",
            }),
        )
        .await;
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();

    // 5. Wait for the run to finish and verify arguments, private --settings MCP file, and result.
    let finished_run = loop {
        let frame = client.event().await;
        if frame["event"] == "run.finished" && frame["data"]["run"]["task_id"] == task_id {
            break frame;
        }
    };
    assert_eq!(
        finished_run["data"]["run"]["status"], "succeeded",
        "run frame: {finished_run}"
    );

    let args_recorded = std::fs::read_to_string(&args_log).unwrap();
    assert!(!args_recorded.lines().any(|l| l == "-p"), "{args_recorded}");
    assert!(
        !args_recorded.lines().any(|l| l == "--settings"),
        "{args_recorded}"
    );
    assert!(
        args_recorded.contains("--input-format\nstream-json\n"),
        "{args_recorded}"
    );
    assert!(
        args_recorded.contains("--output-format\nstream-json\n"),
        "{args_recorded}"
    );
    assert!(
        args_recorded.contains("--model\ngemini-4-neon\n"),
        "{args_recorded}"
    );
    assert!(
        args_recorded.contains("--effort\nnone\n"),
        "{args_recorded}"
    );
    assert!(
        args_recorded.contains("--dangerously-skip-permissions"),
        "{args_recorded}"
    );

    // Verify stdin received an NDJSON user message.
    let stdin_recorded = std::fs::read_to_string(&stdin_log).unwrap();
    let stdin_json: serde_json::Value = serde_json::from_str(stdin_recorded.trim()).unwrap();
    assert_eq!(stdin_json["event"], "user");
    assert!(
        stdin_json["message"]["content"]
            .as_str()
            .unwrap()
            .contains("Run with Antigravity")
    );

    // Verify ~/.gemini/config/mcp_config.json has the static secret-free stdio entry.
    let mcp_cfg = run_home
        .join(".gemini")
        .join("config")
        .join("mcp_config.json");
    let mcp_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&mcp_cfg).unwrap()).unwrap();
    assert!(mcp_json["mcpServers"]["zerohead"]["command"].is_string());
    assert!(
        !mcp_json.to_string().contains("Bearer "),
        "bearer token must never be written to mcp_config.json"
    );

    server.stop().await;
}
