//! Server integration tests for Company templates and portable export/import (`plan/36`,
//! API level 36).

mod common;

use std::collections::VecDeque;
use std::time::Duration;

use base64::Engine as _;
use common::{PATIENCE, TestServer};
use flate2::read::GzDecoder;
use flate2::{Compression, GzBuilder};
use serde_json::{Value, json};
use tar::{Archive, Builder, EntryType, Header};
use zerohead_core::{AdapterKind, ErrorCode, RpcError};
use zerohead_link::testing::{FakeChannel, FakeService};
use zerohead_link::{
    ConnectConfig, LoginPoll, account_info, generate_computer_keys, poll_device_login,
    register_computer, start_device_login,
};
use zerohead_server::connect_link::{self, StoredLink};

#[tokio::test]
async fn templates_list_and_starter_templates_import_paused_with_zero_runs() {
    let server = TestServer::start().await;
    let mut client = server.client().await;

    let listed = client.ok("templates.list", json!({})).await;
    let templates = listed["templates"].as_array().unwrap();
    assert_eq!(templates.len(), 3);
    let ids: Vec<&str> = templates
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "solo-saas-founder",
            "software-eng-team",
            "growth-outreach-studio"
        ]
    );

    for id in ids {
        let preview = client
            .ok(
                "companies.import_preview",
                json!({ "source": { "kind": "template", "template_id": id } }),
            )
            .await;
        assert!(preview["warnings"].as_array().unwrap().is_empty());

        let imported = client
            .ok(
                "companies.import",
                json!({
                    "source": { "kind": "template", "template_id": id },
                    "name": format!("My {id}"),
                }),
            )
            .await;
        let company_id = imported["company"]["id"].as_str().unwrap();
        assert_eq!(imported["company"]["name"], format!("My {id}"));

        let agents = client
            .ok("agents.list", json!({ "company_id": company_id }))
            .await["agents"]
            .as_array()
            .unwrap()
            .clone();
        assert!(!agents.is_empty());
        assert!(
            agents.iter().all(|a| a["status"] == "paused"),
            "all imported agents must start paused"
        );

        let routines = client
            .ok("routines.list", json!({ "company_id": company_id }))
            .await["routines"]
            .as_array()
            .unwrap()
            .clone();
        assert!(
            routines.iter().all(|r| r["paused"] == true),
            "all imported routines must start paused"
        );

        let runs = client
            .ok("runs.list", json!({ "company_id": company_id }))
            .await["runs"]
            .as_array()
            .unwrap()
            .clone();
        assert!(runs.is_empty(), "importing must start zero runs ($0 spend)");
    }

    server.stop().await;
}

