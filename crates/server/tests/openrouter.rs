//! The OpenRouter key on `/ws` against the loopback stand-in (`plan/15`). Nothing here contacts
//! OpenRouter or any outside service, and no real agent runs.

mod common;
#[path = "../../connectors/tests/openrouter_standin/mod.rs"]
mod openrouter_standin;

use std::time::Duration;

use common::{Client, TestServer};
use openrouter_standin::{Fault, OpenRouterStandin};
use serde_json::{Value, json};

fn made_up_key(tag: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    ["sk", "or", "test", tag, &nanos.to_string()].join("-")
}

struct Rig {
    server: TestServer,
    client: Client,
    standin: OpenRouterStandin,
    key: String,
}

impl Rig {
    async fn new() -> Self {
        let key = made_up_key("good");
        let standin = OpenRouterStandin::start(key.clone()).await;
        let server = TestServer::start().await;
        server.server.point_openrouter_at(&standin.url).unwrap();
        let client = server.client().await;
        Self {
            server,
            client,
            standin,
            key,
        }
    }

    fn database_holds(&self, text: &str) -> bool {
        let bytes = std::fs::read(self.server.dir.path().join("data/instance.sqlite")).unwrap();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    }
}

#[tokio::test]
async fn the_key_is_checked_sealed_never_shown_and_removed() {
    let mut rig = Rig::new().await;
    assert_eq!(
        rig.client.ok("openrouter.status", json!({})).await,
        json!({"key": {"set": false}})
    );

    // A key OpenRouter refuses is not stored, and the refusal never quotes it.
    let wrong = made_up_key("wrong");
    let error = rig
        .client
        .call("openrouter.set_key", json!({"api_key": wrong}))
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "OpenRouter refused that key. Check the key and try again."
    );
    // A malformed key is refused by its shape, and the params are never quoted either.
    let spaced = format!("{} {}", made_up_key("a"), made_up_key("b"));
    let error = rig
        .client
        .call("openrouter.set_key", json!({"api_key": spaced, "extra": 1}))
        .await
        .unwrap_err();
    assert!(!error.message.contains(&spaced));
    let error = rig
        .client
        .call("openrouter.set_key", json!({"api_key": 5}))
        .await
        .unwrap_err();
    assert!(!error.message.contains('5'));
    assert_eq!(
        rig.client.ok("openrouter.status", json!({})).await["key"],
        json!({"set": false})
    );

    // A good key, with spaces around it as a paste may have: checked, sealed, never sent back.
    let set = rig
        .client
        .ok(
            "openrouter.set_key",
            json!({"api_key": format!("  {}\n", rig.key)}),
        )
        .await;
    assert_eq!(set["status"]["key"], json!({"set": true}));
    assert!(set["status"]["verified_at"].is_i64());
    assert!(!set.to_string().contains(&rig.key));
    let event = rig.client.event_named("openrouter.changed").await;
    assert_eq!(event["data"]["status"]["key"], json!({"set": true}));
    assert!(event.get("company_id").is_none());
    assert!(!event.to_string().contains(&rig.key));
    assert!(
        !rig.database_holds(&rig.key),
        "the key is stored in plain text"
    );
    let stored = rig.server.server.store().get_openrouter_config().unwrap();
    assert!(stored.api_key_sealed.is_some());

    // Testing: good, then refused once the key is revoked at OpenRouter; never deleted.
    let tested = rig.client.ok("openrouter.test_key", json!({})).await;
    assert_eq!(tested["ok"], true);
    rig.standin.set_key(made_up_key("rotated"));
    let tested = rig.client.ok("openrouter.test_key", json!({})).await;
    assert_eq!(tested["ok"], false);
    assert_eq!(
        tested["status"]["error"],
        "OpenRouter refused the saved key. Replace it in Settings."
    );
    assert_eq!(tested["status"]["key"], json!({"set": true}));

    // A 429, a 5xx, a timeout or a page that is not OpenRouter's: unreachable, key kept.
    for fault in [Fault::Status(429), Fault::Status(503), Fault::BadJson] {
        rig.standin.set_fault(fault);
        let tested = rig.client.ok("openrouter.test_key", json!({})).await;
        assert_eq!(tested["ok"], false, "{fault:?}");
        assert_eq!(
            tested["status"]["error"],
            "OpenRouter could not be reached. Try again later."
        );
        assert_eq!(tested["status"]["key"], json!({"set": true}));
    }
    rig.standin.set_fault(Fault::None);

    let removed = rig.client.ok("openrouter.remove_key", json!({})).await;
    assert_eq!(removed, json!({"key": {"set": false}}));
    // Every check sent one too; the removal's is the last.
    loop {
        let event = rig.client.event_named("openrouter.changed").await;
        if event["data"]["status"]["key"] == json!({"set": false}) {
            break;
        }
    }
    let tested = rig.client.ok("openrouter.test_key", json!({})).await;
    assert_eq!(tested["ok"], false);

    // Nothing in the activity log of any company names the key.
    let companies = rig.client.ok("companies.list", json!({})).await;
    for company in companies["companies"].as_array().unwrap_or(&Vec::new()) {
        let log = rig
            .client
            .ok("activity.list", json!({"company_id": company["id"]}))
            .await;
        assert!(!log.to_string().contains(&rig.key));
    }
}

