//! Composio's CLI on `/ws`, against a stand-in program. Nothing here runs the real CLI or
//! contacts Composio. The stand-in is a shell script, so this runs on Unix only.
#![cfg(unix)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use common::TestServer;
use serde_json::json;

fn stand_in(dir: &Path) -> std::path::PathBuf {
    let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../connectors/tests/fixtures/composio_cli/composio");
    let state = dir.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let bin = dir.join("composio");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\nexport COMPOSIO_CLI_STANDIN_STATE='{}'\nexec '{}' \"$@\"\n",
            state.display(),
            script.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

#[tokio::test]
async fn sign_in_install_and_connect_go_through_the_stand_in() {
    let home = tempfile::tempdir().unwrap();
    let bin = stand_in(home.path());
    let marker = home.path().join("installed");
    let install = format!("echo installed > '{}'", marker.display());
    let server = TestServer::start_unconnected_with({
        let bin = bin.clone();
        let install = install.clone();
        move |config| {
            config.composio_cli.program = Some(bin);
            config.composio_cli.search_path = false;
            config.composio_cli.install_command = Some(install);
        }
    })
    .await;
    let mut client = server.client().await;

    let before = client.ok("composio.cli_status", json!({})).await;
    assert_eq!(before["found"], true);
    assert_eq!(before["version_ok"], true);
    assert_eq!(before["phase"], "signed_out");
    assert_eq!(before["needed_version"], "0.6.6");
    assert!(before["login_url"].is_null());
    assert!(!before.to_string().contains("uak_"));
    assert!(!before.to_string().contains("ak_"));

    let started = client.ok("composio.cli_login", json!({})).await;
    assert_eq!(started["phase"], "waiting");
    let url = started["login_url"].as_str().unwrap();
    assert!(url.starts_with("https://"), "{url}");
    assert!(!started.to_string().contains("uak_"));

    let mut signed = started;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while signed["phase"] != "signed_in" {
        assert!(tokio::time::Instant::now() < deadline, "{signed}");
        tokio::time::sleep(Duration::from_millis(30)).await;
        signed = client.ok("composio.cli_status", json!({})).await;
    }
    assert_eq!(signed["email"], "ada@example.com");
    assert_eq!(signed["calls"], "cli");
    assert!(signed["login_url"].is_null());

    let company = client.ok("companies.create", json!({"name": "Ada"})).await;
    let company_id = company["company"]["id"].clone();
    let connected = client
        .ok(
            "composio.connect",
            json!({"company_id": company_id, "toolkit": "gmail"}),
        )
        .await;
    assert_eq!(
        connected["redirect_url"],
        "https://connect.composio.dev/link/test"
    );
    let connector_id = connected["connector"]["id"].clone();
    let tools = client
        .ok(
            "composio.toolkit_tools",
            json!({"company_id": company_id, "connector_id": connector_id}),
        )
        .await;
    let names: Vec<_> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["GMAIL_SEND_EMAIL"]);

    let refused = client
        .fails("composio.cli_install", json!({"confirm": "echo no"}))
        .await;
    assert_eq!(refused, "invalid");
    let installing = client
        .ok("composio.cli_install", json!({"confirm": install}))
        .await;
    assert!(
        installing["install"]["state"] == "running"
            || installing["install"]["state"] == "succeeded",
        "{installing}"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !marker.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the installer did not run"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    let out = client.ok("composio.cli_logout", json!({})).await;
    assert_eq!(out["phase"], "signed_out");
    assert!(out["email"].is_null());

    std::fs::write(home.path().join("state").join("version"), "9.9.9").unwrap();
    let wrong = client.fails("composio.cli_login", json!({})).await;
    assert_eq!(wrong, "invalid");

    server.stop().await;
}

#[tokio::test]
async fn bare_url_link_output_connects_and_discovers_account_via_poller() {
    let home = tempfile::tempdir().unwrap();
    let bin = stand_in(home.path());
    let state_dir = home.path().join("state");
    std::fs::write(state_dir.join("bare_link"), "1").unwrap();
    std::fs::write(state_dir.join("accounts.json"), "{}").unwrap();

    let server = TestServer::start_unconnected_with({
        let bin = bin.clone();
        move |config| {
            config.composio_cli.program = Some(bin);
            config.composio_cli.search_path = false;
        }
    })
    .await;
    let mut client = server.client().await;

    let started = client.ok("composio.cli_login", json!({})).await;
    assert_eq!(started["phase"], "waiting");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let st = client.ok("composio.cli_status", json!({})).await;
        if st["phase"] == "signed_in" {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{st}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    let company = client.ok("companies.create", json!({"name": "Ada"})).await;
    let company_id = company["company"]["id"].clone();
    let connected = client
        .ok(
            "composio.connect",
            json!({"company_id": company_id, "toolkit": "slack"}),
        )
        .await;
    assert_eq!(
        connected["redirect_url"],
        "https://dashboard.composio.dev/ada/~/connect/apps/slack?open=true"
    );
    assert!(connected["connected_account_id"].is_null());
    assert_eq!(connected["status"], "pending");

    // Simulate the owner finishing OAuth in the browser.
    std::fs::write(
        state_dir.join("accounts.json"),
        r#"{"slack":[{"id":"ca_slack_new","status":"ACTIVE","display_name":"ada@example.com"}]}"#,
    )
    .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let list = client
            .ok("connectors.list", json!({"company_id": company_id}))
            .await;
        let conn = &list["connectors"][0];
        if conn["composio"]["account_status"] == "active" {
            assert_eq!(conn["composio"]["account_id"], "ca_slack_new");
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{list}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    server.stop().await;
}
