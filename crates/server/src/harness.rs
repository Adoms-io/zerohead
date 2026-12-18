//! Agent harnesses on this computer: what is installed, what the owner connected, and the vendor's
//! installer (`harness.*`). Both the server's protocol and the `zerohead harness` command use
//! [`Harnesses`], so they say and do the same.
//!
//! Nothing here starts a model run. A check runs `--version` and a sign-in status command; an
//! install runs the vendor's own installer, only when the owner asked for it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::broadcast;
use zerohead_core::harness::ModelSource;
use zerohead_core::rpc::HarnessWaiting;
use zerohead_core::{
    AdapterKind, CompanyId, Event, HarnessCheck, HarnessConnection, HarnessInfo, HarnessInstall,
    HarnessInstallRun, HarnessModels, HarnessModelsParams, HarnessModelsResult, HarnessState,
    InstallState, RpcError, enum_str, now_ms,
};
use zerohead_core::{
    HarnessCommandEntry, HarnessCommandSource, HarnessCommands, HarnessCommandsParams,
    HarnessCommandsResult, InstallEvent,
};
use zerohead_runner::commands::{self, CommandDirs};
use zerohead_runner::harness::{self, InstallPlan};
use zerohead_store::{CachedModelCatalog, Store};

/// What differs between a real install and a test: where "home" is, and what installs.
#[derive(Clone, Default)]
pub struct HarnessOptions {
    /// The home folder to look in and to put settings under. `None`: the user's own.
    pub home: Option<PathBuf>,
    /// Look for programs only in these folders instead of on `PATH`. Tests set it (empty) so
    /// the real programs on the owner's `PATH` are not seen.
    pub search: Option<Vec<PathBuf>>,
    /// Installers that replace the vendors', by harness. Tests use stand-ins; nothing sets this
    /// in a real install.
    pub installs: Vec<(AdapterKind, InstallPlan)>,
}

pub struct Harnesses {
    store: Arc<Store>,
    options: HarnessOptions,
    command_update: Mutex<()>,
    checks: Mutex<HashMap<AdapterKind, HarnessCheck>>,
    installs: Mutex<HashMap<AdapterKind, HarnessInstallRun>>,
    /// Coalesced in-flight model discovery probes, keyed by harness.
    model_refreshes: Mutex<HashMap<AdapterKind, Arc<tokio::sync::Notify>>>,
    /// How many [`InstallHold`]s exist: an update holds installs as it holds runs.
    held: AtomicUsize,
}

/// While this exists no agent tool install starts (`plan/10` §5). Dropping it lifts the hold.
pub struct InstallHold(Arc<Harnesses>);

