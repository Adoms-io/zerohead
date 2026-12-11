//! The server's side of updating (`plan/10`, milestone 4): the `update.*` methods and event, the
//! daily check, the hold around a download, the trial at start and the request `zerohead update`
//! writes, and, since milestone 5, what the server does after the hold: link the program, start
//! the helper, keep the hold until its process stops, and give up when the helper never does. The
//! service's unit is a [`FakeUnit`] that answers for the manager and records the helper it was
//! asked to start; no test runs `systemctl`, and nothing here swaps a program (the helper does,
//! `crates/cli/src/finish.rs`). Every test makes its own stand-in download server and its own
//! release key; nothing reaches a real address.

#![cfg(target_os = "linux")]

mod common;
#[path = "../../update/tests/common/mod.rs"]
mod update_common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Client, PATIENCE, TestServer, fake_agent};
use serde_json::{Value, json};
use update_common::{Bucket, Release, Server as Bucketd, program_saying};
use zerohead_core::{AdapterKind, ErrorCode, UpdatePhase};
use zerohead_runner::harness::InstallPlan;
use zerohead_server::harness::HarnessOptions;
use zerohead_server::update::{
    Helper, NOT_RUN_BY_SERVICE, SOURCE_BUILD, Unit, UpdateOptions, UpdateTiming,
};
use zerohead_store::Store;

const RUNNING: &str = env!("CARGO_PKG_VERSION");
const NEXT: &str = "9.9.9";

/// The service's unit as the manager says it. By default this process is its main process; a
/// test makes it someone else's, or one the manager cannot be asked about.
struct FakeUnit {
    main_pid: Mutex<Result<u32, String>>,
    helpers: Mutex<Vec<Helper>>,
    cannot_start: AtomicBool,
    /// The file whose presence is looked at each time the helper is stopped: the server deletes
    /// the downloaded program when it gives up, so "still there" means the helper was stopped
    /// first.
    watch: Mutex<Option<PathBuf>>,
    /// For each stop of the helper, whether the watched file was still there.
    helper_stops: Mutex<Vec<bool>>,
    /// The thread each `main_pid` was asked on.
    asked_on: Mutex<Vec<std::thread::ThreadId>>,
}

impl FakeUnit {
    fn ours() -> Arc<FakeUnit> {
        Arc::new(FakeUnit {
            main_pid: Mutex::new(Ok(std::process::id())),
            helpers: Mutex::default(),
            cannot_start: AtomicBool::new(false),
            watch: Mutex::default(),
            helper_stops: Mutex::default(),
            asked_on: Mutex::default(),
        })
    }

    fn started(&self) -> Vec<Helper> {
        self.helpers.lock().unwrap().clone()
    }
}

impl Unit for FakeUnit {
    fn name(&self) -> &str {
        "zerohead-test"
    }

    fn main_pid(&self) -> Result<u32, String> {
        self.asked_on
            .lock()
            .unwrap()
            .push(std::thread::current().id());
        self.main_pid.lock().unwrap().clone()
    }

    fn stop_helper(&self) -> Result<(), String> {
        let there = self
            .watch
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|file| file.exists());
        self.helper_stops.lock().unwrap().push(there);
        Ok(())
    }

    fn start_helper(&self, helper: &Helper) -> Result<(), String> {
        if self.cannot_start.load(Ordering::SeqCst) {
            return Err("systemd-run said no".to_owned());
        }
        self.helpers.lock().unwrap().push(helper.clone());
        Ok(())
    }
}

/// A made-up bucket with one release in it, served on loopback, and a program in a folder of its
/// own that the server believes is its file.
struct Site {
    bucket: Bucket,
    served: Bucketd,
    programs: tempfile::TempDir,
    unit: Arc<FakeUnit>,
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
        let unit = FakeUnit::ours();
        *unit.watch.lock().unwrap() = Some(programs.path().join(".zerohead.new"));
        Site {
            bucket,
            served,
            programs,
            unit,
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
            unit: Some(self.unit.clone()),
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
        // The helper is a fake that stops nothing: a test that wants the hold lifted makes this
        // short.
        helper_wait: Duration::from_secs(3600),
    }
}