#[tokio::test]
async fn an_unreachable_openrouter_saves_nothing() {
    let mut rig = Rig::new().await;
    rig.standin.set_fault(Fault::Status(500));
    let error = rig
        .client
        .call("openrouter.set_key", json!({"api_key": rig.key}))
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "OpenRouter could not be reached. Try again later."
    );
    assert_eq!(
        rig.client.ok("openrouter.status", json!({})).await["key"],
        json!({"set": false})
    );
    assert!(rig.client.no_event_within(Duration::from_millis(200)).await);
}

#[tokio::test]
async fn the_stand_in_must_be_on_loopback() {
    let server = TestServer::start().await;
    assert!(
        server
            .server
            .point_openrouter_at("https://openrouter.ai")
            .is_err()
    );
    assert!(
        server
            .server
            .point_openrouter_at("http://example.test:80")
            .is_err()
    );
}

/// FNV-1a of the key, as the fake agent prints it: proves which key a run got without the key
/// itself in its output.
fn fingerprint(key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

struct Company {
    id: String,
    home: std::path::PathBuf,
}

impl Rig {
    async fn company(&mut self) -> Company {
        let id = self
            .client
            .ok("companies.create", json!({"name": "Acme"}))
            .await["company"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        // The agents' home folder for these runs, never the real one.
        let home = self.server.dir.path().join("agent-home");
        for sub in [".pi", ".config/opencode", ".local/share/opencode"] {
            std::fs::create_dir_all(home.join(sub)).unwrap();
        }
        Company { id, home }
    }

    async fn agent(
        &mut self,
        company: &Company,
        name: &str,
        adapter: &str,
        extra: Value,
    ) -> String {
        let mut config = match adapter {
            "pi" => json!({"provider": "openrouter", "model": "anthropic/claude-sonnet-4-5"}),
            _ => json!({"model": "openrouter/anthropic/claude-sonnet-4-5"}),
        };
        config["env"] = json!({
            "ZEROHEAD_FAKE_SCENARIO": "openrouter_key",
            "HOME": company.home,
        });
        if let Some(env) = extra.as_object() {
            for (name, value) in env {
                config["env"][name] = value.clone();
            }
        }
        self.client
            .ok(
                "agents.create",
                json!({
                    "company_id": company.id,
                    "name": name,
                    "title": "Engineer",
                    "adapter": adapter,
                    "adapter_config": config,
                }),
            )
            .await["agent"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn give_task(&mut self, company: &Company, agent_id: &str) {
        self.client
            .ok(
                "tasks.create",
                json!({"company_id": company.id, "title": "Say hello", "assignee_agent_id": agent_id}),
            )
            .await;
    }

    async fn runs_of(&mut self, company: &Company, agent_id: &str) -> Vec<Value> {
        let runs = self
            .client
            .ok("runs.list", json!({"company_id": company.id}))
            .await["runs"]
            .clone();
        runs.as_array()
            .unwrap()
            .iter()
            .filter(|run| run["agent_id"] == agent_id)
            .cloned()
            .collect()
    }

    /// The finished run's whole log as one text.
    async fn finished_log(&mut self, company: &Company, agent_id: &str) -> String {
        let deadline = std::time::Instant::now() + common::PATIENCE;
        loop {
            let runs = self.runs_of(company, agent_id).await;
            if let Some(run) = runs
                .iter()
                .find(|run| run["status"] == "succeeded" || run["status"] == "failed")
            {
                assert_eq!(run["status"], "succeeded", "{run}");
                let log = self
                    .client
                    .ok(
                        "runs.log",
                        json!({"company_id": company.id, "run_id": run["id"]}),
                    )
                    .await;
                return format!("{log} {run}");
            }
            assert!(std::time::Instant::now() < deadline, "no run finished");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test]
async fn a_run_gets_the_key_only_in_its_environment_and_waits_without_one() {
    let mut rig = Rig::new().await;
    let company = rig.company().await;
    let pi = rig.agent(&company, "Ada", "pi", json!({})).await;
    let opencode = rig.agent(&company, "Cy", "opencode", json!({})).await;

    // No key: "Run now" says why, and work waits with no run made.
    let error = rig
        .client
        .call(
            "agents.run_now",
            json!({"company_id": company.id, "agent_id": pi}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.message,
        "Add your OpenRouter key first. Open Settings, then OpenRouter, and paste your key."
    );
    rig.give_task(&company, &pi).await;
    rig.give_task(&company, &opencode).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(rig.runs_of(&company, &pi).await.is_empty());
    assert!(rig.runs_of(&company, &opencode).await.is_empty());
    let waiting = rig
        .client
        .ok("openrouter.waiting", json!({"company_id": company.id}))
        .await;
    let mut agents = waiting["agents"].as_array().unwrap().clone();
    agents.sort_by_key(|a| a["agent_id"].as_str().unwrap().to_owned());
    let mut want = vec![
        json!({"agent_id": pi, "runs": 1}),
        json!({"agent_id": opencode, "runs": 1}),
    ];
    want.sort_by_key(|a| a["agent_id"].as_str().unwrap().to_owned());
    assert_eq!(agents, want);

    // The key is saved: the waiting work starts on the scheduler's next pass.
    rig.client
        .ok("openrouter.set_key", json!({"api_key": rig.key}))
        .await;
    for agent in [&pi, &opencode] {
        let log = rig.finished_log(&company, agent).await;
        assert!(
            log.contains(&format!(
                "openrouter env=true args=false files=false fingerprint={}",
                fingerprint(&rig.key)
            )),
            "{log}"
        );
        assert!(
            !log.contains(&rig.key),
            "the key reached the run's log: {log}"
        );
        assert!(log.contains("[redacted]"), "{log}");
    }
    assert_eq!(
        rig.client
            .ok("openrouter.waiting", json!({"company_id": company.id}))
            .await["agents"],
        json!([])
    );

    // Removed again: new work waits, and nothing is charged for it.
    rig.client.ok("openrouter.remove_key", json!({})).await;
    rig.give_task(&company, &pi).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.runs_of(&company, &pi).await.len(), 1);
    let waiting = rig
        .client
        .ok("openrouter.waiting", json!({"company_id": company.id}))
        .await;
    assert!(
        waiting["agents"]
            .as_array()
            .unwrap()
            .contains(&json!({"agent_id": pi, "runs": 1}))
    );
}

#[tokio::test]
async fn an_agents_own_key_wins_over_the_install_key() {
    let mut rig = Rig::new().await;
    let company = rig.company().await;
    rig.client
        .ok("openrouter.set_key", json!({"api_key": rig.key}))
        .await;
    let own = made_up_key("own");
    let agent = rig
        .agent(&company, "Ada", "pi", json!({"OPENROUTER_API_KEY": own}))
        .await;
    rig.give_task(&company, &agent).await;
    let log = rig.finished_log(&company, &agent).await;
    assert!(
        log.contains(&format!("fingerprint={}", fingerprint(&own))),
        "{log}"
    );
    assert!(!log.contains(&own) && !log.contains(&rig.key));

    // With its own key it never waits for the install's.
    rig.client.ok("openrouter.remove_key", json!({})).await;
    rig.client
        .ok(
            "agents.run_now",
            json!({"company_id": company.id, "agent_id": agent}),
        )
        .await;
}

#[tokio::test]
async fn saving_the_key_drops_work_older_than_a_week_and_runs_the_rest() {
    let mut rig = Rig::new().await;
    let company = rig.company().await;
    let old = rig.agent(&company, "Ada", "opencode", json!({})).await;
    let fresh = rig.agent(&company, "Bo", "pi", json!({})).await;
    rig.give_task(&company, &old).await;
    rig.give_task(&company, &fresh).await;
    // Ada's work has waited eight days.
    let db = rusqlite::Connection::open(
        rig.server
            .dir
            .path()
            .join("data/companies")
            .join(&company.id)
            .join("company.sqlite"),
    )
    .unwrap();
    let eight_days = 8 * 24 * 60 * 60 * 1000;
    db.execute(
        "UPDATE wakeups SET created_at = created_at - ?1 WHERE agent_id = ?2",
        rusqlite::params![eight_days, old],
    )
    .unwrap();
    drop(db);

    rig.client
        .ok("openrouter.set_key", json!({"api_key": rig.key}))
        .await;
    // Bo's newer work runs; Ada's is dropped, never started, and the activity log says so.
    rig.finished_log(&company, &fresh).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        rig.runs_of(&company, &old).await.is_empty(),
        "a week-old wake-up ran"
    );
    let activity = rig
        .client
        .ok("activity.list", json!({"company_id": company.id}))
        .await;
    assert!(
        activity
            .to_string()
            .contains("It waited more than 7 days for an OpenRouter key.")
    );
    let now = zerohead_core::now_ms();
    assert_eq!(
        rig.server
            .server
            .drop_stale_openrouter_wakeups(now)
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn replacing_a_key_drops_nothing() {
    let mut rig = Rig::new().await;
    rig.client
        .ok("openrouter.set_key", json!({"api_key": rig.key}))
        .await;
    let company = rig.company().await;
    let ada = rig.agent(&company, "Ada", "pi", json!({})).await;
    rig.client
        .ok(
            "agents.update",
            json!({"company_id": company.id, "agent_id": ada, "status": "paused"}),
        )
        .await;
    rig.give_task(&company, &ada).await;
    let db = rusqlite::Connection::open(
        rig.server
            .dir
            .path()
            .join("data/companies")
            .join(&company.id)
            .join("company.sqlite"),
    )
    .unwrap();
    let eight_days: i64 = 8 * 24 * 60 * 60 * 1000;
    db.execute(
        "UPDATE wakeups SET created_at = created_at - ?1 WHERE agent_id = ?2",
        rusqlite::params![eight_days, ada],
    )
    .unwrap();
    let pending = |db: &rusqlite::Connection| -> i64 {
        db.query_row(
            "SELECT COUNT(*) FROM wakeups WHERE agent_id = ?1 AND status = 'pending'",
            [&ada],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(pending(&db), 1, "a paused agent's work waits");

    // Ada waited for being paused, not for a key: replacing the key leaves her work alone.
    rig.client
        .ok("openrouter.set_key", json!({"api_key": rig.key}))
        .await;
    assert_eq!(pending(&db), 1);
    let activity = rig
        .client
        .ok("activity.list", json!({"company_id": company.id}))
        .await;
    assert!(!activity.to_string().contains("OpenRouter key."));
}

#[tokio::test]
async fn a_refused_key_fails_the_run_with_the_key_redacted() {
    let mut rig = Rig::new().await;
    let company = rig.company().await;
    rig.client
        .ok("openrouter.set_key", json!({"api_key": rig.key}))
        .await;
    for adapter in ["pi", "opencode"] {
        let agent = rig
            .agent(
                &company,
                adapter,
                adapter,
                json!({"ZEROHEAD_FAKE_SCENARIO": "openrouter_key_fail"}),
            )
            .await;
        rig.give_task(&company, &agent).await;
        let deadline = std::time::Instant::now() + common::PATIENCE;
        let run = loop {
            let runs = rig.runs_of(&company, &agent).await;
            if let Some(run) = runs.into_iter().find(|run| run["status"] == "failed") {
                break run;
            }
            assert!(std::time::Instant::now() < deadline, "no run failed");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let log = rig
            .client
            .ok(
                "runs.log",
                json!({"company_id": company.id, "run_id": run["id"]}),
            )
            .await;
        let error = run["error"].as_str().unwrap_or_default();
        assert!(error.contains("[redacted]"), "{adapter}: {run}");
        assert!(!run.to_string().contains(&rig.key), "{adapter}: {run}");
        assert!(!log.to_string().contains(&rig.key), "{adapter}: {log}");
        // Only one run: a refused key is not retried.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(rig.runs_of(&company, &agent).await.len(), 1);
    }
}

#[tokio::test]
async fn a_key_that_cannot_be_opened_starts_nothing() {
    let mut rig = Rig::new().await;
    let company = rig.company().await;
    let agent = rig.agent(&company, "Ada", "pi", json!({})).await;
    // A sealed value that does not open under this computer's connector key.
    rig.server
        .server
        .store()
        .set_openrouter_key("v1.not-a-sealed-key", zerohead_core::now_ms())
        .unwrap();
    rig.give_task(&company, &agent).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(rig.runs_of(&company, &agent).await.is_empty());
    assert!(
        rig.client
            .call(
                "agents.run_now",
                json!({"company_id": company.id, "agent_id": agent})
            )
            .await
            .is_err()
    );
}
