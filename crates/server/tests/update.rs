//! The server's side of updating (`plan/10`, milestone 4): the `update.*` methods and event, the
//! daily check, the hold around a download, the trial at start and the request `zerohead update`
//! writes. Every test makes its own stand-in download server and its own release key; nothing
//! reaches a real address, and nothing here swaps a program (that is milestone 5).

#![cfg(target_os = "linux")]

mod common;
#[path = "../../update/tests/common/mod.rs"]
mod update_common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::{Client, PATIENCE, TestServer, fake_agent};
use serde_json::{Value, json};
use update_common::{Bucket, Release, Server as Bucketd, program_saying};
use zerohead_core::{AdapterKind, ErrorCode, UpdatePhase};
use zerohead_runner::harness::InstallPlan;
use zerohead_server::harness::HarnessOptions;
use zerohead_server::update::{SOURCE_BUILD, UpdateOptions, UpdateTiming};
use zerohead_store::Store;

const RUNNING: &str = env!("CARGO_PKG_VERSION");
const NEXT: &str = "9.9.9";

/// A made-up bucket with one release in it, served on loopback, and a program in a folder of its
/// own that the server believes is its file.
struct Site {
    bucket: Bucket,
    served: Bucketd,
    programs: tempfile::TempDir,
}

impl Site {
    fn new(release: Option<Release>) -> Site {
        let bucket = Bucket::new();
        if let Some(release) = release {
            bucket.publish(release);
        }
        let served = Bucketd::start(bucket.dir.path());
        let programs = tempfile::tempdir().unwrap();
        std::fs::write(programs.path().join("zerohead"), program_saying(RUNNING)).unwrap();
        Site {
            bucket,
            served,
            programs,
        }
    }

    fn good() -> Site {
        Site::new(Some(Release::good(NEXT)))
    }

    fn archive_requests(&self) -> usize {
        self.served
            .requests()
            .iter()
            .filter(|path| path.ends_with(".tar.gz"))
            .count()
    }

    fn requests(&self) -> usize {
        self.served.requests().len()
    }

    fn new_file(&self) -> PathBuf {
        self.programs.path().join(".zerohead.new")
    }

    /// Updating as a release program does it, with this site's address and key and short waits.
    fn options(&self, timing: UpdateTiming) -> UpdateOptions {
        UpdateOptions {
            updater: Some(Arc::new(
                self.served
                    .updater(RUNNING, &[self.bucket.key.public])
                    .with_tuning(self.served.quick()),
            )),
            program: Some(self.programs.path().join("zerohead")),
            why_not: None,
            auto_applies: false,
            timing,
        }
    }
}

/// Timings in milliseconds, with no daily check unless a test wants one.
fn quick() -> UpdateTiming {
    UpdateTiming {
        first_check: Duration::from_secs(3600),
        interval: Duration::from_secs(3600),
        jitter: Duration::ZERO,
        auto_wait: Duration::from_secs(20),
        poll: Duration::from_millis(40),
        trial_cap: Duration::from_secs(3600),
    }
}

async fn eventually(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !check().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "never happened: {what}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn status(client: &mut Client) -> Value {
    client.ok("update.status", json!({})).await
}

