//! Agent harnesses on this computer: what is installed, what the owner connected, and the vendor's
//! installer (`harness.*`). Both the server's protocol and the `zerohead harness` command use
//! [`Harnesses`], so they say and do the same.
//!
//! Nothing here starts a model run. A check runs `--version` and a sign-in status command; an
//! install runs the vendor's own installer, only when the owner asked for it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use zerohead_core::{
    AdapterKind, HarnessCheck, HarnessConnection, HarnessInfo, HarnessInstall, HarnessInstallRun,
    HarnessState, InstallState, RpcError, now_ms,
};
use zerohead_runner::harness::{self, InstallPlan};
use zerohead_store::Store;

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
    checks: Mutex<HashMap<AdapterKind, HarnessCheck>>,
    installs: Mutex<HashMap<AdapterKind, HarnessInstallRun>>,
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
            checks: Mutex::default(),
            installs: Mutex::default(),
        }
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
            RpcError::invalid("only Claude Code, Codex, Cursor, OpenCode and Pi are agent tools")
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
            None => {
                match harness::locate(kind, None, home.as_deref(), self.options.search.as_deref()) {
                    Ok(Some(found)) => (
                        HarnessState::NotConnected,
                        Some(found.to_string_lossy().into_owned()),
                        false,
                    ),
                    _ => (HarnessState::NotInstalled, None, false),
                }
            }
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

    /// The program to look at: the one named, the connected one, or the one found.
    fn program(&self, kind: AdapterKind, named: Option<&str>) -> Outcome<PathBuf> {
        let spec = Self::spec(kind)?;
        let connected = self.store.harness_connection(kind).map_err(internal)?;
        let named = named.or(connected
            .as_ref()
            .map(|connection| connection.path.as_str()));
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
        self.info(kind)
    }

    /// Disconnects a harness: removes exactly what Connect added to its settings, then forgets
    /// the connection. A run that is already going is not stopped; no new one starts.
    pub fn disconnect(&self, kind: AdapterKind) -> Outcome<HarnessInfo> {
        Self::spec(kind)?;
        if let Some(connection) = self.store.harness_connection(kind).map_err(internal)? {
            if connection.settings_file.is_some() {
                let home = self.home().ok_or_else(|| {
                    RpcError::invalid(
                        "zerohead could not find the home folder to remove its entry from",
                    )
                })?;
                harness::remove_settings_entry(kind, &home).map_err(RpcError::invalid)?;
            }
            self.store
                .delete_harness_connection(kind)
                .map_err(internal)?;
        }
        self.info(kind)
    }

    /// What an install of `kind` would run, or why it cannot be started.
    fn install_plan(&self, kind: AdapterKind) -> Outcome<InstallPlan> {
        let spec = Self::spec(kind)?;
        let plan = self.plan(kind).ok_or_else(|| {
            RpcError::invalid(format!(
                "zerohead cannot install {} on this computer. Follow {} and then press Connect.",
                spec.label, spec.vendor_url
            ))
        })?;
        if lock(&self.installs)
            .get(&kind)
            .is_some_and(|run| run.state == InstallState::Running)
        {
            return Err(RpcError::conflict(format!(
                "{} is being installed already.",
                spec.label
            )));
        }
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
    pub fn start_install(self: &Arc<Self>, kind: AdapterKind) -> Outcome<HarnessInfo> {
        let plan = self.install_plan(kind)?;
        let started_at = now_ms();
        lock(&self.installs).insert(
            kind,
            HarnessInstallRun {
                state: InstallState::Running,
                output: vec![format!("$ {}", plan.shown)],
                started_at,
                finished_at: None,
                error: None,
            },
        );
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
