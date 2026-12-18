//! Composio triggers end to end (`plan/11` §6, milestones 5–6): the stand-in Composio server
//! signs an event and posts it to the hook address the link crate's stand-in Connect service gave;
//! the service seals and queues it, the relay hands it to the computer, and the server checks it
//! and records it. Nothing here contacts Composio, Connect or any outside service.

mod common;
#[path = "../../connectors/tests/composio_standin/mod.rs"]
mod composio_standin;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use common::{Client, HoldingAdapter, PATIENCE, next_run};
use composio_standin::{ComposioStandin, FakeAccount};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use zerohead_connectors::Limits;
use zerohead_engine::EngineConfig;
use zerohead_link::testing::FakeService;
use zerohead_link::{
    ConnectConfig, LoginPoll, account_info, generate_computer_keys, poll_device_login,
    register_computer, start_device_login,
};
use zerohead_runner::RunSpec;
use zerohead_server::connect_link::{self, StoredLink};
use zerohead_server::{Config, PushMessage, PushTransport, Server};

struct NoPush;

impl PushTransport for NoPush {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        Err("tests do not contact push services".into())
    }
}

fn made_up_key() -> String {
    ["made", "up", "composio", "trigger", "key", "777"].join("-")
}

async fn link_at(service: &FakeService) -> StoredLink {
    let cfg = ConnectConfig::new(service.url.clone()).unwrap();
    let login = start_device_login(&cfg).await.unwrap();
    let LoginPoll::Approved(session) = poll_device_login(&cfg, &login).await.unwrap() else {
        panic!("the stand-in approves at once");
    };
    let account = account_info(&cfg, &session).await.unwrap();
    let keys = generate_computer_keys();
    let computer = register_computer(&cfg, &session, "test computer", &keys)
        .await
        .unwrap();
    StoredLink {
        service_url: service.url.as_str().trim_end_matches('/').to_owned(),
        computer,
        keys,
        account,
        linked_at: 1,
    }
}

fn config(home: &std::path::Path) -> Config {
    Config {
        home: home.join("data"),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        web_dir: Some(home.join("no-web-app")),
        allowed_hosts: Vec::new(),
        engine: EngineConfig {
            tick: Duration::from_millis(20),
            max_runs: 4,
            ..EngineConfig::default()
        },
        max_runs_override: None,
        push: Some(Arc::new(NoPush)),
        connect_url: None,
        update: Default::default(),
        composio_cli: zerohead_server::ComposioCliOptions {
            search_path: false,
            ..Default::default()
        },
        harness: zerohead_server::harness::HarnessOptions {
            home: Some(home.join("home")),
            search: Some(Vec::new()),
            ..Default::default()
        },
    }
}

async fn start(
    home: &std::path::Path,
    standin: &ComposioStandin,
) -> (Server, Client, UnboundedReceiver<RunSpec>) {
    let mut cfg = config(home);
    let specs = HoldingAdapter::install(&mut cfg);
    let server = Server::start_with_composio_for_test(
        cfg,
        Limits::default(),
        standin.url.clone(),
        Duration::from_millis(40),
    )
    .await
    .unwrap();
    let fake = zerohead_fake_agent::binary_path();
    for kind in zerohead_runner::harness::HARNESSES {
        server
            .harnesses()
            .connect(kind, fake.to_str())
            .await
            .unwrap();
    }
    let code = server
        .store()
        .create_pairing_code(Duration::from_secs(60))
        .unwrap();
    let url = format!("http://{}/api/pair", server.address());
    let (status, body) =
        common::post(&url, None, json!({"code": code, "device_name": "Test"})).await;
    assert_eq!(status, 200, "{body}");
    let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", server.address()))
        .await
        .unwrap();
    let mut client = Client::from_socket(socket);
    client
        .ok("auth.login", json!({"token": body["token"]}))
        .await;
    (server, client, specs)
}

