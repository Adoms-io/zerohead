//! Agent harnesses are installed and connected on purpose: the list, Connect and Disconnect, the
//! vendor's installer (a stand-in here), Cursor's visible settings entry, and the rule that an
//! agent whose harness is not connected starts no run.
//!
//! Every test gives the server its own home folder; nothing here touches the real one, and no
//! real harness or installer runs.

mod common;

use std::time::Duration;

use common::{PATIENCE, TestServer, fake_agent};
use serde_json::{Value, json};

fn fake_path() -> String {
    zerohead_fake_agent::binary_path()
        .to_string_lossy()
        .into_owned()
}

/// A company with one Claude Code agent and one task for it. `config` is the agent's settings.
async fn company_with_agent(client: &mut common::Client, config: Value) -> (Value, Value, Value) {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company["id"],
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": config,
            }),
        )
        .await["agent"]
        .clone();
    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company["id"],
                "title": "Ship it",
                "assignee_agent_id": agent["id"],
            }),
        )
        .await["task"]
        .clone();
    (company, agent, task)
}

async fn runs(client: &mut common::Client, company: &Value) -> Vec<Value> {
    client
        .ok("runs.list", json!({"company_id": company["id"]}))
        .await["runs"]
        .as_array()
        .unwrap()
        .clone()
}

fn row<'a>(list: &'a Value, harness: &str) -> &'a Value {
    list["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["harness"] == harness)
        .unwrap()
}

#[tokio::test]
async fn nothing_is_connected_after_an_update_and_an_unconnected_harness_starts_no_run() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;

    let list = client.ok("harness.list", json!({})).await;
    let rows = list["harnesses"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row["harness"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "claude_code",
            "codex",
            "cursor",
            "opencode",
            "pi",
            "antigravity"
        ]
    );
    for row in rows {
        assert_ne!(row["state"], "connected", "{row}");
        assert!(
            row["install"]["command"]
                .as_str()
                .unwrap()
                .starts_with("curl ")
        );
        assert!(
            row["install"]["vendor_url"]
                .as_str()
                .unwrap()
                .starts_with("https://")
        );
    }

    // An agent that points straight at a working program still does not run.
    let (company, agent, task) = company_with_agent(&mut client, fake_agent("complete_task")).await;
    let said = client
        .fails(
            "agents.run_now",
            json!({"company_id": company["id"], "agent_id": agent["id"], "task_id": task["id"]}),
        )
        .await;
    assert_eq!(said, "conflict");
    let error = client
        .call(
            "agents.run_now",
            json!({"company_id": company["id"], "agent_id": agent["id"]}),
        )
        .await
        .unwrap_err();
    assert!(
        error.message.contains("Connect Claude Code first"),
        "{}",
        error.message
    );
    // The assignment's wake-up waits. Many passes of the scheduler later: no run, not even a
    // failed one, and nothing was made to retry.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(runs(&mut client, &company).await.is_empty());
    let (_, wakeups) = (
        (),
        server
            .server
            .store()
            .company(&zerohead_core::CompanyId::from(
                company["id"].as_str().unwrap(),
            ))
            .unwrap()
            .pending_wakeups()
            .unwrap(),
    );
    assert_eq!(wakeups.len(), 1);

    // The owner connects it; the same wake-up runs, once, and the task is done.
    client
        .ok(
            "harness.connect",
            json!({"harness": "claude_code", "path": fake_path()}),
        )
        .await;
    let task_id = task["id"].as_str().unwrap().to_owned();
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let task = client
            .ok(
                "tasks.get",
                json!({"company_id": company["id"], "task_id": task_id}),
            )
            .await["task"]
            .clone();
        if task["status"] == "done" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the task never finished: {task}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(runs(&mut client, &company).await.len(), 1);
    server.stop().await;
}