/// The timings with a short wait for the helper, so a fake helper that never stops the server is
/// given up on within the test.
fn giving_up_soon() -> UpdateTiming {
    UpdateTiming {
        helper_wait: Duration::from_millis(800),
        ..quick()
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
async fn the_api_level_is_ten_and_a_source_build_says_it_cannot_update() {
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
    assert_eq!(connect["server"]["api_level"], zerohead_core::API_LEVEL);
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
    assert!(checked.get("finished_at").is_none(), "no update has ended");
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
            available_notes: None,
        })
        .unwrap();
    store
        .record_update_check(&zerohead_store::UpdateCheck {
            at: zerohead_core::now_ms(),
            result: "Could not reach 127.0.0.1.".into(),
            error: Some("Could not reach 127.0.0.1.".into()),
            available: None,
            available_notes: None,
        })
        .unwrap();
    let said = status(&mut client).await;
    assert_eq!(said["last_error"], "Could not reach 127.0.0.1.");
    server.stop().await;
}

#[tokio::test]
async fn the_daily_check_runs_by_mode_and_only_automatic_mode_goes_on_to_update() {
    // Off: nothing is asked. The mode is set before the server starts, so the first check cannot
    // come before it.
    let site = Site::good();
    let server = TestServer::start_with(|config| {
        Store::open(&config.home)
            .unwrap()
            .set_update_mode(zerohead_store::UpdateMode::Off)
            .unwrap();
        config.update = site.options(UpdateTiming {
            first_check: Duration::from_millis(50),
            ..quick()
        })
    })
    .await;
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
    // The owner asks: now it downloads, waits for no run, and hands over to the helper.
    client.ok("update.apply", json!({})).await;
    let restarting = until_phase(&mut client, "restarting").await;
    assert_eq!(restarting["phase"]["version"], NEXT);
    assert_eq!(
        restarting["detail"],
        "Restarting to finish the update to 9.9.9."
    );
    assert_eq!(site.archive_requests(), 1);
    assert!(
        site.new_file().exists(),
        "the downloaded program is the helper's now"
    );
    let program = site.programs.path().join("zerohead");
    let previous = site.programs.path().join(".zerohead.previous");
    assert_eq!(
        std::fs::read(&program).unwrap(),
        program_saying(RUNNING),
        "the server never swaps the program itself: the helper does"
    );
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            std::fs::metadata(&previous).unwrap().ino(),
            std::fs::metadata(&program).unwrap().ino(),
            "`.zerohead.previous` is a hard link to the program that runs"
        );
    }
    assert_eq!(
        site.unit.started(),
        [Helper {
            program: previous,
            to: NEXT.to_owned(),
            home: server.server.store().root().to_owned(),
        }]
    );
    server.stop().await;

    // Automatic: the daily check finds the release, downloads it, holds and hands over to the
    // helper, with nothing asked of the owner.
    let site = Site::good();
    let server = TestServer::start_with({
        let timing = UpdateTiming {
            first_check: Duration::from_millis(200),
            ..quick()
        };
        |config| {
            config.update = site.options(timing);
            config.update.auto_applies = true;
        }
    })
    .await;
    let mut client = server.client().await;
    until_phase(&mut client, "restarting").await;
    assert_eq!(site.archive_requests(), 1);
    assert_eq!(site.unit.started().len(), 1);
    server.stop().await;

    // Automatic where the service cannot update this server: the check says so and nothing is
    // downloaded or held, every day, for nothing.
    let site = Site::good();
    *site.unit.main_pid.lock().unwrap() = Ok(std::process::id() + 1);
    let server = TestServer::start_with({
        let timing = UpdateTiming {
            first_check: Duration::from_millis(200),
            ..quick()
        };
        |config| {
            config.update = site.options(timing);
            config.update.auto_applies = true;
        }
    })
    .await;
    let mut client = server.client().await;
    eventually("the daily check found the release", async || {
        status(&mut client).await["available"] == NEXT
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(site.archive_requests(), 0, "nothing downloaded");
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
        config.update = site.options(giving_up_soon());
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

    // The run ends by its own limit and the update hands over to the helper, which (a fake) never
    // stops the server: the hold stays until it is given up on, and then the held wakeup runs
    // once.
    until_phase(&mut client, "restarting").await;
    assert_eq!(
        site.unit.started().len(),
        1,
        "the helper started after the run ended"
    );
    let held = runs(&mut client, &company).await;
    assert_eq!(
        held.len(),
        1,
        "the hold goes on while the helper has it: {held:?}"
    );
    until_phase(&mut client, "idle").await;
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
    // Both end by their own limit, a moment with no run comes, and the update hands over.
    until_phase(&mut client, "restarting").await;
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
    until_phase(&mut client, "restarting").await;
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
async fn a_request_written_in_the_database_is_taken_once_and_handed_to_the_helper() {
    let site = Site::good();
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    server
        .server
        .store()
        .request_update(zerohead_core::now_ms())
        .unwrap();
    until_phase(&mut client, "restarting").await;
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
async fn a_check_during_the_trial_is_refused_and_the_trial_goes_on() {
    let site = Site::good();
    let (server, mut client, company, _ada) = on_trial(&site).await;
    let error = client.call("update.check", json!({})).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(error.message.contains("finishing an update"), "{error:?}");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(status(&mut client).await["phase"]["state"], "trial");
    assert!(runs(&mut client, &company).await.is_empty());
    server.stop().await;
}

#[tokio::test]
async fn an_agent_tool_install_is_refused_while_an_update_holds_runs() {
    let site = Site::good();
    let command = "true".to_owned();
    let options = site.options(giving_up_soon());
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
    // While the helper has the server, still refused; when the update is over (given up on, with a
    // fake helper), the install is allowed again.
    until_phase(&mut client, "restarting").await;
    let error = client
        .call(
            "harness.install",
            json!({"harness": "codex", "confirm": command}),
        )
        .await
        .unwrap_err();
    assert!(error.message.contains("zerohead is updating"), "{error:?}");
    until_phase(&mut client, "idle").await;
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
    until_phase(&mut client, "restarting").await;
    assert!(
        site.new_file().exists(),
        "the download is the helper's by the time `restarting` is said"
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

#[tokio::test]
async fn the_hold_stays_on_while_the_helper_has_the_server_and_through_the_stop() {
    let site = Site::good();
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "text_only").await;
    client.ok("update.apply", json!({})).await;
    until_phase(&mut client, "restarting").await;
    assert_eq!(site.unit.started().len(), 1);

    // Held for as long as the helper has the server: nothing starts, `run_now` makes no wakeup,
    // an agent tool install is refused, and a task's wakeup waits.
    task_for(&mut client, &company, &ada, "Made while the helper works").await;
    let error = client
        .call(
            "agents.run_now",
            json!({"company_id": company, "agent_id": ada["id"]}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(error.message.contains("zerohead is updating"), "{error:?}");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(runs(&mut client, &company).await.is_empty());
    assert_eq!(status(&mut client).await["phase"]["state"], "restarting");

    // The helper stops the server: the hold is not lifted on the way down, and the downloaded
    // program is left for the helper to put in place.
    let store = server.server.store().clone();
    server.stop().await;
    assert!(
        site.new_file().exists(),
        "the helper renames it; the server must not delete it"
    );
    assert!(site.programs.path().join(".zerohead.previous").exists());
    let after = store.update_state().unwrap();
    assert_eq!(
        after.phase,
        UpdatePhase::Restarting {
            version: NEXT.into()
        },
        "the phase stays: the helper writes the next one"
    );
    assert_eq!(after.skip, None, "nothing was given up");
}

#[tokio::test]
async fn a_helper_that_never_stops_the_server_is_given_up_on_and_the_hold_is_lifted() {
    let site = Site::good();
    let server =
        TestServer::start_with(|config| config.update = site.options(giving_up_soon())).await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "text_only").await;
    client.ok("update.apply", json!({})).await;
    until_phase(&mut client, "restarting").await;
    task_for(&mut client, &company, &ada, "Waits for the hold").await;

    let said = until_phase(&mut client, "idle").await;
    assert_eq!(said["result"], "The update to 9.9.9 did not finish.");
    // The end of the update says when it was.
    let ended = said["finished_at"].as_i64().expect("the end has a time");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert!((now - 60_000..=now).contains(&ended), "{ended} vs {now}");
    assert!(
        !site.new_file().exists(),
        "the downloaded program is deleted when the update is given up"
    );
    assert_eq!(
        said["available"], NEXT,
        "the owner may press Update again (`plan/10` §5 step 4): it is offered, not hidden"
    );
    assert_eq!(
        server
            .server
            .store()
            .update_state()
            .unwrap()
            .skip
            .as_deref(),
        Some("9.9.9+unfinished"),
        "not tried again by itself"
    );
    // A later check keeps offering it, and downloads nothing.
    let checked = client.ok("update.check", json!({})).await;
    assert_eq!(checked["available"], NEXT, "{checked}");
    assert!(
        checked.get("finished_at").is_none(),
        "a check is not about that update: {checked}"
    );
    assert_eq!(site.archive_requests(), 1, "a check downloads nothing");
    assert_eq!(
        *site.unit.helper_stops.lock().unwrap(),
        [true],
        "the helper's unit is stopped once, before the program is deleted and the hold lifted"
    );
    // The hold is lifted: the wakeup made during it runs, once, and `run_now` works again.
    eventually("the held wakeup ran", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs(&mut client, &company).await.len(), 1);
    // The program file never changed.
    assert_eq!(
        std::fs::read(site.programs.path().join("zerohead")).unwrap(),
        program_saying(RUNNING)
    );
    // The owner may press Update again (`plan/10` §5 step 4): this version is tried again.
    client.ok("update.apply", json!({})).await;
    eventually("a second helper was started", async || {
        site.unit.started().len() == 2
    })
    .await;
    assert_eq!(site.archive_requests(), 2, "downloaded again");
    assert_eq!(
        server.server.store().update_state().unwrap().skip,
        None,
        "pressing Update forgot the unfinished mark"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_helper_that_cannot_be_started_stops_the_update_at_once_and_holds_nothing() {
    let site = Site::good();
    site.unit.cannot_start.store(true, Ordering::SeqCst);
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    let (company, ada) = company_with_agent(&mut client, "text_only").await;
    client.ok("update.apply", json!({})).await;
    eventually("the update ended", async || {
        let said = status(&mut client).await;
        said["phase"]["state"] == "idle"
            && said["result"]
                .as_str()
                .is_some_and(|r| r.contains("Could not start the update"))
    })
    .await;
    assert!(!site.new_file().exists());
    assert_eq!(
        server
            .server
            .store()
            .update_state()
            .unwrap()
            .skip
            .as_deref(),
        Some("9.9.9+unfinished")
    );
    assert!(
        site.unit.helper_stops.lock().unwrap().is_empty(),
        "no helper was started, so none is stopped"
    );
    // Not held.
    task_for(&mut client, &company, &ada, "Not held").await;
    eventually("a run started", async || {
        !runs(&mut client, &company).await.is_empty()
    })
    .await;
    server.stop().await;
}

#[tokio::test]
async fn a_version_that_was_rolled_back_stays_skipped_even_when_the_owner_presses_update() {
    // The helper's rollback writes the plain version as the skip; only "did not finish" is
    // something the owner may try again.
    let site = Site::good();
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    server.server.store().set_update_skip(Some(NEXT)).unwrap();
    client.ok("update.apply", json!({})).await;
    eventually("the update ended", async || {
        let said = status(&mut client).await;
        said["phase"]["state"] == "idle"
            && said["result"]
                .as_str()
                .is_some_and(|r| r.contains("was skipped"))
    })
    .await;
    assert_eq!(site.archive_requests(), 0, "not downloaded");
    assert!(site.unit.started().is_empty());
    let checked = client.ok("update.check", json!({})).await;
    assert!(
        checked.get("available").is_none(),
        "a rolled-back version is never offered: {checked}"
    );
    server.stop().await;
}

#[tokio::test]
async fn automatic_mode_does_not_try_an_unfinished_version_again_by_itself() {
    let site = Site::good();
    let server = TestServer::start_with({
        let timing = UpdateTiming {
            first_check: Duration::from_millis(200),
            ..quick()
        };
        |config| {
            // Set before the server starts, so the first check cannot come before it.
            let store = Store::open(&config.home).unwrap();
            store
                .set_update_mode(zerohead_store::UpdateMode::Auto)
                .unwrap();
            store
                .set_update_skip(Some(&zerohead_server::update::unfinished_skip(NEXT)))
                .unwrap();
            config.update = site.options(timing);
            config.update.auto_applies = true;
        }
    })
    .await;
    let mut client = server.client().await;
    eventually("the daily check found the release", async || {
        status(&mut client).await["available"] == NEXT
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(site.archive_requests(), 0, "automatic mode left it alone");
    assert!(site.unit.started().is_empty());
    assert_eq!(status(&mut client).await["phase"], json!({"state": "idle"}));
    server.stop().await;
}

#[tokio::test]
async fn the_service_manager_is_asked_off_the_async_threads() {
    // `unit_why_not` asks the manager once at start. This test runs on one thread (the default of
    // `#[tokio::test]`), and every async task of the server runs on it, so a blocking ask made
    // inline would be made on this thread and freeze the server for as long as the manager takes.
    // No clock: where the ask ran is what is checked, which load cannot change.
    let site = Site::good();
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let asked = site.unit.asked_on.lock().unwrap().clone();
    assert!(!asked.is_empty(), "the manager was never asked");
    let here = std::thread::current().id();
    assert!(
        asked.iter().all(|thread| *thread != here),
        "the manager was asked on the async thread"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_server_the_service_does_not_run_never_swaps_itself() {
    // Another process is the unit's main one (a `zerohead serve` in a terminal with the unit's
    // name in its environment), the unit cannot be asked, or there is no unit at all.
    type Case = (&'static str, Box<dyn Fn(&Site)>, bool);
    let cases: [Case; 3] = [
        (
            "someone else's process",
            Box::new(|site| *site.unit.main_pid.lock().unwrap() = Ok(std::process::id() + 1)),
            true,
        ),
        (
            "no process at all",
            Box::new(|site| *site.unit.main_pid.lock().unwrap() = Ok(0)),
            true,
        ),
        (
            "the manager cannot be asked",
            Box::new(|site| *site.unit.main_pid.lock().unwrap() = Err("no bus".into())),
            false,
        ),
    ];
    for (what, arrange, says_not_run) in cases {
        let site = Site::good();
        arrange(&site);
        let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
        let mut client = server.client().await;
        let said = status(&mut client).await;
        assert_eq!(said["can_update"], false, "{what}");
        let why = said["why_not"].as_str().unwrap();
        if says_not_run {
            assert_eq!(why, NOT_RUN_BY_SERVICE, "{what}");
        } else {
            assert!(
                why.contains("could not ask its service manager"),
                "{what}: {why}"
            );
        }
        let error = client.call("update.apply", json!({})).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::Conflict, "{what}");
        assert_eq!(error.message, why, "{what}");
        // A request from `zerohead update` is taken and answered in the same words.
        server
            .server
            .store()
            .request_update(zerohead_core::now_ms())
            .unwrap();
        eventually("the request was answered", async || {
            let state = server.server.store().update_state().unwrap();
            state.requested_at.is_none() && state.result.as_deref() == Some(why)
        })
        .await;
        assert_eq!(site.archive_requests(), 0, "{what}: nothing downloaded");
        assert!(site.unit.started().is_empty(), "{what}: no helper");
        assert_eq!(status(&mut client).await["phase"]["state"], "idle");
        // Checking is still allowed.
        assert_eq!(
            client.ok("update.check", json!({})).await["available"],
            NEXT
        );
        server.stop().await;
    }

    // No unit in the options at all (a terminal's `zerohead serve`).
    let site = Site::good();
    let server = TestServer::start_with(|config| {
        config.update = site.options(quick());
        config.update.unit = None;
    })
    .await;
    let mut client = server.client().await;
    let said = status(&mut client).await;
    assert_eq!(said["can_update"], false);
    assert_eq!(said["why_not"], NOT_RUN_BY_SERVICE);
    // A unit written before the service named itself (every 0.1.x install) is told how to fix it.
    assert!(
        NOT_RUN_BY_SERVICE.contains("`zerohead service install`"),
        "{NOT_RUN_BY_SERVICE}"
    );
    server.stop().await;
}

/// Presses Update and waits until the server has gone back to `idle` with words.
async fn apply_until_idle(client: &mut Client) -> Value {
    client.ok("update.apply", json!({})).await;
    eventually("the update ended", async || {
        let said = status(client).await;
        said["phase"]["state"] == "idle" && said["result"].is_string()
    })
    .await;
    status(client).await
}

#[tokio::test]
async fn an_update_that_never_began_says_no_date() {
    // The site cannot be reached.
    let site = Site::good();
    site.served
        .behave("latest/linux-x86_64", update_common::Behaviour::Status(500));
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    let said = apply_until_idle(&mut client).await;
    assert!(
        said["result"]
            .as_str()
            .unwrap()
            .starts_with("Could not reach"),
        "{said}"
    );
    assert!(
        said.get("finished_at").is_none(),
        "a check is not an update: {said}"
    );
    server.stop().await;

    // The release is signed by a key the program does not trust.
    let unsigned = Site::new(Some(Release {
        signer: Some(update_common::Key::new()),
        ..Release::good(NEXT)
    }));
    let server = TestServer::start_with(|config| config.update = unsigned.options(quick())).await;
    let mut client = server.client().await;
    let said = apply_until_idle(&mut client).await;
    assert!(
        said["result"]
            .as_str()
            .unwrap()
            .contains("not signed by zerohead"),
        "{said}"
    );
    assert!(said.get("finished_at").is_none(), "{said}");
    assert_eq!(unsigned.archive_requests(), 0);
    server.stop().await;

    // A version that was rolled back is refused.
    let site = Site::good();
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    server.server.store().set_update_skip(Some(NEXT)).unwrap();
    let said = apply_until_idle(&mut client).await;
    assert!(
        said["result"].as_str().unwrap().contains("was skipped"),
        "{said}"
    );
    assert!(said.get("finished_at").is_none(), "{said}");
    server.stop().await;
}

#[tokio::test]
async fn a_download_that_fails_ends_the_update_with_a_date() {
    let site = Site::new(Some(Release {
        swap_archive_after_signing: Some(update_common::archive(NEXT, b"not the signed program")),
        ..Release::good(NEXT)
    }));
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;
    let said = apply_until_idle(&mut client).await;
    assert!(
        said["result"]
            .as_str()
            .unwrap()
            .contains("not signed by zerohead"),
        "{said}"
    );
    assert!(
        said["finished_at"].as_i64().is_some(),
        "the download began: {said}"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_trial_ended_by_the_cap_says_the_update_finished() {
    let server = TestServer::start_with(|config| {
        let store = Store::open(&config.home).unwrap();
        store
            .set_update_phase(&UpdatePhase::Trial {
                version: NEXT.into(),
            })
            .unwrap();
        config.update.timing = UpdateTiming {
            trial_cap: Duration::from_millis(300),
            ..quick()
        };
    })
    .await;
    let mut client = server.client().await;
    // The words come with the phase, in one step.
    let said = until_phase(&mut client, "done").await;
    assert!(said["finished_at"].as_i64().is_some(), "{said}");
    server.stop().await;
}

#[tokio::test]
async fn update_check_surfaces_signed_notes_and_dismiss_notes_clears_whats_new_unseen() {
    let mut release = Release::good(NEXT);
    release.notes = Some(vec![zerohead_update::ReleaseNoteEntry {
        version: NEXT.into(),
        date: Some("2026-12-11".into()),
        notes: "### Added\n- Signed changelog.".into(),
    }]);
    let site = Site::new(Some(release));
    let server = TestServer::start_with(|config| config.update = site.options(quick())).await;
    let mut client = server.client().await;

    let checked = client.ok("update.check", json!({})).await;
    assert_eq!(checked["available"], NEXT);
    assert_eq!(checked["available_notes"][0]["version"], NEXT);
    assert_eq!(
        checked["available_notes"][0]["notes"],
        "### Added\n- Signed changelog."
    );
    assert!(checked.get("installed_notes").is_none());
    assert!(checked.get("whats_new_unseen").is_none());

    // Simulate the running version having installed notes for RUNNING.
    let store = server.server.store();
    store
        .set_installed_update_notes(&[zerohead_core::ReleaseNoteEntry {
            version: RUNNING.into(),
            date: Some("2026-12-11".into()),
            notes: "### Added\n- Installed version notes.".into(),
        }])
        .unwrap();
    let st = status(&mut client).await;
    assert_eq!(st["installed_notes"][0]["version"], RUNNING);
    assert_eq!(st["whats_new_unseen"], true);

    let mut watcher = server.client().await;
    let dismissed = client
        .ok("update.dismiss_notes", json!({"version": RUNNING}))
        .await;
    assert_eq!(dismissed["whats_new_unseen"], false);
    assert_eq!(dismissed["installed_notes"][0]["version"], RUNNING);
    let event = watcher.event_named("update.changed").await;
    assert_eq!(event["data"]["status"]["whats_new_unseen"], false);

    // Empty version is refused with invalid.
    let err = client
        .call("update.dismiss_notes", json!({"version": "   "}))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    server.stop().await;
}