impl Drop for InstallHold {
    fn drop(&mut self) {
        self.0.held.fetch_sub(1, Ordering::AcqRel);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type Outcome<T> = Result<T, RpcError>;

fn internal(error: impl std::fmt::Display) -> RpcError {
    tracing::error!(%error, "harness request failed");
    RpcError::internal("internal error")
}

impl Harnesses {
    pub fn new(store: Arc<Store>, options: HarnessOptions) -> Self {
        Self {
            store,
            options,
            command_update: Mutex::default(),
            checks: Mutex::default(),
            installs: Mutex::default(),
            model_refreshes: Mutex::default(),
            held: AtomicUsize::new(0),
        }
    }

    /// True while an update hold is active (used to skip background model refreshes).
    pub fn is_held(&self) -> bool {
        self.held.load(Ordering::Acquire) > 0
    }

    /// Refuses every install from now on, until the hold is dropped. An install that was
    /// recorded before this returns is counted by [`installs_running`](Self::installs_running):
    /// `start_install` checks the hold and records the install under one lock, the same lock the
    /// count is read under, so no install can start after a count that read zero.
    pub fn hold_installs(self: &Arc<Self>) -> InstallHold {
        self.held.fetch_add(1, Ordering::AcqRel);
        InstallHold(self.clone())
    }

    fn home(&self) -> Option<PathBuf> {
        self.options.home.clone().or_else(std::env::home_dir)
    }

    fn plan(&self, kind: AdapterKind) -> Option<InstallPlan> {
        self.options
            .installs
            .iter()
            .find(|(named, _)| *named == kind)
            .map(|(_, plan)| plan.clone())
            .or_else(|| harness::install_plan(kind))
    }

    fn spec(kind: AdapterKind) -> Outcome<&'static harness::Spec> {
        harness::spec(kind).ok_or_else(|| {
            RpcError::invalid(
                "only Claude Code, Codex, Cursor, OpenCode, Pi and Antigravity are agent tools",
            )
        })
    }

    /// Every harness, in the order the app shows them.
    pub fn list(&self) -> Outcome<Vec<HarnessInfo>> {
        harness::HARNESSES
            .into_iter()
            .map(|kind| self.info(kind))
            .collect()
    }

    /// One harness as the owner sees it now. Reads the database and looks for files; it runs
    /// nothing.
    pub fn info(&self, kind: AdapterKind) -> Outcome<HarnessInfo> {
        let spec = Self::spec(kind)?;
        let connection = self.store.harness_connection(kind).map_err(internal)?;
        let check = lock(&self.checks).get(&kind).cloned();
        let home = self.home();
        let (state, path, missing) = match &connection {
            Some(connection) => (
                HarnessState::Connected,
                Some(connection.path.clone()),
                !Path::new(&connection.path).exists(),
            ),
            None => match self.found(kind, home.as_deref())? {
                Some(found) => (
                    HarnessState::NotConnected,
                    Some(found.to_string_lossy().into_owned()),
                    false,
                ),
                None => (HarnessState::NotInstalled, None, false),
            },
        };
        let plan = self.plan(kind);
        Ok(HarnessInfo {
            harness: kind,
            label: spec.label.to_owned(),
            program: spec.program.to_owned(),
            state,
            path,
            version: connection
                .as_ref()
                .map(|connection| connection.version.clone())
                .or_else(|| check.as_ref().and_then(|check| check.version.clone())),
            connected_at: connection
                .as_ref()
                .map(|connection| connection.connected_at),
            settings_file: connection.and_then(|connection| connection.settings_file),
            check,
            missing,
            install: HarnessInstall {
                supported: plan.is_some(),
                command: plan.map_or_else(|| spec.install.to_owned(), |plan| plan.shown),
                vendor_url: spec.vendor_url.to_owned(),
                run: lock(&self.installs).get(&kind).cloned(),
            },
        })
    }

    /// The program of a harness that is not connected, if it is on this computer: found on
    /// `PATH` or where the vendor's installer puts it, else the one the owner connected last
    /// (typed by its path) when it is still there.
    fn found(&self, kind: AdapterKind, home: Option<&Path>) -> Outcome<Option<PathBuf>> {
        if let Ok(Some(found)) = harness::locate(kind, None, home, self.options.search.as_deref()) {
            return Ok(Some(found));
        }
        Ok(self
            .store
            .remembered_harness_path(kind)
            .map_err(internal)?
            .map(PathBuf::from)
            .filter(|path| path.is_file()))
    }

    /// The program to look at: the one named, the connected one, or the one found.
    fn program(&self, kind: AdapterKind, named: Option<&str>) -> Outcome<PathBuf> {
        let spec = Self::spec(kind)?;
        let connected = self.store.harness_connection(kind).map_err(internal)?;
        let named = named.or(connected
            .as_ref()
            .map(|connection| connection.path.as_str()));
        if named.is_none()
            && connected.is_none()
            && let Some(found) = self.found(kind, self.home().as_deref())?
        {
            return Ok(found);
        }
        match harness::locate(
            kind,
            named,
            self.home().as_deref(),
            self.options.search.as_deref(),
        )
        .map_err(RpcError::invalid)?
        {
            Some(path) => Ok(path),
            None => Err(RpcError::invalid(format!(
                "{} was not found on this computer (looked for `{}`). Install it first, or give \
                 the full path of the program.",
                spec.label, spec.program
            ))),
        }
    }

    /// Runs `--version` and the sign-in status command, and remembers what they said. Changes
    /// nothing else.
    pub async fn check(&self, kind: AdapterKind, named: Option<&str>) -> Outcome<HarnessInfo> {
        let program = self.program(kind, named)?;
        let found = harness::check(kind, &program).await;
        lock(&self.checks).insert(kind, found);
        self.info(kind)
    }

    /// Connects a harness: checks that the program runs, adds zerohead to the harness's own
    /// settings where it has such a file, and records the connection. Nothing is recorded when a
    /// step fails.
    pub async fn connect(&self, kind: AdapterKind, named: Option<&str>) -> Outcome<HarnessInfo> {
        let spec = Self::spec(kind)?;
        if self.installing(kind) {
            return Err(RpcError::conflict(format!(
                "{} is being installed. Connect it when the install is done.",
                spec.label
            )));
        }
        let program = self.program(kind, named)?;
        let found = harness::check(kind, &program).await;
        lock(&self.checks).insert(kind, found.clone());
        let Some(version) = found.version else {
            let why = found.problem.unwrap_or_else(|| "it did not run".to_owned());
            return Err(RpcError::invalid(format!(
                "{} did not run, so it was not connected: {why}.",
                spec.label
            )));
        };
        let mut settings_file = None;
        if harness::has_settings_entry(kind) {
            let home = self.home().ok_or_else(|| {
                RpcError::invalid(format!(
                    "zerohead could not find the home folder, so it cannot add its entry to {}'s settings.",
                    spec.label
                ))
            })?;
            settings_file = harness::add_settings_entry(kind, &home)
                .map_err(RpcError::invalid)?
                .map(|file| file.to_string_lossy().into_owned());
        }
        self.store
            .set_harness_connection(&HarnessConnection {
                harness: kind,
                path: program.to_string_lossy().into_owned(),
                version,
                connected_at: now_ms(),
                settings_file,
            })
            .map_err(internal)?;
        self.store
            .remember_harness_path(kind, &program.to_string_lossy())
            .map_err(internal)?;
        // Wake-ups that waited more than a week for this connection are not run now; newer ones
        // run as they would have.
        if let Err(error) = self.drop_stale_wakeups(kind, now_ms()) {
            tracing::error!(%error.message, "could not drop old wake-ups after a connect");
        }
        self.info(kind)
    }

    /// Reads the cached model catalog for `kind`, or returns the built-in curated fallback
    /// catalog when nothing has been cached yet. Never runs a CLI probe.
    pub fn cached_models(&self, kind: AdapterKind) -> Outcome<HarnessModels> {
        Self::spec(kind)?;
        let key = enum_str(&kind);
        match self.store.model_catalog(&key).map_err(internal)? {
            Some(row) => Ok(HarnessModels {
                harness: kind,
                source: row.source,
                account_note: row.account_note,
                fetched_at: Some(row.fetched_at),
                models: row.models,
                problem: row.problem,
            }),
            None => Ok(zerohead_runner::models::fallback_catalog(kind)),
        }
    }

    /// Serves `harness.models`. Without `refresh: true`, reads instantly from SQLite/fallback.
    /// With `refresh: true`, runs coalesced discovery for connected target harness(es).
    pub async fn models(
        &self,
        params: HarnessModelsParams,
        engine: Option<&zerohead_engine::Engine>,
    ) -> Outcome<HarnessModelsResult> {
        let targets: Vec<AdapterKind> = match params.harness {
            Some(kind) => {
                Self::spec(kind)?;
                vec![kind]
            }
            None => harness::HARNESSES.to_vec(),
        };
        let refresh = params.refresh.unwrap_or(false);
        let mut catalogs = Vec::with_capacity(targets.len());
        for kind in targets {
            let catalog = if refresh {
                self.refresh_models(kind, engine).await?
            } else {
                self.cached_models(kind)?
            };
            catalogs.push(catalog);
        }
        Ok(HarnessModelsResult { catalogs })
    }

    /// Runs zero-token model discovery for a connected harness, coalescing concurrent refreshes
    /// for the same harness. On failure, preserves the last `discovered` models while recording
    /// `problem`.
    pub async fn refresh_models(
        &self,
        kind: AdapterKind,
        engine: Option<&zerohead_engine::Engine>,
    ) -> Outcome<HarnessModels> {
        Self::spec(kind)?;
        let Some(conn) = self.store.harness_connection(kind).map_err(internal)? else {
            return self.cached_models(kind);
        };

        let mut waiter = None;
        {
            let mut map = lock(&self.model_refreshes);
            if let Some(existing) = map.get(&kind) {
                let mut notified = Box::pin(existing.clone().notified_owned());
                notified.as_mut().enable();
                waiter = Some(notified);
            } else {
                map.insert(kind, Arc::new(tokio::sync::Notify::new()));
            }
        }
        if let Some(notified) = waiter {
            notified.await;
            return self.cached_models(kind);
        }

        struct RefreshGuard<'a> {
            map: &'a Mutex<HashMap<AdapterKind, Arc<tokio::sync::Notify>>>,
            kind: AdapterKind,
        }
        impl Drop for RefreshGuard<'_> {
            fn drop(&mut self) {
                if let Some(notify) = lock(self.map).remove(&self.kind) {
                    notify.notify_waiters();
                }
            }
        }
        let _guard = RefreshGuard {
            map: &self.model_refreshes,
            kind,
        };

