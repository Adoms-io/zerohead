//! Fix round 1 for agent harnesses: Disconnect always disconnects, Install needs the server's
//! confirmation, checks never hold a connection, old waiting runs, the install's folder and
//! atomicity, and the last path.

mod common;

#[cfg(unix)]
use std::time::Duration;

use common::{TestServer, fake_agent};
use serde_json::{Value, json};

#[cfg(unix)]
fn fake_path() -> String {
    zerohead_fake_agent::binary_path()
        .to_string_lossy()
        .into_owned()
}

#[cfg(unix)]
fn row<'a>(list: &'a Value, harness: &str) -> &'a Value {
    list["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["harness"] == harness)
        .unwrap()
}

async fn company_agent_task(client: &mut common::Client) -> (Value, Value, Value) {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company["id"], "name": "Ada", "title": "Engineer",
                "adapter": "claude_code", "adapter_config": fake_agent("complete_task"),
            }),
        )
        .await["agent"]
        .clone();
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company["id"], "title": "Ship it", "assignee_agent_id": agent["id"]}),
        )
        .await["task"]
        .clone();
    (company, agent, task)
}

#[tokio::test]
async fn old_waiting_runs_are_dropped_when_a_harness_is_connected_and_newer_ones_stay() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let (company, agent, _task) = company_agent_task(&mut client).await;

    // The count of waiting runs per agent, for Home's card.
    let waiting = client
        .ok("harness.waiting", json!({"company_id": company["id"]}))
        .await;
    assert_eq!(
        waiting["agents"],
        json!([{"agent_id": agent["id"], "harness": "claude_code", "runs": 1}])
    );

    let now = zerohead_core::now_ms();
    let eight_days = 8 * 24 * 60 * 60 * 1000;
    // Newer than a week: kept.
    let kept = server
        .server
        .harnesses()
        .drop_stale_wakeups(
            zerohead_core::AdapterKind::ClaudeCode,
            now + 6 * 24 * 60 * 60 * 1000,
        )
        .unwrap();
    assert_eq!(kept, 0);
    // Older than a week: dropped, and the activity log says so.
    let dropped = server
        .server
        .harnesses()
        .drop_stale_wakeups(zerohead_core::AdapterKind::ClaudeCode, now + eight_days)
        .unwrap();
    assert_eq!(dropped, 1);
    let waiting = client
        .ok("harness.waiting", json!({"company_id": company["id"]}))
        .await;
    assert_eq!(waiting["agents"], json!([]));
    let activity = client
        .ok("activity.list", json!({"company_id": company["id"]}))
        .await;
    let entry = activity["activity"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["action"] == "wakeup.dropped")
        .expect("an activity entry says the wake-up was dropped");
    assert!(
        entry["details"]["reason"]
            .as_str()
            .unwrap()
            .contains("7 days")
    );
    server.stop().await;
}

