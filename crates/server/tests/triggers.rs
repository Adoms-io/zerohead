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