        let key = enum_str(&kind);
        match zerohead_runner::models::discover(kind, Path::new(&conn.path)).await {
            Ok(discovered) => {
                let fetched_at = now_ms();
                let row = CachedModelCatalog {
                    catalog_key: key,
                    source: ModelSource::Discovered,
                    account_note: discovered.account_note.clone(),
                    cli_version: discovered.cli_version.clone().or(Some(conn.version)),
                    models: discovered.models.clone(),
                    fetched_at,
                    problem: None,
                };
                self.store.upsert_model_catalog(&row).map_err(internal)?;
                if let Some(engine) = engine {
                    engine.publish(
                        &CompanyId::from(""),
                        Event::HarnessModelsUpdated { harness: kind },
                    );
                }
                Ok(HarnessModels {
                    harness: kind,
                    source: ModelSource::Discovered,
                    account_note: row.account_note,
                    fetched_at: Some(fetched_at),
                    models: row.models,
                    problem: None,
                })
            }
            Err(problem) => {
                let existing = self.store.model_catalog(&key).map_err(internal)?;
                if let Some(mut row) = existing
                    && row.source == ModelSource::Discovered
                {
                    let _ = self
                        .store
                        .set_model_catalog_problem(&key, Some(&problem))
                        .map_err(internal)?;
                    if let Some(engine) = engine {
                        engine.publish(
                            &CompanyId::from(""),
                            Event::HarnessModelsUpdated { harness: kind },
                        );
                    }
                    row.problem = Some(problem);
                    return Ok(HarnessModels {
                        harness: kind,
                        source: row.source,
                        account_note: row.account_note,
                        fetched_at: Some(row.fetched_at),
                        models: row.models,
                        problem: row.problem,
                    });
                }
                let mut fallback = zerohead_runner::models::fallback_catalog(kind);
                fallback.problem = Some(problem);
                Ok(fallback)
            }
        }
    }

    /// How many agent tool installs are running. A restart would cut each, so an update waits for
    /// them as it does for runs (`plan/10` §5).
    pub fn installs_running(&self) -> usize {
        lock(&self.installs)
            .values()
            .filter(|run| run.state == InstallState::Running)
            .count()
    }

    /// Whether this harness's installer is running now.
    fn installing(&self, kind: AdapterKind) -> bool {
        lock(&self.installs)
            .get(&kind)
            .is_some_and(|run| run.state == InstallState::Running)
    }

    /// Disconnects a harness. The connection is forgotten first, so the owner can always stop
    /// agents from using it; then exactly what Connect added to its settings is removed. When
    /// that cannot be done, the answer says what was left, where and why. A run that is already
    /// going is not stopped; no new one starts.
    pub fn disconnect(&self, kind: AdapterKind) -> Outcome<(HarnessInfo, Option<String>)> {
        let spec = Self::spec(kind)?;
        let mut notice = None;
        if let Some(connection) = self.store.harness_connection(kind).map_err(internal)? {
            self.store
                .delete_harness_connection(kind)
                .map_err(internal)?;
            if let Some(file) = &connection.settings_file {
                let removed = match self.home() {
                    Some(home) => harness::remove_settings_entry(kind, &home),
                    None => Err("zerohead could not find the home folder".to_owned()),
                };
                if let Err(why) = removed {
                    notice = Some(format!(
                        "{} is disconnected. zerohead left its entry in {file} because {}; remove it yourself.",
                        spec.label,
                        why.trim_end_matches('.')
                    ));
                }
            }
        }
        self.store
            .delete_model_catalog(&enum_str(&kind))
            .map_err(internal)?;
        Ok((self.info(kind)?, notice))
    }

    /// Drops the pending wake-ups of this harness's agents that were made more than seven days
    /// before `now`, in every company, and says so in each company's activity log. Returns how
    /// many. A wake-up that old is not what the owner means to start by pressing Connect.
    pub fn drop_stale_wakeups(&self, kind: AdapterKind, now: i64) -> Outcome<usize> {
        const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
        let mut dropped = 0;
        for company in self.store.list_companies().map_err(internal)? {
            let db = self.store.company(&company.id).map_err(internal)?;
            let agents = db.list_agents().map_err(internal)?;
            for wakeup in db.pending_wakeups().map_err(internal)? {
                let Some(agent) = agents
                    .iter()
                    .find(|agent| agent.id == wakeup.agent_id && agent.adapter == kind)
                else {
                    continue;
                };
                if now - wakeup.created_at <= WEEK_MS {
                    continue;
                }
                db.drop_wakeup(&wakeup.id).map_err(internal)?;
                db.add_activity(
                    &zerohead_core::Actor::System,
                    "wakeup.dropped",
                    "agent",
                    agent.id.as_str(),
                    serde_json::json!({
                        "reason": format!(
                            "It waited more than 7 days for {} to be connected.",
                            spec_label(kind)
                        ),
                        "task_id": wakeup.task_id,
                    }),
                )
                .map_err(internal)?;
                dropped += 1;
            }
        }
        Ok(dropped)
    }

    /// The agents of a company whose harness is not connected, with how many wake-ups wait for
    /// each.
    pub fn waiting(&self, company_id: &zerohead_core::CompanyId) -> Outcome<Vec<HarnessWaiting>> {
        let db = self
            .store
            .company(company_id)
            .map_err(|error| match error {
                zerohead_store::StoreError::NotFound(what) => RpcError::not_found(what),
                other => internal(other),
            })?;
        let connected: Vec<AdapterKind> = self
            .store
            .list_harness_connections()
            .map_err(internal)?
            .into_iter()
            .map(|connection| connection.harness)
            .collect();
        let agents = db.list_agents().map_err(internal)?;
        let wakeups = db.pending_wakeups().map_err(internal)?;
        let mut out = Vec::new();
        for agent in agents {
            if !harness::is_harness(agent.adapter) || connected.contains(&agent.adapter) {
                continue;
            }
            let runs = wakeups
                .iter()
                .filter(|wakeup| wakeup.agent_id == agent.id)
                .count() as u32;
            if runs > 0 {
                out.push(HarnessWaiting {
                    agent_id: agent.id,
                    harness: agent.adapter,
                    runs,
                });
            }
        }
        Ok(out)
    }

    /// What an install of `kind` would run, or why it cannot be started (not counting an install
    /// that is already running, which is checked where the run is recorded).
    fn install_plan(&self, kind: AdapterKind) -> Outcome<InstallPlan> {
        let spec = Self::spec(kind)?;
        let plan = self.plan(kind).ok_or_else(|| {
            RpcError::invalid(format!(
                "zerohead cannot install {} on this computer. Follow {} and then press Connect.",
                spec.label, spec.vendor_url
            ))
        })?;
        if self
            .store
            .harness_connection(kind)
            .map_err(internal)?
            .is_some()
        {
            return Err(RpcError::conflict(format!(
                "{} is connected already.",
                spec.label
            )));
        }
        if harness::locate(
            kind,
            None,
            self.home().as_deref(),
            self.options.search.as_deref(),
        )
        .ok()
        .flatten()
        .is_some()
        {
            return Err(RpcError::conflict(format!(
                "{} is installed already. Press Connect.",
                spec.label
            )));
        }
        Ok(plan)
    }

    /// Starts the vendor's installer in the background; its output is in [`HarnessInfo`]'s
    /// `install.run`, and it never starts an agent run.
    ///
    /// `confirm` must be the exact command that will run (the app sends it from the second
    /// press only); anything else is refused and nothing runs.
    pub fn start_install(
        self: &Arc<Self>,
        kind: AdapterKind,
        confirm: Option<&str>,
    ) -> Outcome<HarnessInfo> {
        let plan = self.install_plan(kind)?;
        if confirm != Some(plan.shown.as_str()) {
            return Err(RpcError::invalid(format!(
                "to install {}, confirm the command it runs: send it as `confirm`: {}",
                Self::spec(kind)?.label,
                plan.shown
            )));
        }
        {
            // Checked and recorded under one lock, so two starts cannot both run.
            let mut runs = lock(&self.installs);
            if self.held.load(Ordering::Acquire) > 0 {
                return Err(RpcError::conflict(format!(
                    "zerohead is updating; install {} when it is done.",
                    Self::spec(kind)?.label
                )));
            }
            if runs
                .get(&kind)
                .is_some_and(|run| run.state == InstallState::Running)
            {
                return Err(RpcError::conflict(format!(
                    "{} is being installed already.",
                    Self::spec(kind)?.label
                )));
            }
            runs.insert(
                kind,
                HarnessInstallRun {
                    state: InstallState::Running,
                    output: vec![format!("$ {}", plan.shown)],
                    started_at: now_ms(),
                    finished_at: None,
                    error: None,
                },
            );
        }
        let this = self.clone();
        tokio::runtime::Handle::current().spawn(async move {
            let writer = this.clone();
            let result = harness::run_install(&plan, this.options.home.as_deref(), move |line| {
                if let Some(run) = lock(&writer.installs).get_mut(&kind) {
                    harness::keep_tail(&mut run.output, line);
                }
            })
            .await;
            if let Some(run) = lock(&this.installs).get_mut(&kind) {
                run.finished_at = Some(now_ms());
                match result {
                    Ok(()) => run.state = InstallState::Succeeded,
                    Err(why) => {
                        run.state = InstallState::Failed;
                        run.error = Some(why);
                    }
                }
            }
        });
        self.info(kind)
    }

    /// Runs the vendor's installer here and now, for the command line, printing each line.
    pub async fn install_now(
        &self,
        kind: AdapterKind,
        line: impl Fn(String) + Send + Sync + 'static,
    ) -> Outcome<()> {
        let plan = self.install_plan(kind)?;
        line(format!("$ {}", plan.shown));
        harness::run_install(&plan, self.options.home.as_deref(), line)
            .await
            .map_err(RpcError::invalid)
    }
}