#[tokio::test]
async fn connect_records_the_program_and_a_run_uses_it_without_a_command_of_its_own() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;

    let connected = client
        .ok(
            "harness.connect",
            json!({"harness": "claude_code", "path": fake_path()}),
        )
        .await["harness"]
        .clone();
    assert_eq!(connected["state"], "connected");
    assert_eq!(connected["path"], fake_path());
    assert_eq!(connected["version"], "fake-agent 1.0.0 (stand-in)");
    assert_eq!(connected["check"]["sign_in"], "signed_in");
    assert!(connected["connected_at"].as_i64().unwrap() > 0);
    // Claude Code keeps its tools per run: no settings file is touched.
    assert!(connected.get("settings_file").is_none(), "{connected}");
    let list = client.ok("harness.list", json!({})).await;
    assert_eq!(row(&list, "claude_code")["state"], "connected");
    assert_ne!(row(&list, "codex")["state"], "connected");

    // The agent names no command: the connected program runs.
    let (company, agent, _task) = company_with_agent(
        &mut client,
        json!({"env": {"ZEROHEAD_FAKE_SCENARIO": "complete_task"}}),
    )
    .await;
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let all = runs(&mut client, &company).await;
        if all.len() == 1 && all[0]["status"] == "succeeded" {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{all:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Disconnect: the next request to run says so again.
    let after = client
        .ok("harness.disconnect", json!({"harness": "claude_code"}))
        .await["harness"]
        .clone();
    assert_ne!(after["state"], "connected");
    let refused = client
        .call(
            "agents.run_now",
            json!({"company_id": company["id"], "agent_id": agent["id"]}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.message.contains("Connect Claude Code first"),
        "{}",
        refused.message
    );
    server.stop().await;
}

#[tokio::test]
async fn only_agent_tools_can_be_connected_and_a_missing_program_is_said_plainly() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    for method in [
        "harness.connect",
        "harness.disconnect",
        "harness.install",
        "harness.check",
    ] {
        assert_eq!(
            client.fails(method, json!({"harness": "process"})).await,
            "invalid",
            "{method}"
        );
    }
    for bad in ["claude", "relative/claude", "/no/such/program"] {
        let error = client
            .call("harness.connect", json!({"harness": "codex", "path": bad}))
            .await
            .unwrap_err();
        assert_eq!(error.code, zerohead_core::ErrorCode::Invalid, "{bad}");
    }
    // Nothing was recorded by the failures.
    let list = client.ok("harness.list", json!({})).await;
    assert!(
        list["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["state"] != "connected")
    );
    server.stop().await;
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use zerohead_core::AdapterKind;
    use zerohead_runner::harness::InstallPlan;
    use zerohead_server::harness::HarnessOptions;

    fn script(dir: &std::path::Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn a_program_that_does_not_run_is_not_connected_and_sign_in_is_read_from_its_words() {
        let server = TestServer::start_unconnected().await;
        let mut client = server.client().await;
        let programs = tempfile::tempdir().unwrap();

        let broken = script(programs.path(), "broken", "echo boom >&2; exit 3");
        let error = client
            .call(
                "harness.connect",
                json!({"harness": "codex", "path": broken}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, zerohead_core::ErrorCode::Invalid);
        assert!(
            error.message.contains("did not run") && error.message.contains("boom"),
            "{}",
            error.message
        );
        let list = client.ok("harness.list", json!({})).await;
        assert_ne!(row(&list, "codex")["state"], "connected");

        // Not signed in is said, and does not stop Connect.
        let signed_out = script(
            programs.path(),
            "codex",
            "case \"$1\" in --version) echo 'codex-cli 9.9.9';; *) echo 'Not logged in'; exit 1;; esac",
        );
        let connected = client
            .ok(
                "harness.connect",
                json!({"harness": "codex", "path": signed_out}),
            )
            .await["harness"]
            .clone();
        assert_eq!(connected["state"], "connected");
        assert_eq!(connected["version"], "codex-cli 9.9.9");
        assert_eq!(connected["check"]["sign_in"], "not_signed_in");

        // A program that hangs is stopped at the limit, not waited for. (The limit is 15
        // seconds; this one only proves a slow but finishing program is fine.)
        let slow = script(programs.path(), "slow", "sleep 1; echo 'pi 1.0'");
        let connected = client
            .ok("harness.connect", json!({"harness": "pi", "path": slow}))
            .await["harness"]
            .clone();
        assert_eq!(connected["version"], "pi 1.0");
        // Pi has no status command: it is not guessed.
        assert_eq!(connected["check"]["sign_in"], "unknown");
        server.stop().await;
    }

    #[tokio::test]
    async fn cursor_gets_one_visible_entry_that_disconnect_removes_and_nothing_else() {
        let server = TestServer::start_unconnected().await;
        let mut client = server.client().await;
        let home = server.dir.path().join("home");
        let settings = home.join(".cursor/mcp.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        let owners = "{\n  \"mcpServers\": {\n    \"mine\": {\"url\": \"http://example.test/mcp\"}\n  },\n  \"theme\": [1, 2.50]\n}\n";
        std::fs::write(&settings, owners).unwrap();

        let connected = client
            .ok(
                "harness.connect",
                json!({"harness": "cursor", "path": fake_path()}),
            )
            .await["harness"]
            .clone();
        assert_eq!(
            connected["settings_file"],
            settings.to_string_lossy().as_ref()
        );
        let text = std::fs::read_to_string(&settings).unwrap();
        let found: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            found["mcpServers"]["zerohead"],
            json!({
                "url": "${env:ZEROHEAD_MCP_URL}",
                "headers": {"Authorization": "Bearer ${env:ZEROHEAD_MCP_TOKEN}"}
            })
        );
        // No secret is in it, and the owner's own entry is untouched.
        assert!(!text.contains("tok_") && !text.contains("127.0.0.1"));
        assert_eq!(
            found["mcpServers"]["mine"],
            json!({"url": "http://example.test/mcp"})
        );

        let after = client
            .ok("harness.disconnect", json!({"harness": "cursor"}))
            .await["harness"]
            .clone();
        assert_ne!(after["state"], "connected");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), owners);
        // Disconnecting again changes nothing and is not an error.
        client
            .ok("harness.disconnect", json!({"harness": "cursor"}))
            .await;
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), owners);
        server.stop().await;
    }

    #[tokio::test]
    async fn cursor_is_not_connected_when_an_entry_of_that_name_is_the_owners() {
        let server = TestServer::start_unconnected().await;
        let mut client = server.client().await;
        let settings = server.dir.path().join("home/.cursor/mcp.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        let owners = "{\"mcpServers\": {\"zerohead\": {\"url\": \"http://mine.test/\"}}}";
        std::fs::write(&settings, owners).unwrap();
        let error = client
            .call(
                "harness.connect",
                json!({"harness": "cursor", "path": fake_path()}),
            )
            .await
            .unwrap_err();
        assert!(
            error.message.contains("not zerohead's"),
            "{}",
            error.message
        );
        assert!(
            !error.message.contains("run did not start"),
            "{}",
            error.message
        );
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), owners);
        let list = client.ok("harness.list", json!({})).await;
        assert_ne!(row(&list, "cursor")["state"], "connected");
        server.stop().await;
    }

    fn plan(command: &str) -> InstallPlan {
        InstallPlan {
            shown: command.to_owned(),
            argv: ["sh", "-c", command].map(str::to_owned).to_vec(),
            env: Vec::new(),
        }
    }

    async fn wait_install(client: &mut common::Client, harness: &str) -> Value {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let list = client.ok("harness.list", json!({})).await;
            let run = row(&list, harness)["install"]["run"].clone();
            if !run.is_null() && run["state"] != "running" {
                return run;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the install never ended"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    #[tokio::test]
    async fn the_installer_runs_only_when_asked_in_the_background_and_says_how_it_ended() {
        let marker = tempfile::tempdir().unwrap();
        let done = marker.path().join("installed");
        let good = format!("echo downloading; echo done > '{}'", done.display());
        let server = TestServer::start_unconnected_with({
            let good = good.clone();
            move |config| {
                config.harness = HarnessOptions {
                    home: config.harness.home.clone(),
                    search: Some(Vec::new()),
                    installs: vec![
                        (AdapterKind::Codex, plan(&good)),
                        (AdapterKind::Pi, plan("echo no space left >&2; exit 7")),
                    ],
                };
            }
        })
        .await;
        let mut client = server.client().await;

        // Listing and connecting never run it.
        client.ok("harness.list", json!({})).await;
        let listed = client.ok("harness.list", json!({})).await;
        assert_eq!(row(&listed, "codex")["install"]["command"], good);
        assert_eq!(row(&listed, "codex")["install"]["supported"], true);
        assert!(!done.exists());

        let started = client
            .ok(
                "harness.install",
                json!({"harness": "codex", "confirm": good}),
            )
            .await;
        assert!(started["harness"]["install"]["run"].is_object());
        let run = wait_install(&mut client, "codex").await;
        assert_eq!(run["state"], "succeeded", "{run}");
        let output = run["output"].as_array().unwrap();
        assert!(
            output.iter().any(|line| line == "downloading"),
            "{output:?}"
        );
        assert!(done.exists());
        // It installed; it did not connect, and no agent run was started.
        let list = client.ok("harness.list", json!({})).await;
        assert_ne!(row(&list, "codex")["state"], "connected");

        let started = client
            .ok(
                "harness.install",
                json!({"harness": "pi", "confirm": "echo no space left >&2; exit 7"}),
            )
            .await;
        assert!(started["harness"]["install"]["run"].is_object());
        let run = wait_install(&mut client, "pi").await;
        assert_eq!(run["state"], "failed");
        assert!(
            run["error"]
                .as_str()
                .unwrap()
                .contains("exited with code 7"),
            "{run}"
        );
        assert!(
            run["output"]
                .as_array()
                .unwrap()
                .iter()
                .any(|line| line == "no space left"),
            "{run}"
        );
        // Nothing else was installed.
        assert_eq!(
            client
                .fails("harness.install", json!({"harness": "http"}))
                .await,
            "invalid"
        );
        server.stop().await;
    }

    #[tokio::test]
    async fn a_harness_that_is_installed_or_connected_is_not_installed_again() {
        let server = TestServer::start_unconnected_with(|config| {
            config.harness.installs = vec![(AdapterKind::Codex, plan("echo hi"))];
        })
        .await;
        let mut client = server.client().await;
        client
            .ok(
                "harness.connect",
                json!({"harness": "codex", "path": fake_path()}),
            )
            .await;
        assert_eq!(
            client
                .fails("harness.install", json!({"harness": "codex"}))
                .await,
            "conflict"
        );
        server.stop().await;
    }
}