async fn until_online(client: &mut Client) {
    tokio::time::timeout(PATIENCE, async {
        loop {
            let status = client.ok("connect.status", json!({})).await;
            if status["status"]["relay"] == "online" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("the relay never came online");
}

async fn events(client: &mut Client, company: &str) -> Vec<Value> {
    client
        .ok("triggers.events", json!({"company_id": company}))
        .await["events"]
        .as_array()
        .unwrap()
        .clone()
}

async fn until_events(client: &mut Client, company: &str, count: usize) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let list = events(client, company).await;
        if list.len() >= count {
            return list;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "only {} of {count} events were recorded",
            list.len()
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn events_reach_a_sleeping_computer_through_connect_and_make_one_task_and_one_run() {
    let api_key = made_up_key();
    let standin = ComposioStandin::start(&api_key).await;
    let service = FakeService::start().await;
    let stored = link_at(&service).await;
    let computer_id = stored.computer.computer_id.clone();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    connect_link::save(&dir.path().join("data"), &stored).unwrap();

    let (server, mut client, specs) = start(dir.path(), &standin).await;
    until_online(&mut client).await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("composio.set_key", json!({"api_key": api_key}))
        .await;

    // Triggers on: Connect gives the hook address, Composio gets it and answers its secret.
    let status = client
        .ok("composio.set_triggers", json!({"on": true}))
        .await;
    assert_eq!(status["triggers"]["on"], true);
    assert_eq!(status["triggers"]["linked"], true);
    let subscription = standin.subscription().unwrap();
    assert!(subscription.url.starts_with(&format!(
        "{}/hooks/{computer_id}/",
        service.url.as_str().trim_end_matches('/')
    )));
    assert!(!status.to_string().contains(&subscription.secret));
    let instance = std::fs::read(dir.path().join("data/instance.sqlite")).unwrap();
    assert!(
        !instance
            .windows(subscription.secret.len())
            .any(|w| w == subscription.secret.as_bytes()),
        "the webhook secret is sealed"
    );

    // Gmail, signed in, and an agent.
    let connected = client
        .ok(
            "composio.connect",
            json!({"company_id": company, "toolkit": "gmail"}),
        )
        .await;
    let connector = connected["connector"]["id"].as_str().unwrap().to_owned();
    let account = connected["connected_account_id"]
        .as_str()
        .unwrap()
        .to_owned();
    standin.set_account_status(&account, "ACTIVE");
    tokio::time::timeout(PATIENCE, async {
        loop {
            let list = client
                .ok("composio.accounts", json!({"company_id": company}))
                .await;
            if list["accounts"][0]["status"] == "active" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    let agent = client
        .ok(
            "agents.create",
            json!({"company_id": company, "name": "Sol", "title": "Inbox",
                   "adapter": "claude_code", "instructions": "Read mail."}),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let types = client
        .ok(
            "triggers.types",
            json!({"company_id": company, "connector_id": connector}),
        )
        .await;
    assert_eq!(types["types"][0]["slug"], "GMAIL_NEW_GMAIL_MESSAGE");
    let trigger = client
        .ok(
            "triggers.create",
            json!({"company_id": company, "connector_id": connector,
                   "slug": "GMAIL_NEW_GMAIL_MESSAGE", "config": {"labelIds": "INBOX"},
                   "rule": "create_task", "agent_id": agent,
                   "template": "New email from {from}: {subject}"}),
        )
        .await["trigger"]
        .clone();
    assert_eq!(trigger["per_hour"], 6);
    assert_eq!(trigger["per_day"], 30);
    let composio_trigger = standin.trigger_instances()[0].id.clone();
    // A change refused in part changes nothing, here or at Composio.
    let refused = client
        .call(
            "triggers.update",
            json!({"company_id": company, "trigger_id": trigger["id"],
                   "paused": true, "per_day": 61}),
        )
        .await
        .unwrap_err()
        .message;
    assert!(refused.contains("at most 60"), "{refused}");
    assert!(standin.trigger_instances()[0].enabled);

    // The computer sleeps: events wait at Connect, sealed.
    client.close().await;
    tokio::time::timeout(PATIENCE, server.shutdown())
        .await
        .unwrap();
    for n in 0..3 {
        let (headers, body) = standin.signed_trigger_event(
            &composio_trigger,
            &format!("msg_{n}"),
            now_s(),
            json!({"from": "ada@example.com", "subject": format!("Hello {n}")}),
        );
        assert_eq!(standin.deliver(&headers, &body).await, 200);
    }
    // One with a signature that does not verify, and one sent twice.
    let (mut headers, body) =
        standin.signed_trigger_event(&composio_trigger, "msg_forged", now_s(), json!({}));
    headers
        .iter_mut()
        .find(|(name, _)| name == "webhook-signature")
        .unwrap()
        .1 = "v1,AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into();
    assert_eq!(standin.deliver(&headers, &body).await, 200);
    let (headers, body) = standin.signed_trigger_event(
        &composio_trigger,
        "msg_0",
        now_s(),
        json!({"from": "ada@example.com", "subject": "Hello 0"}),
    );
    assert_eq!(standin.deliver(&headers, &body).await, 200);
    assert_eq!(service.queued_hooks(&computer_id), 5);

    // It wakes: every event is handed over, checked, and removed only once handled.
    let (server, mut client, mut specs2) = start(dir.path(), &standin).await;
    drop(specs);
    until_online(&mut client).await;
    let list = until_events(&mut client, &company, 3).await;
    tokio::time::timeout(PATIENCE, async {
        while service.queued_hooks(&computer_id) > 0 {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("the deliveries were never acknowledged");
    let list = if list.len() < 3 {
        until_events(&mut client, &company, 3).await
    } else {
        list
    };
    assert_eq!(
        list.len(),
        3,
        "the forged one and the repeat are not recorded: {list:?}"
    );
    let mut outcomes: Vec<&str> = list
        .iter()
        .map(|e| e["outcome"].as_str().unwrap())
        .collect();
    outcomes.sort();
    assert_eq!(outcomes, ["added_to_task", "added_to_task", "created_task"]);

    let tasks = client
        .ok("tasks.list", json!({"company_id": company}))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["title"], "New email from ada@example.com: Hello 0");
    let run = next_run(&mut specs2).await;
    assert_eq!(run.agent_id.as_str(), agent);
    assert!(
        tokio::time::timeout(Duration::from_millis(500), specs2.recv())
            .await
            .is_err(),
        "the notes wake nobody"
    );

    // Composio says the account expired: the connector needs the owner again.
    let (headers, body) = standin.signed_expired_event(&account, "msg_expired", now_s());
    assert_eq!(standin.deliver(&headers, &body).await, 200);
    tokio::time::timeout(PATIENCE, async {
        loop {
            let list = client
                .ok("composio.accounts", json!({"company_id": company}))
                .await;
            if list["accounts"][0]["status"] == "expired" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("the account was never marked expired");

    // The owner signs in again; the same expiry event, sent again, changes nothing.
    standin.set_account_status(&account, "ACTIVE");
    let refreshed = client
        .ok(
            "composio.accounts",
            json!({"company_id": company, "refresh": true}),
        )
        .await;
    assert_eq!(refreshed["accounts"][0]["status"], "active");
    let (headers, body) = standin.signed_expired_event(&account, "msg_expired", now_s());
    assert_eq!(standin.deliver(&headers, &body).await, 200);
    tokio::time::timeout(PATIENCE, async {
        while service.queued_hooks(&computer_id) > 0 {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("the repeat was never acknowledged");
    let list = client
        .ok("composio.accounts", json!({"company_id": company}))
        .await;
    assert_eq!(
        list["accounts"][0]["status"], "active",
        "a repeated webhook-id is handled once"
    );

    // Triggers off: the subscription and the hook address go.
    let status = client
        .ok("composio.set_triggers", json!({"on": false}))
        .await;
    assert_eq!(status["triggers"]["on"], false);
    assert!(standin.subscription().is_none());
    tokio::time::timeout(PATIENCE, server.shutdown())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_computer_not_linked_to_connect_says_it_cannot_use_triggers() {
    let api_key = made_up_key();
    let standin = ComposioStandin::start(&api_key).await;
    let dir = tempfile::tempdir().unwrap();
    let (server, mut client, _specs) = start(dir.path(), &standin).await;
    client
        .ok("composio.set_key", json!({"api_key": api_key}))
        .await;
    let status = client.ok("composio.status", json!({})).await;
    assert_eq!(status["triggers"]["linked"], false);
    let refused = client
        .call("composio.set_triggers", json!({"on": true}))
        .await
        .unwrap_err()
        .message;
    assert!(refused.contains("zerohead Connect"), "{refused}");
    assert!(standin.subscription().is_none());

    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let connected = client
        .ok(
            "composio.connect",
            json!({"company_id": company, "toolkit": "gmail"}),
        )
        .await;
    let refused = client
        .call(
            "triggers.create",
            json!({"company_id": company, "connector_id": connected["connector"]["id"],
                   "slug": "GMAIL_NEW_GMAIL_MESSAGE"}),
        )
        .await
        .unwrap_err()
        .message;
    assert!(refused.contains("Turn on triggers"), "{refused}");
    tokio::time::timeout(PATIENCE, server.shutdown())
        .await
        .unwrap();
}

#[tokio::test]
async fn imported_account_events_and_expiry_route_without_zh_user_id() {
    let api_key = made_up_key();
    let standin = ComposioStandin::start(&api_key).await;
    standin.add_account(FakeAccount {
        id: "ca_imported_1".into(),
        user_id: "pg-test-external-user".into(),
        toolkit_slug: "gmail".into(),
        auth_config_id: "ac_gmail_1".into(),
        auth_scheme: "OAUTH2".into(),
        status: "ACTIVE".into(),
        api_key: None,
        label: Some("imported@example.com".into()),
    });

    let service = FakeService::start().await;
    let stored = link_at(&service).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    connect_link::save(&dir.path().join("data"), &stored).unwrap();

    let (server, mut client, mut specs) = start(dir.path(), &standin).await;
    until_online(&mut client).await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("composio.set_key", json!({"api_key": api_key}))
        .await;
    client
        .ok("composio.set_triggers", json!({"on": true}))
        .await;

    // Import the external account into two companies (external user_id is NOT `zh-<company_id>`).
    let company_b = client.ok("companies.create", json!({"name": "Beta"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let imported = client
        .ok("composio.import", json!({"company_id": company}))
        .await;
    assert_eq!(imported["imported"].as_array().unwrap().len(), 1);
    let imported_b = client
        .ok("composio.import", json!({"company_id": company_b}))
        .await;
    assert_eq!(imported_b["imported"].as_array().unwrap().len(), 1);
    let connectors = client
        .ok("connectors.list", json!({"company_id": company}))
        .await["connectors"]
        .as_array()
        .unwrap()
        .clone();
    let connector = connectors[0]["id"].as_str().unwrap().to_owned();
    let agent = client
        .ok(
            "agents.create",
            json!({"company_id": company, "name": "Sol", "title": "Inbox",
                   "adapter": "claude_code", "instructions": "Read mail."}),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Validation errors from Composio surface their redacted reason instead of "could not be reached".
    standin.refuse_next_trigger_create("labelIds is invalid");
    let refused = client
        .call(
            "triggers.create",
            json!({"company_id": company, "connector_id": connector,
                   "slug": "GMAIL_NEW_GMAIL_MESSAGE", "config": {},
                   "rule": "create_task", "agent_id": agent}),
        )
        .await
        .unwrap_err()
        .message;
    assert!(
        refused.contains("labelIds is invalid"),
        "expected Composio validation detail, got: {refused}"
    );

    // Creating the trigger passes the imported account's external user_id.
    client
        .ok(
            "triggers.create",
            json!({"company_id": company, "connector_id": connector,
                   "slug": "GMAIL_NEW_GMAIL_MESSAGE", "config": {"labelIds": "INBOX"},
                   "rule": "create_task", "agent_id": agent,
                   "template": "Imported mail: {subject}"}),
        )
        .await;
    let instance = standin.trigger_instances()[0].clone();
    assert_eq!(
        instance.user_id.as_deref(),
        Some("pg-test-external-user"),
        "upsert must send the imported connector's user_id"
    );

    // Event for the imported account (non-`zh-` user_id) routes by trigger_id and creates a task.
    let (headers, body) = standin.signed_trigger_event(
        &instance.id,
        "msg_imported_1",
        now_s(),
        json!({"subject": "Works now"}),
    );
    assert_eq!(standin.deliver(&headers, &body).await, 200);
    let list = until_events(&mut client, &company, 1).await;
    assert_eq!(list[0]["outcome"], "created_task");
    let tasks = client
        .ok("tasks.list", json!({"company_id": company}))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["title"], "Imported mail: Works now");
    let run = next_run(&mut specs).await;
    assert_eq!(run.agent_id.as_str(), agent);
    // Company B shares the imported account but does not own the trigger, so it receives no event.
    assert!(events(&mut client, &company_b).await.is_empty());

    // Expiry event for the imported account routes by connected_account_id to BOTH companies.
    let (headers, body) = standin.signed_expired_event("ca_imported_1", "msg_imp_exp", now_s());
    assert_eq!(standin.deliver(&headers, &body).await, 200);
    tokio::time::timeout(PATIENCE, async {
        loop {
            let list_a = client
                .ok("composio.accounts", json!({"company_id": company}))
                .await;
            let list_b = client
                .ok("composio.accounts", json!({"company_id": company_b}))
                .await;
            if list_a["accounts"][0]["status"] == "expired"
                && list_b["accounts"][0]["status"] == "expired"
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("imported account was never marked expired in both companies");

    tokio::time::timeout(PATIENCE, server.shutdown())
        .await
        .unwrap();
}

async fn mcp_tool(
    server: &Server,
    token: &str,
    name: &str,
    arguments: Value,
) -> Result<String, String> {
    let url = format!("http://{}/mcp", server.address());
    let (status, body) = common::post(
        &url,
        Some(token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }),
    )
    .await;
    assert_eq!(status, 200, "unexpected MCP HTTP status: {body}");
    let result = &body["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_owned();
    if result["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

#[tokio::test]
async fn agent_trigger_tools_enforce_grants_subtree_caps_and_rollback() {
    let api_key = made_up_key();
    let standin = ComposioStandin::start(&api_key).await;
    let service = FakeService::start().await;
    let stored = link_at(&service).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    connect_link::save(&dir.path().join("data"), &stored).unwrap();

    let (server, mut client, mut specs) = start(dir.path(), &standin).await;
    until_online(&mut client).await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("composio.set_key", json!({"api_key": api_key}))
        .await;
    client
        .ok("composio.set_triggers", json!({"on": true}))
        .await;
    let subscription = standin.subscription().unwrap();

    // Connect two Composio accounts: gmail (granted to Boss) and github (NOT granted to Boss).
    let gmail_conn = {
        let connected = client
            .ok(
                "composio.connect",
                json!({"company_id": company, "toolkit": "gmail"}),
            )
            .await;
        let id = connected["connector"]["id"].as_str().unwrap().to_owned();
        let account = connected["connected_account_id"].as_str().unwrap();
        standin.set_account_status(account, "ACTIVE");
        id
    };
    let github_conn = {
        let connected = client
            .ok(
                "composio.connect",
                json!({"company_id": company, "toolkit": "github"}),
            )
            .await;
        let id = connected["connector"]["id"].as_str().unwrap().to_owned();
        let account = connected["connected_account_id"].as_str().unwrap();
        standin.set_account_status(account, "ACTIVE");
        id
    };
    tokio::time::timeout(PATIENCE, async {
        loop {
            let list = client
                .ok(
                    "composio.accounts",
                    json!({"company_id": company, "refresh": true}),
                )
                .await;
            let accounts = list["accounts"].as_array().unwrap();
            if accounts.len() == 2 && accounts.iter().all(|a| a["status"] == "active") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();

    // Also add a CLI Composio connector directly in store to verify it is rejected for triggers.
    let cli_conn = server
        .store()
        .company(&zerohead_core::CompanyId::from(company.as_str()))
        .unwrap()
        .create_composio_connector(zerohead_store::NewComposioConnector {
            id: zerohead_core::ConnectorId::new(),
            slug: "slack_cli".into(),
            name: "Slack (CLI)".into(),
            toolkit: "slack".into(),
            version: "1.0.0".into(),
            account_id: Some("ca_cli_1".into()),
            account_status: zerohead_core::ComposioAccountStatus::Active,
            auth_config_id: None,
            user_id: Some(zerohead_connectors::CLI_USER_ID.into()),
            imported: false,
            approval: zerohead_core::ConnectorApproval::Never,
        })
        .unwrap()
        .id
        .to_string();

    // Build org tree: Boss -> Worker -> Junior, Peer (separate), ArchivedSub (under Boss).
    let create_active = |name: &str, reports_to: Option<&str>| {
        let company = company.clone();
        let name = name.to_owned();
        let reports_to = reports_to.map(str::to_owned);
        json!({
            "company_id": company,
            "name": name,
            "title": "Engineer",
            "adapter": "claude_code",
            "reports_to": reports_to,
        })
    };
    let boss_id = client
        .ok("agents.create", create_active("Boss", None))
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let worker_id = client
        .ok("agents.create", create_active("Worker", Some(&boss_id)))
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let junior_id = client
        .ok("agents.create", create_active("Junior", Some(&worker_id)))
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let peer_id = client
        .ok("agents.create", create_active("Peer", None))
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let archived_id = client
        .ok(
            "agents.create",
            json!({
                "company_id": company,
                "name": "ArchivedSub",
                "title": "Old",
                "adapter": "claude_code",
                "reports_to": boss_id,
                "paused": true,
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok(
            "agents.archive",
            json!({"company_id": company, "agent_id": archived_id}),
        )
        .await;

    // Enable granular connector access: Boss gets gmail + cli_conn (NOT github); Peer gets gmail + github.
    client
        .ok(
            "companies.update_settings",
            json!({
                "company_id": company,
                "granular_connector_access": true,
                "agents_use_all_connectors": false,
            }),
        )
        .await;
    for (agent, conn) in [
        (&boss_id, &gmail_conn),
        (&boss_id, &cli_conn),
        (&worker_id, &gmail_conn),
        (&peer_id, &gmail_conn),
        (&peer_id, &github_conn),
    ] {
        client
            .ok(
                "connectors.grant",
                json!({
                    "company_id": company,
                    "agent_id": agent,
                    "connector_id": conn,
                    "scope": {"type": "connector"},
                }),
            )
            .await;
    }

    // Start held runs for Boss and Worker so we have live MCP tokens.
    let start_run = |agent_id: &str, title: &str| json!({"company_id": company, "title": title, "assignee_agent_id": agent_id});
    client
        .ok("tasks.create", start_run(&boss_id, "Boss run"))
        .await;
    let boss_token = next_run(&mut specs).await.mcp.unwrap().token;
    client
        .ok("tasks.create", start_run(&worker_id, "Worker run"))
        .await;
    let worker_token = next_run(&mut specs).await.mcp.unwrap().token;

    // 1. connector_list: safe metadata, zero secret leakage, CLI connector marked supports_triggers: false.
    let raw_conns = mcp_tool(&server, &boss_token, "connector_list", json!({}))
        .await
        .unwrap();
    assert!(!raw_conns.contains(&api_key), "leaked Composio API key");
    assert!(
        !raw_conns.contains(&subscription.secret),
        "leaked webhook signing secret"
    );
    let parsed_conns: Value = serde_json::from_str(&raw_conns).unwrap();
    assert_eq!(parsed_conns["triggers_enabled"], true);
    assert_eq!(parsed_conns["triggers_linked"], true);
    let conns = parsed_conns["connectors"].as_array().unwrap();
    assert_eq!(conns.len(), 2);
    let gmail_meta = conns.iter().find(|c| c["id"] == gmail_conn).unwrap();
    assert_eq!(gmail_meta["toolkit"], "gmail");
    assert_eq!(gmail_meta["account_status"], "active");
    assert_eq!(gmail_meta["supports_triggers"], true);
    let cli_meta = conns.iter().find(|c| c["id"] == cli_conn).unwrap();
    assert_eq!(cli_meta["supports_triggers"], false);

    // 2. trigger_types: works on accessible active Composio connector; rejected on inaccessible or CLI.
    let types: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_types",
            json!({"connector_id": gmail_conn}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(types["types"][0]["slug"], "GMAIL_NEW_GMAIL_MESSAGE");
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_types",
            json!({"connector_id": github_conn}),
        )
        .await
        .is_err()
    );
    let cli_err = mcp_tool(
        &server,
        &boss_token,
        "trigger_types",
        json!({"connector_id": cli_conn}),
    )
    .await
    .unwrap_err();
    assert!(cli_err.contains("CLI"), "{cli_err}");

    // 3. Owner creates two out-of-scope triggers for Boss:
    //    - one on gmail targeting Peer (accessible connector, out-of-subtree agent)
    //    - one on github targeting Boss (inaccessible connector, in-subtree agent)
    let peer_gmail_trigger = client
        .ok(
            "triggers.create",
            json!({
                "company_id": company,
                "connector_id": gmail_conn,
                "slug": "GMAIL_NEW_GMAIL_MESSAGE",
                "config": {"labelIds": "INBOX"},
                "rule": "create_task",
                "agent_id": peer_id,
            }),
        )
        .await["trigger"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let company_id_typed = zerohead_core::CompanyId::from(company.as_str());
    let composio_id_of = |tid: &str| {
        server
            .store()
            .company(&company_id_typed)
            .unwrap()
            .trigger_composio_id(&zerohead_core::TriggerId::from(tid))
            .unwrap()
    };
    let peer_gmail_composio_id = composio_id_of(&peer_gmail_trigger);

    let github_boss_trigger = client
        .ok(
            "triggers.create",
            json!({
                "company_id": company,
                "connector_id": github_conn,
                "slug": "GITHUB_COMMIT_EVENT",
                "config": {"owner": "acme", "repo": "app"},
                "rule": "create_task",
                "agent_id": boss_id,
            }),
        )
        .await["trigger"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let github_composio_id = composio_id_of(&github_boss_trigger);

    // 4. trigger_create as Boss:
    //    - record rule rejects agent_id, succeeds without agent_id
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_create",
            json!({
                "connector_id": gmail_conn,
                "slug": "GMAIL_NEW_GMAIL_MESSAGE",
                "rule": "record",
                "agent_id": boss_id,
            }),
        )
        .await
        .is_err()
    );
    let record_trigger: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_create",
            json!({
                "connector_id": gmail_conn,
                "slug": "GMAIL_NEW_GMAIL_MESSAGE",
                "config": {"labelIds": "STARRED"},
                "rule": "record",
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let record_trigger_id = record_trigger["trigger"]["id"].as_str().unwrap().to_owned();
    assert_eq!(record_trigger["trigger"]["rule"], "record");
    assert!(record_trigger["trigger"]["agent_id"].is_null());

    //    - create_task defaults agent_id to caller (Boss), sets caps
    let self_trigger: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_create",
            json!({
                "connector_id": gmail_conn,
                "slug": "GMAIL_NEW_GMAIL_MESSAGE",
                "config": {"labelIds": "INBOX"},
                "rule": "create_task",
                "per_hour": 1,
                "per_day": 5,
                "resume": "owner",
                "template": "Inbox: {subject}",
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let self_trigger_id = self_trigger["trigger"]["id"].as_str().unwrap().to_owned();
    assert_eq!(self_trigger["trigger"]["agent_id"], boss_id);
    let self_composio_id = composio_id_of(&self_trigger_id);

    //    - create_task for deep subordinate (Junior, 2 levels below Boss) succeeds with defaults
    let junior_trigger: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_create",
            json!({
                "connector_id": gmail_conn,
                "slug": "GMAIL_NEW_GMAIL_MESSAGE",
                "config": {"labelIds": "UPDATES"},
                "rule": "create_task",
                "agent_id": junior_id,
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let junior_trigger_id = junior_trigger["trigger"]["id"].as_str().unwrap().to_owned();
    assert_eq!(junior_trigger["trigger"]["agent_id"], junior_id);
    assert_eq!(junior_trigger["trigger"]["per_hour"], 6);
    assert_eq!(junior_trigger["trigger"]["per_day"], 30);

    //    - Refused targets: peer, manager, archived, inaccessible connector, CLI connector.
    let instances_before = standin.trigger_instances().len();
    for (token, conn, target) in [
        (&boss_token, &gmail_conn, Some(peer_id.as_str())),
        (&boss_token, &gmail_conn, Some(archived_id.as_str())),
        (&worker_token, &gmail_conn, Some(boss_id.as_str())),
        (&boss_token, &github_conn, Some(boss_id.as_str())),
        (&boss_token, &cli_conn, Some(boss_id.as_str())),
    ] {
        assert!(
            mcp_tool(
                &server,
                token,
                "trigger_create",
                json!({
                    "connector_id": conn,
                    "slug": "GMAIL_NEW_GMAIL_MESSAGE",
                    "rule": "create_task",
                    "agent_id": target,
                }),
            )
            .await
            .is_err(),
            "expected refusal for conn={conn} target={target:?}"
        );
    }
    assert_eq!(
        standin.trigger_instances().len(),
        instances_before,
        "auth refusals must not leave trigger instances at Composio"
    );

    //    - Local validation failure (per_day > 60) rolls back at Composio!
    let cap_err = mcp_tool(
        &server,
        &boss_token,
        "trigger_create",
        json!({
            "connector_id": gmail_conn,
            "slug": "GMAIL_NEW_GMAIL_MESSAGE",
            "rule": "create_task",
            "per_day": 61,
        }),
    )
    .await
    .unwrap_err();
    assert!(cap_err.contains("at most 60"), "{cap_err}");
    assert_eq!(
        standin.trigger_instances().len(),
        instances_before,
        "Composio trigger instance must be rolled back when local save fails"
    );

    // 5. trigger_list: dual connector + subtree filtering.
    let boss_triggers: Value = serde_json::from_str(
        &mcp_tool(&server, &boss_token, "trigger_list", json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    let boss_tids: Vec<&str> = boss_triggers["triggers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert!(boss_tids.contains(&record_trigger_id.as_str()));
    assert!(boss_tids.contains(&self_trigger_id.as_str()));
    assert!(boss_tids.contains(&junior_trigger_id.as_str()));
    assert!(!boss_tids.contains(&peer_gmail_trigger.as_str()));
    assert!(!boss_tids.contains(&github_boss_trigger.as_str()));

    // Worker sees record trigger and Junior's trigger, NOT Boss's, Peer's, or github's.
    let worker_triggers: Value = serde_json::from_str(
        &mcp_tool(&server, &worker_token, "trigger_list", json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    let worker_tids: Vec<&str> = worker_triggers["triggers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert!(worker_tids.contains(&record_trigger_id.as_str()));
    assert!(worker_tids.contains(&junior_trigger_id.as_str()));
    assert!(!worker_tids.contains(&self_trigger_id.as_str()));
    assert!(!worker_tids.contains(&peer_gmail_trigger.as_str()));
    assert!(!worker_tids.contains(&github_boss_trigger.as_str()));

    // Inaccessible connector_id filter rejected on trigger_list.
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_list",
            json!({"connector_id": github_conn}),
        )
        .await
        .is_err()
    );

    // 6. trigger_update: pause/resume sync to Composio, rule switch defaults, and scope checks.
    let paused: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_update",
            json!({"trigger_id": self_trigger_id, "paused": true}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(paused["trigger"]["paused"], true);
    assert!(
        !standin
            .trigger_instances()
            .iter()
            .find(|i| i.id == self_composio_id)
            .unwrap()
            .enabled
    );
    let resumed: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_update",
            json!({"trigger_id": self_trigger_id, "paused": false}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(resumed["trigger"]["paused"], false);
    assert!(
        standin
            .trigger_instances()
            .iter()
            .find(|i| i.id == self_composio_id)
            .unwrap()
            .enabled
    );

    // Switching record -> create_task without agent_id defaults to caller; back to record clears it.
    let switched: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_update",
            json!({"trigger_id": record_trigger_id, "rule": "create_task"}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(switched["trigger"]["rule"], "create_task");
    assert_eq!(switched["trigger"]["agent_id"], boss_id);
    let back_to_record: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_update",
            json!({"trigger_id": record_trigger_id, "rule": "record"}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(back_to_record["trigger"]["rule"], "record");
    assert!(back_to_record["trigger"]["agent_id"].is_null());

    // Out-of-scope updates refused (peer's trigger, inaccessible connector's trigger, reassigning to peer/archived/manager).
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_update",
            json!({"trigger_id": peer_gmail_trigger, "paused": true}),
        )
        .await
        .is_err()
    );
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_update",
            json!({"trigger_id": github_boss_trigger, "paused": true}),
        )
        .await
        .is_err()
    );
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_update",
            json!({"trigger_id": self_trigger_id, "agent_id": peer_id}),
        )
        .await
        .is_err()
    );
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_update",
            json!({"trigger_id": self_trigger_id, "agent_id": archived_id}),
        )
        .await
        .is_err()
    );
    assert!(
        mcp_tool(
            &server,
            &worker_token,
            "trigger_update",
            json!({"trigger_id": junior_trigger_id, "agent_id": boss_id}),
        )
        .await
        .is_err()
    );

    // 7. Hold release guardrail & trigger_events scoping:
    //    Deliver event #1 on self_trigger -> creates a task, close that task, deliver event #2 -> hits per_hour=1 cap -> HELD!
    let (h1, b1) = standin.signed_trigger_event(
        &self_composio_id,
        "ev_self_1",
        now_s(),
        json!({"subject": "First"}),
    );
    assert_eq!(standin.deliver(&h1, &b1).await, 200);
    let evs = until_events(&mut client, &company, 1).await;
    let first_task_id = evs[0]["task_id"].as_str().unwrap().to_owned();
    client
        .ok(
            "tasks.update",
            json!({"company_id": company, "task_id": first_task_id, "status": "done"}),
        )
        .await;
    let (h2, b2) = standin.signed_trigger_event(
        &self_composio_id,
        "ev_self_2",
        now_s(),
        json!({"subject": "Second hits cap"}),
    );
    assert_eq!(standin.deliver(&h2, &b2).await, 200);
    // Also deliver one event each for Peer's gmail trigger and Boss's inaccessible github trigger.
    let (h3, b3) = standin.signed_trigger_event(
        &peer_gmail_composio_id,
        "ev_peer_1",
        now_s(),
        json!({"subject": "Peer mail"}),
    );
    assert_eq!(standin.deliver(&h3, &b3).await, 200);
    let (h4, b4) = standin.signed_trigger_event(
        &github_composio_id,
        "ev_gh_1",
        now_s(),
        json!({"subject": "Secret commit"}),
    );
    assert_eq!(standin.deliver(&h4, &b4).await, 200);
    until_events(&mut client, &company, 4).await;

    // Confirm self_trigger is held, and Boss CANNOT release its own hold!
    let boss_list_after: Value = serde_json::from_str(
        &mcp_tool(&server, &boss_token, "trigger_list", json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    let held_trigger = boss_list_after["triggers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == self_trigger_id)
        .unwrap();
    assert!(held_trigger["held"].is_object(), "{held_trigger}");

    let release_err = mcp_tool(
        &server,
        &boss_token,
        "trigger_update",
        json!({"trigger_id": self_trigger_id, "release": true}),
    )
    .await
    .unwrap_err();
    assert!(release_err.contains("release"), "{release_err}");

    // Verify still held after rejected agent release attempt; owner CAN release it.
    let owner_released = client
        .ok(
            "triggers.update",
            json!({"company_id": company, "trigger_id": self_trigger_id, "release": true}),
        )
        .await["trigger"]
        .clone();
    assert!(owner_released["held"].is_null());

    // trigger_events scoping: Boss sees only its own 2 events, never Peer's or github's.
    let all_boss_events: Value = serde_json::from_str(
        &mcp_tool(&server, &boss_token, "trigger_events", json!({"limit": 50}))
            .await
            .unwrap(),
    )
    .unwrap();
    let boss_evs = all_boss_events["events"].as_array().unwrap();
    assert_eq!(boss_evs.len(), 2, "{boss_evs:?}");
    assert!(boss_evs.iter().all(|e| e["trigger_id"] == self_trigger_id));

    // Direct trigger_id query works for in-scope trigger, refused for peer or inaccessible connector.
    let one_evs: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_events",
            json!({"trigger_id": self_trigger_id, "limit": 1}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(one_evs["events"].as_array().unwrap().len(), 1);
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_events",
            json!({"trigger_id": peer_gmail_trigger}),
        )
        .await
        .is_err()
    );
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_events",
            json!({"trigger_id": github_boss_trigger}),
        )
        .await
        .is_err()
    );

    // 8. trigger_delete: out-of-scope refused without touching Composio; in-scope removes both.
    let before_del = standin.trigger_instances().len();
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_delete",
            json!({"trigger_id": peer_gmail_trigger}),
        )
        .await
        .is_err()
    );
    assert!(
        mcp_tool(
            &server,
            &boss_token,
            "trigger_delete",
            json!({"trigger_id": github_boss_trigger}),
        )
        .await
        .is_err()
    );
    assert_eq!(standin.trigger_instances().len(), before_del);

    let deleted: Value = serde_json::from_str(
        &mcp_tool(
            &server,
            &boss_token,
            "trigger_delete",
            json!({"trigger_id": junior_trigger_id}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(deleted["deleted"], true);
    assert_eq!(standin.trigger_instances().len(), before_del - 1);

    // 9. Activity attribution: owner triggers have actor "user"; Boss's mutations have "agent:<boss_id>".
    let activity = client
        .ok(
            "activity.list",
            json!({"company_id": company, "limit": 100}),
        )
        .await["activity"]
        .as_array()
        .unwrap()
        .clone();
    let find_actor = |action: &str, entity_id: &str| -> String {
        activity
            .iter()
            .find(|a| a["action"] == action && a["entity_id"] == entity_id)
            .unwrap_or_else(|| panic!("missing {action} for {entity_id}"))["actor"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let boss_actor = format!("agent:{boss_id}");
    assert_eq!(find_actor("trigger.created", &peer_gmail_trigger), "user");
    assert_eq!(find_actor("trigger.released", &self_trigger_id), "user");
    assert_eq!(find_actor("trigger.created", &self_trigger_id), boss_actor);
    assert_eq!(find_actor("trigger.updated", &self_trigger_id), boss_actor);
    assert_eq!(
        find_actor("trigger.deleted", &junior_trigger_id),
        boss_actor
    );

    tokio::time::timeout(PATIENCE, server.shutdown())
        .await
        .unwrap();
}