async fn until_phase(client: &mut Client, state: &str) -> Value {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let last = status(client).await;
        if last["phase"]["state"] == state {
            return last;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the phase never became {state}: {last}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A company with one agent run by the fake agent in `scenario`, and a task for it.
async fn company_with_agent(client: &mut Client, scenario: &str) -> (String, Value) {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let agent = agent(client, &company, "Ada", scenario).await;
    (company, agent)
}

async fn agent(client: &mut Client, company: &str, name: &str, scenario: &str) -> Value {
    client
        .ok(
            "agents.create",
            json!({
                "company_id": company,
                "name": name,
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": fake_agent(scenario),
            }),
        )
        .await["agent"]
        .clone()
}

async fn task_for(client: &mut Client, company: &str, agent: &Value, title: &str) {
    client
        .ok(
            "tasks.create",
            json!({"company_id": company, "title": title, "assignee_agent_id": agent["id"]}),
        )
        .await;
}

async fn runs(client: &mut Client, company: &str) -> Vec<Value> {
    client.ok("runs.list", json!({"company_id": company})).await["runs"]
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn the_api_level_is_eight_and_a_source_build_says_it_cannot_update() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let status = status(&mut client).await;
    assert_eq!(status["running"], RUNNING);
    assert_eq!(status["mode"], "auto", "an unset mode reads as automatic");
    assert_eq!(status["phase"], json!({"state": "idle"}));
    assert_eq!(status["can_update"], false);
    assert_eq!(status["why_not"], SOURCE_BUILD);
    assert_eq!(status["runs_going"], 0);
    assert!(status.get("available").is_none());
    for method in ["update.check", "update.apply"] {
        let error = client.call(method, json!({})).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Conflict, "{method}");
        assert_eq!(error.message, SOURCE_BUILD, "{method}");
    }
    let connect = client.ok("connect.status", json!({})).await;
    assert_eq!(connect["server"]["api_level"], 8);
    server.stop().await;
}

#[tokio::test]
async fn the_mode_is_set_kept_and_announced_and_wakes_no_agent() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let (company, _agent) = company_with_agent(&mut client, "text_only").await;
    // Nothing is pending and nothing runs: the agent has no task.
    let mut watcher = server.client().await;
    let set = client
        .ok("update.set_mode", json!({"mode": "notify"}))
        .await;
    assert_eq!(set["mode"], "notify");
    let event = watcher.event_named("update.changed").await;
    assert!(
        event.get("company_id").is_none(),
        "an install event: {event}"
    );
    assert_eq!(event["data"]["status"]["mode"], "notify");
    assert!(event["seq"].as_u64().is_some());
    assert_eq!(status(&mut watcher).await["mode"], "notify");
    // It is kept in the install's database.
    assert_eq!(
        server.server.store().update_state().unwrap().mode,
        Some(zerohead_core::UpdateMode::Notify)
    );
    assert_eq!(
        client
            .fails("update.set_mode", json!({"mode": "sometimes"}))
            .await,
        "invalid"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        runs(&mut client, &company).await.is_empty(),
        "no agent was woken"
    );
    let db = server
        .server
        .store()
        .company(&company.as_str().into())
        .unwrap();
    assert!(
        db.pending_wakeups().unwrap().is_empty(),
        "no wakeup was made"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_check_finds_a_signed_release_and_says_so_and_a_bad_one_is_not_shown() {
    let site = Site::good();
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    let mut watcher = server.client().await;
    let checked = client.ok("update.check", json!({})).await;
    assert_eq!(checked["available"], NEXT);
    assert_eq!(checked["can_update"], true);
    assert!(checked["checked_at"].as_i64().is_some());
    assert_eq!(checked["result"], format!("{NEXT} is available."));
    let event = watcher.event_named("update.changed").await;
    assert_eq!(event["data"]["status"]["available"], NEXT);
    assert_eq!(site.archive_requests(), 0, "a check downloads no archive");
    assert!(!site.new_file().exists());
    server.stop().await;

    // The same release, signed by a key the program does not trust.
    let unsigned = Site::new(Some(Release {
        signer: Some(update_common::Key::new()),
        ..Release::good(NEXT)
    }));
    let server = TestServer::start_with(|config| config.update = unsigned.options(quick())).await;
    let mut client = server.client().await;
    let checked = client.ok("update.check", json!({})).await;
    assert!(checked.get("available").is_none(), "{checked}");
    assert_eq!(
        checked["result"],
        format!("The download of {NEXT} is not signed by zerohead, so nothing was changed.")
    );
    server.stop().await;
}

#[tokio::test]
async fn failed_checks_are_quiet_until_a_week_without_a_good_answer() {
    let site = Site::good();
    site.served
        .behave("latest/linux-x86_64", update_common::Behaviour::Status(500));
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    let checked = client.ok("update.check", json!({})).await;
    assert!(
        checked["result"]
            .as_str()
            .unwrap()
            .starts_with("Could not reach")
    );
    assert!(
        checked.get("last_error").is_none(),
        "quiet at first: {checked}"
    );
    // A good answer a week and a day ago is the last one.
    let store = server.server.store();
    let a_week_ago = zerohead_core::now_ms() - 8 * 24 * 3600 * 1000;
    store
        .record_update_check(&zerohead_store::UpdateCheck {
            at: a_week_ago,
            result: "Up to date.".into(),
            error: None,
            available: None,
        })
        .unwrap();
    store
        .record_update_check(&zerohead_store::UpdateCheck {
            at: zerohead_core::now_ms(),
            result: "Could not reach 127.0.0.1.".into(),
            error: Some("Could not reach 127.0.0.1.".into()),
            available: None,
        })
        .unwrap();
    let said = status(&mut client).await;
    assert_eq!(said["last_error"], "Could not reach 127.0.0.1.");
    server.stop().await;
}

#[tokio::test]
async fn the_daily_check_runs_by_mode_and_downloads_nothing_by_itself_until_the_swap_exists() {
    // Off: nothing is asked.
    let site = Site::good();
    let server = TestServer::start_with(|config| {
        config.update = site.options(UpdateTiming {
            first_check: Duration::from_millis(50),
            ..quick()
        })
    })
    .await;
    let mut client = server.client().await;
    client.ok("update.set_mode", json!({"mode": "off"})).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(site.requests(), 0, "mode off asks nothing by itself");
    server.stop().await;

    // Notify: it asks and records, and downloads nothing.
    let site = Site::good();
    let server = TestServer::start_with({
        let timing = UpdateTiming {
            first_check: Duration::from_millis(300),
            ..quick()
        };
        |config| config.update = site.options(timing)
    })
    .await;
    let mut client = server.client().await;
    client
        .ok("update.set_mode", json!({"mode": "notify"}))
        .await;
    eventually("the daily check found the release", async || {
        status(&mut client).await["available"] == NEXT
    })
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        site.archive_requests(),
        0,
        "notify downloads nothing until asked"
    );
    let said = status(&mut client).await;
    assert_eq!(said["phase"], json!({"state": "idle"}));
    // The owner asks: now it downloads, waits for no run, and stops at ready.
    client.ok("update.apply", json!({})).await;
    let ready = until_phase(&mut client, "ready").await;
    assert_eq!(ready["phase"]["version"], NEXT);
    assert!(
        ready["detail"]
            .as_str()
            .unwrap()
            .contains("cannot finish an update yet")
    );
    assert_eq!(site.archive_requests(), 1);
    assert!(
        !site.new_file().exists(),
        "the downloaded program is deleted at ready"
    );
    assert_eq!(
        std::fs::read(site.programs.path().join("zerohead")).unwrap(),
        program_saying(RUNNING),
        "the program itself was never changed"
    );
    server.stop().await;

    // Automatic, until milestone 5 has a swap: the daily check finds the release and says so, and
    // stops there. It downloads nothing and holds nothing, every day, for nothing.
    let site = Site::good();
    let server = TestServer::start_with({
        let timing = UpdateTiming {
            first_check: Duration::from_millis(200),
            ..quick()
        };
        |config| config.update = site.options(timing)
    })
    .await;
    let mut client = server.client().await;
    eventually("the daily check found the release", async || {
        status(&mut client).await["available"] == NEXT
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        site.archive_requests(),
        0,
        "automatic mode downloads nothing yet"
    );
    assert_eq!(status(&mut client).await["phase"], json!({"state": "idle"}));
    // A run still starts: nothing is held.
    let (company, ada) = company_with_agent(&mut client, "text_only").await;
    task_for(&mut client, &company, &ada, "Not held").await;
    eventually("a run started", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    server.stop().await;
}

#[tokio::test]
async fn a_source_build_never_asks_by_itself() {
    let server = TestServer::start_with(|config| {
        config.update.timing = UpdateTiming {
            first_check: Duration::from_millis(50),
            ..quick()
        }
    })
    .await;
    let mut client = server.client().await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(status(&mut client).await.get("checked_at").is_none());
    server.stop().await;
}

#[tokio::test]
async fn an_update_waits_for_a_run_that_is_going_and_never_cancels_it() {
    let site = Site::good();
    let server = TestServer::start_with(|config| {
        config.update = site.options(quick());
        config.engine.run_timeout = Duration::from_secs(3);
    })
    .await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "hang").await;
    task_for(&mut client, &company, &ada, "Never ends").await;
    eventually("the run started", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;

    // Pressing Update holds new runs at once and waits for the one going.
    client.ok("update.apply", json!({})).await;
    let waiting = until_phase(&mut client, "waiting").await;
    assert_eq!(waiting["runs_going"], 1);
    let bo = agent(&mut client, &company, "Bo", "text_only").await;
    task_for(&mut client, &company, &bo, "Made during the hold").await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let during = runs(&mut client, &company).await;
    assert_eq!(during.len(), 1, "nothing new starts while held");
    assert_eq!(
        during[0]["status"], "running",
        "and the run was not cancelled"
    );
    assert_eq!(status(&mut client).await["phase"]["state"], "waiting");

    // The run ends by its own limit; the update reaches ready; the held wakeup runs once.
    until_phase(&mut client, "ready").await;
    eventually("the wakeup made during the hold ran", async || {
        let all = runs(&mut client, &company).await;
        all.len() == 2
            && all
                .iter()
                .all(|run| run["status"] != "running" && run["status"] != "queued")
    })
    .await;
    let all = runs(&mut client, &company).await;
    let statuses: Vec<&str> = all
        .iter()
        .map(|run| run["status"].as_str().unwrap())
        .collect();
    assert!(
        statuses.contains(&"timed_out"),
        "ended by its own limit: {statuses:?}"
    );
    assert!(
        !statuses.contains(&"cancelled"),
        "never cancelled: {statuses:?}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        runs(&mut client, &company).await.len(),
        2,
        "each wakeup ran once"
    );
    server.stop().await;
}

#[tokio::test]
async fn automatic_mode_waits_for_a_moment_with_no_run_before_it_holds() {
    // Milestone 5 turns `auto_applies` on; until then only this test does.
    let site = Site::good();
    let server = TestServer::start_with(|config| {
        config.update = site.options(UpdateTiming {
            first_check: Duration::from_millis(300),
            ..quick()
        });
        config.update.auto_applies = true;
        config.engine.run_timeout = Duration::from_secs(3);
    })
    .await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "hang").await;
    task_for(&mut client, &company, &ada, "Never ends").await;
    eventually("the run started", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    // The daily check finds the release; the update waits for a gap and does not hold: a second
    // agent's run still starts meanwhile.
    let looking = until_phase(&mut client, "downloading").await;
    assert_eq!(looking["phase"]["version"], NEXT);
    let bo = agent(&mut client, &company, "Bo", "hang").await;
    task_for(&mut client, &company, &bo, "Not held yet").await;
    eventually("a second run started: nothing was held", async || {
        runs(&mut client, &company).await.len() == 2
    })
    .await;
    assert_eq!(
        status(&mut client).await["phase"]["state"],
        "downloading",
        "`waiting` means runs are held: it is not said while they are not"
    );
    // Both end by their own limit, a moment with no run comes, and the update reaches ready.
    until_phase(&mut client, "ready").await;
    let all = runs(&mut client, &company).await;
    assert!(
        all.iter().all(|run| run["status"] != "cancelled"),
        "{all:?}"
    );
    server.stop().await;
}

#[tokio::test]
async fn an_agent_tool_install_going_keeps_the_update_waiting() {
    let site = Site::good();
    let marker = tempfile::tempdir().unwrap();
    let release = marker.path().join("finish");
    let command = format!(
        "while [ ! -e '{}' ]; do sleep 0.05; done",
        release.display()
    );
    let options = site.options(quick());
    let server = TestServer::start_unconnected_with({
        let command = command.clone();
        move |config| {
            config.update = options;
            config.harness = HarnessOptions {
                home: config.harness.home.clone(),
                search: Some(Vec::new()),
                installs: vec![(
                    AdapterKind::Codex,
                    InstallPlan {
                        shown: command.clone(),
                        argv: ["sh", "-c", &command].map(str::to_owned).to_vec(),
                        env: Vec::new(),
                    },
                )],
            };
        }
    })
    .await;
    let mut client = server.client().await;
    client
        .ok(
            "harness.install",
            json!({"harness": "codex", "confirm": command}),
        )
        .await;
    client.ok("update.apply", json!({})).await;
    let waiting = until_phase(&mut client, "waiting").await;
    assert_eq!(waiting["runs_going"], 1, "the install counts");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(status(&mut client).await["phase"]["state"], "waiting");
    std::fs::write(&release, "").unwrap();
    until_phase(&mut client, "ready").await;
    server.stop().await;
}

#[tokio::test]
async fn a_download_that_does_not_verify_is_not_kept_and_the_version_is_skipped() {
    let site = Site::new(Some(Release {
        swap_archive_after_signing: Some(update_common::archive(NEXT, b"not the signed program")),
        ..Release::good(NEXT)
    }));
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    client.ok("update.apply", json!({})).await;
    eventually("the update ended", async || {
        status(&mut client).await["phase"]["state"] == "idle"
    })
    .await;
    let said = status(&mut client).await;
    assert!(
        said.get("available").is_none(),
        "a skipped version is not offered: {said}"
    );
    assert!(
        said["result"]
            .as_str()
            .unwrap()
            .contains("not signed by zerohead"),
        "{said}"
    );
    assert!(!site.new_file().exists());
    server.stop().await;
}

#[tokio::test]
async fn a_server_that_starts_on_trial_runs_nothing_until_done_or_three_minutes() {
    // Until the phase becomes done.
    let server = TestServer::start_with(|config| {
        let store = Store::open(&config.home).unwrap();
        store
            .set_update_phase(&UpdatePhase::Trial {
                version: NEXT.into(),
            })
            .unwrap();
        config.update.timing = quick();
    })
    .await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "text_only").await;
    task_for(&mut client, &company, &ada, "Waits for the trial").await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        runs(&mut client, &company).await.is_empty(),
        "no run starts on trial"
    );
    let db = server
        .server
        .store()
        .company(&company.as_str().into())
        .unwrap();
    assert_eq!(db.pending_wakeups().unwrap().len(), 1, "the wakeup waits");
    let error = client
        .call(
            "agents.run_now",
            json!({"company_id": company, "agent_id": ada["id"]}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(
        db.pending_wakeups().unwrap().len(),
        1,
        "run_now made no wakeup"
    );
    assert_eq!(status(&mut client).await["phase"]["state"], "trial");
    // The helper writes done.
    server
        .server
        .store()
        .set_update_phase(&UpdatePhase::Done {
            version: NEXT.into(),
        })
        .unwrap();
    eventually("the wakeup ran", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(&mut client, &company).await.len(), 1, "it ran once");
    server.stop().await;

    // By itself after the cap.
    let server = TestServer::start_with(|config| {
        let store = Store::open(&config.home).unwrap();
        store
            .set_update_phase(&UpdatePhase::Trial {
                version: NEXT.into(),
            })
            .unwrap();
        config.update.timing = UpdateTiming {
            trial_cap: Duration::from_millis(500),
            ..quick()
        };
    })
    .await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "text_only").await;
    task_for(&mut client, &company, &ada, "Waits for the cap").await;
    eventually("the trial ended by itself", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    assert_eq!(status(&mut client).await["phase"]["state"], "done");
    server.stop().await;
}

#[tokio::test]
async fn a_request_written_in_the_database_is_taken_once_and_followed_to_ready() {
    let site = Site::good();
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    server
        .server
        .store()
        .request_update(zerohead_core::now_ms())
        .unwrap();
    until_phase(&mut client, "ready").await;
    let state = server.server.store().update_state().unwrap();
    assert_eq!(state.requested_at, None, "the request was taken");
    assert_eq!(site.archive_requests(), 1);
    server.stop().await;

    // A request this program cannot carry out is taken and answered in words.
    let server = TestServer::start().await;
    let mut client = server.client().await;
    server
        .server
        .store()
        .request_update(zerohead_core::now_ms())
        .unwrap();
    eventually("the request was answered", async || {
        let state = server.server.store().update_state().unwrap();
        state.requested_at.is_none() && state.result.as_deref() == Some(SOURCE_BUILD)
    })
    .await;
    assert_eq!(status(&mut client).await["phase"]["state"], "idle");
    server.stop().await;
}

#[tokio::test]
async fn a_folder_the_user_cannot_change_is_said_in_words() {
    let site = Site::good();
    let server = TestServer::start_with(|config| {
        config.update = site.options(quick());
        config.update.why_not = Some("zerohead is in a folder this user cannot change.".into());
    })
    .await;
    let mut client = server.client().await;
    let said = status(&mut client).await;
    assert_eq!(said["can_update"], false);
    assert_eq!(
        said["why_not"],
        "zerohead is in a folder this user cannot change."
    );
    let error = client.call("update.apply", json!({})).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    // Checking is still allowed.
    let checked = client.ok("update.check", json!({})).await;
    assert_eq!(checked["available"], NEXT);
    server.stop().await;
}

/// A server that starts on trial (`plan/10` §4), with a company, an agent and one pending wakeup.
async fn on_trial(site: &Site) -> (TestServer, Client, String, Value) {
    let server = TestServer::start_with(|config| {
        let store = Store::open(&config.home).unwrap();
        store
            .set_update_phase(&UpdatePhase::Trial {
                version: NEXT.into(),
            })
            .unwrap();
        config.update = site.options(quick());
    })
    .await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "text_only").await;
    task_for(&mut client, &company, &ada, "Waits for the trial").await;
    (server, client, company, ada)
}

#[tokio::test]
async fn an_update_asked_for_during_the_trial_neither_ends_it_nor_starts_a_run() {
    let site = Site::good();
    let (server, mut client, company, _ada) = on_trial(&site).await;
    // The owner presses Update: refused in words, and the trial goes on.
    let error = client.call("update.apply", json!({})).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(error.message.contains("finishing an update"), "{error:?}");
    // `zerohead update` writes a request: it is taken and answered in the same words.
    server
        .server
        .store()
        .request_update(zerohead_core::now_ms())
        .unwrap();
    eventually("the request was taken", async || {
        server
            .server
            .store()
            .update_state()
            .unwrap()
            .requested_at
            .is_none()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        server.server.store().update_state().unwrap().phase,
        UpdatePhase::Trial {
            version: NEXT.into()
        },
        "the trial record is kept"
    );
    assert_eq!(status(&mut client).await["phase"]["state"], "trial");
    assert!(
        runs(&mut client, &company).await.is_empty(),
        "no run starts before done"
    );
    assert_eq!(site.archive_requests(), 0, "nothing was downloaded");
    // The helper writes done: the wakeup runs, once.
    server
        .server
        .store()
        .set_update_phase(&UpdatePhase::Done {
            version: NEXT.into(),
        })
        .unwrap();
    eventually("the wakeup ran", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(&mut client, &company).await.len(), 1);
    server.stop().await;
}

#[tokio::test]
async fn a_check_during_the_trial_is_answered_and_the_trial_goes_on() {
    let site = Site::good();
    let (server, mut client, company, _ada) = on_trial(&site).await;
    client.ok("update.check", json!({})).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(status(&mut client).await["phase"]["state"], "trial");
    assert!(runs(&mut client, &company).await.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn an_agent_tool_install_is_refused_while_an_update_holds_runs() {
    let site = Site::good();
    let command = "true".to_owned();
    let options = site.options(quick());
    let server = TestServer::start_unconnected_with({
        let command = command.clone();
        move |config| {
            config.update = options;
            config.engine.run_timeout = Duration::from_secs(3);
            config.harness = HarnessOptions {
                home: config.harness.home.clone(),
                search: Some(Vec::new()),
                installs: vec![(
                    AdapterKind::Codex,
                    InstallPlan {
                        shown: command.clone(),
                        argv: vec!["true".to_owned()],
                        env: Vec::new(),
                    },
                )],
            };
        }
    })
    .await;
    let mut client = server.client().await;
    // A run going keeps the update waiting, with new work held.
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ada = agent(&mut client, &company, "Ada", "hang").await;
    server
        .server
        .harnesses()
        .connect(
            AdapterKind::ClaudeCode,
            zerohead_fake_agent::binary_path().to_str(),
        )
        .await
        .unwrap();
    task_for(&mut client, &company, &ada, "Never ends").await;
    eventually("the run started", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    client.ok("update.apply", json!({})).await;
    until_phase(&mut client, "waiting").await;
    let error = client
        .call(
            "harness.install",
            json!({"harness": "codex", "confirm": command}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(error.message.contains("zerohead is updating"), "{error:?}");
    // When the update is over, the install is allowed again.
    until_phase(&mut client, "ready").await;
    client
        .ok(
            "harness.install",
            json!({"harness": "codex", "confirm": command}),
        )
        .await;
    server.stop().await;
}

#[tokio::test]
async fn a_request_that_is_old_when_the_server_starts_is_dropped_not_acted_on() {
    let site = Site::good();
    let server = TestServer::start_with(|config| {
        let store = Store::open(&config.home).unwrap();
        store
            .request_update(zerohead_core::now_ms() - 10 * 60 * 1000)
            .unwrap();
        config.update = site.options(quick());
    })
    .await;
    let mut client = server.client().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        server.server.store().update_state().unwrap().requested_at,
        None
    );
    assert_eq!(status(&mut client).await["phase"], json!({"state": "idle"}));
    assert_eq!(site.requests(), 0, "an old request starts nothing");
    server.stop().await;
}

#[tokio::test]
async fn a_request_refused_while_an_update_is_going_leaves_the_running_updates_words() {
    let site = Site::good();
    let server = TestServer::start_with(|config| {
        config.update = site.options(quick());
        config.engine.run_timeout = Duration::from_secs(3);
    })
    .await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "hang").await;
    task_for(&mut client, &company, &ada, "Never ends").await;
    eventually("the run started", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    client.ok("update.apply", json!({})).await;
    until_phase(&mut client, "waiting").await;
    let before = status(&mut client).await;
    server
        .server
        .store()
        .request_update(zerohead_core::now_ms())
        .unwrap();
    eventually("the request was taken", async || {
        server
            .server
            .store()
            .update_state()
            .unwrap()
            .requested_at
            .is_none()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = status(&mut client).await;
    assert_eq!(after["phase"], before["phase"]);
    assert_eq!(after["result"], before["result"], "{after}");
    assert_eq!(
        server.server.store().update_state().unwrap().error,
        None,
        "a refusal is not the running update's error"
    );
    until_phase(&mut client, "ready").await;
    assert!(
        !site.new_file().exists(),
        "the download is gone by the time ready is said"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_program_that_cannot_set_up_checking_says_why_and_not_that_it_is_a_source_build() {
    let server = TestServer::start_with(|config| {
        config.update.why_not = Some("zerohead could not set up checking for updates.".into());
    })
    .await;
    let mut client = server.client().await;
    let said = status(&mut client).await;
    assert_eq!(said["can_update"], false);
    assert_eq!(
        said["why_not"],
        "zerohead could not set up checking for updates."
    );
    server.stop().await;
}