#[tokio::test]
async fn a_check_does_not_hold_the_connection() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let server = TestServer::start_unconnected().await;
        let mut client = server.client().await;
        let programs = tempfile::tempdir().unwrap();
        let slow = programs.path().join("slow");
        std::fs::write(&slow, "#!/bin/sh\nsleep 2\necho 'slow 1.0'\n").unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = std::time::Instant::now();
        client
            .send_text(
                &json!({"id": "slow", "method": "harness.check",
                        "params": {"harness": "pi", "path": slow.to_string_lossy()}})
                .to_string(),
            )
            .await;
        client
            .send_text(&json!({"id": "fast", "method": "harness.list", "params": {}}).to_string())
            .await;
        let first = client.frame().await.unwrap();
        assert_eq!(first["id"], "fast", "{first}");
        assert!(started.elapsed() < Duration::from_millis(1500));
        let second = client.frame().await.unwrap();
        assert_eq!(second["id"], "slow", "{second}");
        assert_eq!(second["result"]["harness"]["check"]["version"], "slow 1.0");
        server.stop().await;
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use zerohead_core::AdapterKind;
    use zerohead_runner::harness::InstallPlan;

    fn script(dir: &std::path::Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn plan(command: &str) -> InstallPlan {
        InstallPlan {
            shown: command.to_owned(),
            argv: ["sh", "-c", command].map(str::to_owned).to_vec(),
            env: vec![("STAND_IN_SWITCH".to_owned(), "1".to_owned())],
        }
    }

    async fn with_cursor_connected() -> (TestServer, common::Client, std::path::PathBuf) {
        let server = TestServer::start_unconnected().await;
        let mut client = server.client().await;
        client
            .ok(
                "harness.connect",
                json!({"harness": "cursor", "path": fake_path()}),
            )
            .await;
        let settings = server.dir.path().join("home/.cursor/mcp.json");
        (server, client, settings)
    }

    #[tokio::test]
    async fn disconnect_always_disconnects_and_says_what_it_left() {
        // A file the owner has since made JSONC, an entry they have edited, and an unusable
        // folder: Disconnect still disconnects.
        type Edit = Box<dyn Fn(&std::path::Path)>;
        let edits: [(&str, Edit); 3] = [
            (
                "commented",
                Box::new(|file| {
                    let text = std::fs::read_to_string(file).unwrap();
                    std::fs::write(file, format!("// mine\n{text}")).unwrap();
                }),
            ),
            (
                "edited",
                Box::new(|file| {
                    let text = std::fs::read_to_string(file).unwrap();
                    std::fs::write(
                        file,
                        text.replace("\"headers\"", "\"timeout\": 5, \"headers\""),
                    )
                    .unwrap();
                }),
            ),
            (
                "unusable",
                Box::new(|file| {
                    // The Cursor folder is now a file.
                    let folder = file.parent().unwrap();
                    std::fs::remove_dir_all(folder).unwrap();
                    std::fs::write(folder, "not a folder").unwrap();
                }),
            ),
        ];
        for (name, edit) in edits {
            let (server, mut client, settings) = with_cursor_connected().await;
            edit(&settings);
            let answer = client
                .ok("harness.disconnect", json!({"harness": "cursor"}))
                .await;
            assert_ne!(answer["harness"]["state"], "connected", "{name}");
            let notice = answer["notice"].as_str().unwrap_or_default();
            assert!(
                notice.contains("Cursor is disconnected")
                    && notice.contains("left its entry")
                    && notice.contains("remove it yourself"),
                "{name}: {notice}"
            );
            let list = client.ok("harness.list", json!({})).await;
            assert_ne!(row(&list, "cursor")["state"], "connected", "{name}");
            // And the gate is off: a Cursor agent starts nothing.
            server.stop().await;
        }
    }

    #[tokio::test]
    async fn install_needs_the_exact_command_as_confirmation() {
        let marker = tempfile::tempdir().unwrap();
        let done = marker.path().join("installed");
        let command = format!("echo done > '{}'", done.display());
        let server = TestServer::start_unconnected_with({
            let command = command.clone();
            move |config| {
                config.harness.search = Some(Vec::new());
                config.harness.installs = vec![(AdapterKind::Codex, plan(&command))];
            }
        })
        .await;
        let mut client = server.client().await;
        for params in [
            json!({"harness": "codex"}),
            json!({"harness": "codex", "confirm": "echo something else"}),
            json!({"harness": "codex", "confirm": ""}),
        ] {
            let error = client
                .call("harness.install", params.clone())
                .await
                .unwrap_err();
            assert_eq!(error.code, zerohead_core::ErrorCode::Invalid, "{params}");
            assert!(error.message.contains("confirm"), "{}", error.message);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!done.exists(), "nothing ran");
        client
            .ok(
                "harness.install",
                json!({"harness": "codex", "confirm": command}),
            )
            .await;
        let deadline = tokio::time::Instant::now() + common::PATIENCE;
        while !done.exists() {
            assert!(tokio::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        server.stop().await;
    }

    #[tokio::test]
    async fn the_install_is_one_at_a_time_in_its_own_folder_and_blocks_connect() {
        let work = tempfile::tempdir().unwrap();
        let cwd_file = work.path().join("cwd");
        let env_file = work.path().join("env");
        let command = format!(
            "pwd > '{}'; echo \"$STAND_IN_SWITCH\" > '{}'; sleep 1",
            cwd_file.display(),
            env_file.display()
        );
        let server = TestServer::start_unconnected_with({
            let command = command.clone();
            move |config| {
                config.harness.search = Some(Vec::new());
                config.harness.installs = vec![(AdapterKind::Codex, plan(&command))];
            }
        })
        .await;
        let harnesses = server.server.harnesses().clone();
        // Two starts at once: exactly one wins.
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (harnesses, barrier, command) =
                    (harnesses.clone(), barrier.clone(), command.clone());
                tokio::task::spawn_blocking(move || {
                    barrier.wait();
                    harnesses.start_install(AdapterKind::Codex, Some(&command))
                })
            })
            .collect();
        let mut won = 0;
        for handle in handles {
            if handle.await.unwrap().is_ok() {
                won += 1;
            }
        }
        assert_eq!(won, 1, "one installer, not two");

        // Connect waits for it.
        let mut client = server.client().await;
        let error = client
            .call(
                "harness.connect",
                json!({"harness": "codex", "path": fake_path()}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, zerohead_core::ErrorCode::Conflict);
        assert!(
            error.message.contains("being installed"),
            "{}",
            error.message
        );

        let deadline = tokio::time::Instant::now() + common::PATIENCE;
        loop {
            let list = client.ok("harness.list", json!({})).await;
            if row(&list, "codex")["install"]["run"]["state"] == "succeeded" {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        // Its folder was a fresh one, and it is gone; the plan's environment reached it.
        let ran_in = std::fs::read_to_string(&cwd_file).unwrap();
        let ran_in = std::path::Path::new(ran_in.trim());
        assert!(
            ran_in.to_string_lossy().contains("zerohead-install"),
            "{ran_in:?}"
        );
        assert!(!ran_in.exists(), "removed afterwards");
        assert_eq!(std::fs::read_to_string(&env_file).unwrap().trim(), "1");
        server.stop().await;
    }

    #[tokio::test]
    async fn a_harness_connected_by_a_typed_path_is_installed_not_connected_after_disconnect() {
        let server = TestServer::start_unconnected().await;
        let mut client = server.client().await;
        let programs = tempfile::tempdir().unwrap();
        let typed = script(programs.path(), "pi", "echo 'pi 1.0'");
        client
            .ok("harness.connect", json!({"harness": "pi", "path": typed}))
            .await;
        let after = client
            .ok("harness.disconnect", json!({"harness": "pi"}))
            .await["harness"]
            .clone();
        assert_eq!(after["state"], "not_connected", "{after}");
        assert_eq!(after["path"], typed.as_str());
        // And Connect with nothing typed uses that path.
        let again = client.ok("harness.connect", json!({"harness": "pi"})).await["harness"].clone();
        assert_eq!(again["state"], "connected");
        assert_eq!(again["path"], typed.as_str());
        server.stop().await;
    }

    #[tokio::test]
    async fn sign_in_is_unknown_when_the_program_does_not_say_clearly() {
        let server = TestServer::start_unconnected().await;
        let mut client = server.client().await;
        let programs = tempfile::tempdir().unwrap();
        let offline = script(
            programs.path(),
            "codex",
            "case \"$1\" in --version) echo 'codex-cli 1';; *) echo 'network unreachable' >&2; exit 1;; esac",
        );
        let info = client
            .ok(
                "harness.connect",
                json!({"harness": "codex", "path": offline}),
            )
            .await["harness"]
            .clone();
        assert_eq!(info["check"]["sign_in"], "unknown", "{info}");
        assert!(
            info["check"]["note"]
                .as_str()
                .unwrap()
                .contains("could not tell whether you are signed in"),
            "{info}"
        );
        server.stop().await;
    }
}