#[tokio::test]
async fn export_strips_secrets_and_runtime_and_reimports_cleanly_over_archive_base64() {
    let server = TestServer::start().await;
    let mut client = server.client().await;

    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();

    let project = client
        .ok(
            "projects.create",
            json!({
                "company_id": company_id,
                "name": "Web App",
                "path": "/tmp/secret-local-project"
            }),
        )
        .await["project"]
        .clone();

    let team = client
        .ok(
            "teams.create",
            json!({ "company_id": company_id, "name": "Engineering" }),
        )
        .await["team"]
        .clone();

    client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "paused": true,
                "adapter_config": {
                    "model": "sonnet",
                    "env": { "MY_SECRET_KEY": "super-secret-value-12345" }
                },
                "instructions": "Build carefully."
            }),
        )
        .await;

    // Put a team memory page and an accidental secret in knowledge memory
    client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": format!("teams/{}/guide.md", team["id"].as_str().unwrap()),
                "content": "# Guide\nWrite tests.",
                "message": "add team guide"
            }),
        )
        .await;
    let fake_gh_token = "ghp_1234567890abcdef1234567890abcdef";
    client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "knowledge/notes.md",
                "content": format!("leaked = {fake_gh_token}"),
                "message": "oops"
            }),
        )
        .await;

    // Create a runtime task (should not be exported by default)
    client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Private runtime task",
                "project_id": project["id"]
            }),
        )
        .await;

    // Strict export fails without leaking the secret value
    let err = client
        .call(
            "companies.export",
            json!({ "company_id": company_id, "strict": true }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);
    assert!(err.message.contains("memory/knowledge/notes.md:1"));
    assert!(!err.message.contains(fake_gh_token));

    // Default export warns and returns archive_base64
    let exported = client
        .ok("companies.export", json!({ "company_id": company_id }))
        .await;
    assert_eq!(exported["warnings"].as_array().unwrap().len(), 1);
    let b64 = exported["archive_base64"].as_str().unwrap();
    let archive_bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap();

    // Verify archive contents directly
    let decoder = GzDecoder::new(archive_bytes.as_slice());
    let mut tar = Archive::new(decoder);
    let mut paths = Vec::new();
    let mut toml_text = String::new();
    for entry in tar.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        if path == "company.toml" {
            std::io::Read::read_to_string(&mut entry, &mut toml_text).unwrap();
        }
        paths.push(path);
    }
    assert!(!toml_text.contains("super-secret-value-12345"));
    assert!(!toml_text.contains("MY_SECRET_KEY"));
    assert!(!toml_text.contains("/tmp/secret-local-project"));
    assert!(!toml_text.contains("Private runtime task"));
    assert!(paths.contains(&"memory/teams/engineering/guide.md".to_owned()));

    // Import archive_base64 back into a new company
    let imported = client
        .ok(
            "companies.import",
            json!({
                "source": { "kind": "archive_base64", "data": b64 },
                "name": "Acme Clone",
                "introduce_on_resume": true
            }),
        )
        .await;
    let new_id = imported["company"]["id"].as_str().unwrap();
    assert_eq!(imported["teams_created"], 1);
    assert_eq!(imported["agents_created"], 1);
    assert_eq!(imported["projects_created"], 1);

    let new_projects = client
        .ok("projects.list", json!({ "company_id": new_id }))
        .await["projects"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(new_projects[0]["path"], "");

    // Introduce on resume queued an intro task while keeping agent paused
    let new_tasks = client
        .ok("tasks.list", json!({ "company_id": new_id }))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(new_tasks.len(), 1);
    let new_agents = client
        .ok("agents.list", json!({ "company_id": new_id }))
        .await["agents"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(new_agents[0]["status"], "paused");

    server.stop().await;
}

#[tokio::test]
async fn importer_rejects_traversal_and_remaps_harnesses() {
    let server = TestServer::start_unconnected().await;
    // Connect only Codex on this machine
    let fake = zerohead_fake_agent::binary_path();
    server
        .server
        .harnesses()
        .connect(AdapterKind::Codex, fake.to_str())
        .await
        .unwrap();

    let mut client = server.client().await;
    let preview = client
        .ok(
            "companies.import_preview",
            json!({
                "source": { "kind": "template", "template_id": "solo-saas-founder" }
            }),
        )
        .await;
    let agents = preview["agents"].as_array().unwrap();
    let ada = agents.iter().find(|a| a["agent_slug"] == "ada").unwrap();
    assert_eq!(ada["recommended_adapter"], "claude_code");
    assert_eq!(ada["target_adapter"], "codex");
    assert_eq!(ada["remapped"], true);
    assert_eq!(ada["target_model"], Value::Null);

    // Reject symlink archive upload
    let mut sym_buf = Vec::new();
    {
        let gz = GzBuilder::new().write(&mut sym_buf, Compression::default());
        let mut builder = Builder::new(gz);
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("/etc/passwd").unwrap();
        header.set_cksum();
        builder
            .append_data(&mut header, "company.toml", &[][..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }
    let bad_b64 = base64::engine::general_purpose::STANDARD.encode(sym_buf);
    let err = client
        .call(
            "companies.import_preview",
            json!({ "source": { "kind": "archive_base64", "data": bad_b64 } }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    server.stop().await;
}

#[tokio::test]
async fn remote_connect_session_refuses_filesystem_paths_but_allows_templates_and_uploads() {
    let service = FakeService::start().await;
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("expected immediate approval");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    let keys = generate_computer_keys();
    let computer = register_computer(&cfg, &session, "test computer", &keys)
        .await
        .unwrap();
    let stored = StoredLink {
        service_url: service.url.as_str().trim_end_matches('/').to_owned(),
        computer,
        keys,
        account,
        linked_at: 1,
    };

    let server = TestServer::start_with(|config| {
        connect_link::save(&config.home, &stored).unwrap();
    })
    .await;
    let mut local_client = server.client().await;
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let status = local_client.ok("connect.status", json!({})).await;
        if status["status"]["relay"] == "online" {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let phone = service.add_device("Phone");
    let mut channel = service.connect(&phone);
    let mut next_id = 0u64;
    let mut events = VecDeque::new();
    fn send_remote(
        channel: &mut FakeChannel,
        next_id: &mut u64,
        method: &str,
        params: Value,
    ) -> String {
        *next_id += 1;
        let id = next_id.to_string();
        let req = json!({"id": id, "method": method, "params": params}).to_string();
        let mut msg = vec![0x00u8];
        msg.extend_from_slice(req.as_bytes());
        channel.send(&msg);
        id
    }

    async fn recv_reply(
        channel: &mut FakeChannel,
        events: &mut VecDeque<Value>,
        expected_id: &str,
    ) -> Result<Value, RpcError> {
        loop {
            let piece = channel.recv(PATIENCE).await.expect("channel open");
            assert_eq!(piece[0], 0x00);
            let mut batch: VecDeque<Value> = zerohead_link::testing::envelopes(&piece[1..])
                .unwrap()
                .into();
            while let Some(frame) = batch.pop_front() {
                if frame.get("event").is_some() {
                    events.push_back(frame);
                    continue;
                }
                assert_eq!(frame["id"], expected_id);
                return match frame["ok"].as_bool() {
                    Some(true) => Ok(frame["result"].clone()),
                    _ => Err(serde_json::from_value(frame["error"].clone()).unwrap()),
                };
            }
        }
    }

    // Remote templates.list works
    let id1 = send_remote(&mut channel, &mut next_id, "templates.list", json!({}));
    let r1 = recv_reply(&mut channel, &mut events, &id1).await.unwrap();
    assert_eq!(r1["templates"].as_array().unwrap().len(), 3);

    // Remote Path import is refused
    let id2 = send_remote(
        &mut channel,
        &mut next_id,
        "companies.import_preview",
        json!({ "source": { "kind": "path", "path": "/tmp/bundle" } }),
    );
    let r2 = recv_reply(&mut channel, &mut events, &id2)
        .await
        .unwrap_err();
    assert_eq!(r2.code, ErrorCode::Conflict);

    // Remote out_path export is refused
    let imported = local_client
        .ok(
            "companies.import",
            json!({ "source": { "kind": "template", "template_id": "solo-saas-founder" } }),
        )
        .await;
    let company_id = imported["company"]["id"].as_str().unwrap();
    let id3 = send_remote(
        &mut channel,
        &mut next_id,
        "companies.export",
        json!({ "company_id": company_id, "out_path": "/tmp/out.zerohead.tar.gz" }),
    );
    let r3 = recv_reply(&mut channel, &mut events, &id3)
        .await
        .unwrap_err();
    assert_eq!(r3.code, ErrorCode::Conflict);

    drop(channel);
    server.stop().await;
    drop(service);
}