/// The three words for a state, for the command line.
pub fn state_words(info: &HarnessInfo) -> &'static str {
    match info.state {
        HarnessState::NotInstalled => "not installed",
        HarnessState::NotConnected => "installed, not connected",
        HarnessState::Connected if info.missing => "connected, but the program is gone",
        HarnessState::Connected => "connected",
    }
}

fn spec_label(kind: AdapterKind) -> &'static str {
    harness::spec(kind).map_or("the agent tool", |spec| spec.label)
}

// Keep shadowed passive names in storage so removing a Markdown command reveals them again.
fn visible_commands(mut catalog: HarnessCommands) -> HarnessCommands {
    catalog.commands.sort_by_key(|entry| match entry.source {
        HarnessCommandSource::Disk => 0,
        HarnessCommandSource::Builtin => 1,
        HarnessCommandSource::Passive => 2,
    });
    catalog.commands.sort_by(|a, b| a.name.cmp(&b.name));
    catalog.commands.dedup_by(|a, b| a.name == b.name);
    catalog
}

impl Harnesses {
    fn with_dirs<T>(&self, f: impl FnOnce(CommandDirs<'_>) -> T) -> Outcome<T> {
        let home = self
            .home()
            .ok_or_else(|| RpcError::internal("Home folder unavailable."))?;
        let cwd = std::env::current_dir().map_err(internal)?;
        let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        Ok(f(CommandDirs {
            home: &home,
            cwd: &cwd,
            xdg_config_home: xdg.as_deref(),
        }))
    }

    pub(crate) fn command_prompt(&self, kind: AdapterKind, name: &str) -> Outcome<String> {
        self.with_dirs(|dirs| dirs.read_prompt(kind, name))?
            .ok_or_else(|| {
                RpcError::conflict("Command unavailable. Refresh commands on this computer.")
            })
    }

    fn stored_commands(&self, harness: AdapterKind) -> Outcome<HarnessCommands> {
        Ok(self
            .store
            .harness_commands(harness)
            .map_err(internal)?
            .unwrap_or_else(|| HarnessCommands {
                harness,
                cli_version: None,
                discovered_at: None,
                commands: commands::builtins(harness),
            }))
    }

    pub(crate) fn cached_commands(&self, kind: AdapterKind) -> Outcome<HarnessCommands> {
        Self::spec(kind)?;
        self.stored_commands(kind).map(visible_commands)
    }

    fn replace_commands(
        &self,
        harness: AdapterKind,
        source: HarnessCommandSource,
        entries: Vec<HarnessCommandEntry>,
        events: &broadcast::Sender<InstallEvent>,
    ) -> Outcome<HarnessCommands> {
        // Serialize read/merge/write, including concurrent init and local refresh.
        let _guard = lock(&self.command_update);
        let mut catalog = self.stored_commands(harness)?;
        let previous = visible_commands(catalog.clone());
        let mut next: Vec<_> = catalog
            .commands
            .iter()
            .filter(|entry| entry.source != source && entry.source != HarnessCommandSource::Builtin)
            .cloned()
            .collect();
        next.extend(commands::builtins(harness));
        next.extend(entries);
        next.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| (a.source as u8).cmp(&(b.source as u8)))
        });
        let version = self
            .store
            .harness_connection(harness)
            .map_err(internal)?
            .map(|c| c.version)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
            });
        if catalog.discovered_at.is_some()
            && next == catalog.commands
            && version == catalog.cli_version
        {
            return Ok(previous);
        }
        catalog.commands = next;
        catalog.cli_version = version;
        catalog.discovered_at = Some(now_ms());
        self.store
            .upsert_harness_commands(&catalog)
            .map_err(internal)?;
        let current = visible_commands(catalog);
        if current.commands != previous.commands || current.cli_version != previous.cli_version {
            let _ = events.send(InstallEvent::HarnessCommandsUpdated { harness });
        }
        Ok(current)
    }

    pub(crate) fn observe_commands(
        &self,
        kind: AdapterKind,
        names: &[String],
        events: &broadcast::Sender<InstallEvent>,
    ) {
        if kind == AdapterKind::ClaudeCode {
            let _ = self.replace_commands(
                kind,
                HarnessCommandSource::Passive,
                commands::passive_commands(names),
                events,
            );
        }
    }

    pub(crate) fn commands(
        &self,
        p: HarnessCommandsParams,
        remote: bool,
        events: &broadcast::Sender<InstallEvent>,
    ) -> Outcome<HarnessCommandsResult> {
        let refresh = p.refresh.unwrap_or(false);
        if refresh && remote {
            return Err(RpcError::conflict(
                "Refresh commands on the computer itself.",
            ));
        }
        let mut catalogs = Vec::new();
        for kind in p
            .harness
            .map(|k| vec![k])
            .unwrap_or_else(|| harness::HARNESSES.to_vec())
        {
            Self::spec(kind)?;
            catalogs.push(if refresh {
                let disk = self.with_dirs(|dirs| dirs.discover(kind))?;
                self.replace_commands(kind, HarnessCommandSource::Disk, disk, events)?
            } else {
                self.cached_commands(kind)?
            });
        }
        Ok(HarnessCommandsResult { catalogs })
    }
}
