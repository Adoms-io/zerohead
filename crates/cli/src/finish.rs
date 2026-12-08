//! `zerohead update --finish`: the helper of an update (`plan/10` §4, milestone 5). Hidden.
//!
//! The server cannot restart itself and watch the result: stopping its unit kills every process
//! in the unit's control group. So the server hard-links its program as `.zerohead.previous` and
//! starts this helper, **that old program**, outside the unit (`systemd-run`). A broken new release
//! therefore cannot break its own rollback. In order:
//!
//! 0. [`Step::Recheck`]: the server still waits for this helper, shown by `.zerohead.new` still
//!    being there: the server deletes it when it gives up after 5 minutes (and stops this helper
//!    first), so a helper that was slow to get here stops nothing.
//! 1. [`Step::StopUnit`]: stop the unit. No run is going (the server held new runs and waited), so
//!    nothing is cancelled.
//! 2. [`Step::CopyData`]: copy `instance.sqlite` and each company's database with SQLite's backup
//!    API into `<data dir>/updates/<old version>/`. A new version may migrate them, and this
//!    program then refuses them ("written by a newer zerohead").
//! 3. [`Step::WriteTrial`]: write the phase `trial: <version>`.
//! 4. [`Step::SwapProgram`]: rename `.zerohead.new` over `zerohead` (atomic).
//! 5. [`Step::StartNew`]: run the new `zerohead service install` (no pairing link: no code in the
//!    journal), then wait, 60 seconds in all, for `/api/health` to answer the new version. Then
//!    [`Step::WriteDone`].
//!
//! When the new version does not answer in time it [rolls back](roll_back): stop, `reset-failed`,
//! put the databases back, rename `.zerohead.previous` over `zerohead`, `service install` again,
//! say so, and skip that version until a later one is published.
//!
//! Everything it asks of the machine is behind [`Machine`], so the tests answer it themselves.
//! It writes no secret and no code to the journal: only the sentences below.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use zerohead_core::UpdatePhase;
use zerohead_store::{HelperOutcome, copy_data, data_copy_dir, restore_data, write_update_outcome};

/// What the helper asks of the machine.
pub trait Machine {
    /// `systemctl --user stop <unit>`; returns once the unit is down.
    fn stop_unit(&self) -> Result<()>;
    /// `systemctl --user reset-failed <unit>`, so the start limit does not block the next start.
    fn reset_failed(&self) -> Result<()>;
    /// Runs `<program> service install` for the unit, without the pairing link: it rewrites the
    /// unit with the settings it has, starts it and waits for its main process to listen.
    fn service_install(&self, program: &Path) -> Result<()>;
    /// The version `/api/health` answers at the service's address, `None` when nothing does.
    fn health_version(&self) -> Option<String>;
}

/// What the helper is asked to do and how long it waits.
pub struct Plan {
    pub home: PathBuf,
    /// The program in its usual place; its folder holds `.zerohead.new` and `.zerohead.previous`.
    pub program: PathBuf,
    /// The version that runs now, the one being left.
    pub from: String,
    /// The version being installed.
    pub to: String,
    /// How long the new version has in all, from starting `service install` (which waits its own
    /// 30 seconds and then fails; that failure does not end this wait), to answer.
    pub health_wait: Duration,
    /// How often it looks.
    pub poll: Duration,
}

impl Plan {
    fn new_file(&self) -> PathBuf {
        self.program.with_file_name(zerohead_update::NEW_FILE)
    }

    fn previous_file(&self) -> PathBuf {
        self.program.with_file_name(zerohead_update::PREVIOUS_FILE)
    }
}

/// The steps in the order they are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Recheck,
    StopUnit,
    CopyData,
    WriteTrial,
    SwapProgram,
    StartNew,
    WriteDone,
}

/// A step that failed, and whether the program and the data are still the old ones.
struct Failed {
    step: Step,
    why: anyhow::Error,
}

fn failed(step: Step) -> impl FnOnce(anyhow::Error) -> Failed {
    move |why| Failed { step, why }
}

/// Runs the helper. `Err` is a failure the owner should read about in the journal; the update
/// state says it in words too.
pub fn finish(plan: &Plan, machine: &dyn Machine, out: &mut dyn Write) -> Result<()> {
    writeln!(out, "Updating zerohead from {} to {}.", plan.from, plan.to)?;
    match go(plan, machine, out) {
        Ok(()) => Ok(()),
        Err(Failed { step, why }) => {
            writeln!(out, "The update to {} failed at {step:?}: {why:#}", plan.to)?;
            match step {
                // The server gave up on this helper: it lifted its hold and may have started
                // runs, so nothing is stopped, written or started here.
                Step::Recheck => bail!("the update to {} did not go on: {why:#}", plan.to),
                // Nothing was changed, or nothing but the unit's being stopped: the old program
                // and the old data are in place, and the old version is started again.
                Step::StopUnit | Step::CopyData | Step::WriteTrial | Step::SwapProgram => {
                    start_old_again(plan, machine, out, &why)?;
                    bail!("the update to {} failed: {why:#}", plan.to);
                }
                // The new program is in place: this is the rollback's case.
                Step::StartNew | Step::WriteDone => roll_back(plan, machine, out, &why),
            }
        }
    }
}

fn go(plan: &Plan, machine: &dyn Machine, out: &mut dyn Write) -> Result<(), Failed> {
    let say = |out: &mut dyn Write, text: &str| {
        let _ = writeln!(out, "{text}");
    };
    // 0. Right before the stop, not at the helper's start: whatever came before was slow.
    if !plan.new_file().exists() {
        return Err(failed(Step::Recheck)(anyhow!(
            "the server gave up on this update and deleted the new program, so nothing was changed"
        )));
    }
    // 1.
    say(out, "Stopping zerohead.");
    machine.stop_unit().map_err(failed(Step::StopUnit))?;
    // 2.
    let copy = data_copy_dir(&plan.home, &plan.from);
    let copied =
        copy_data(&plan.home, &copy).map_err(|error| failed(Step::CopyData)(anyhow!("{error}")))?;
    say(
        out,
        &format!("Copied {} database(s) to {}.", copied.len(), copy.display()),
    );
    // 3.
    write_phase(
        plan,
        &UpdatePhase::Trial {
            version: plan.to.clone(),
        },
        None,
        None,
    )
    .map_err(failed(Step::WriteTrial))?;
    // 4. Atomic: at every moment `zerohead` is a whole program.
    zerohead_runner::platform::program::put_in_place(&plan.new_file(), &plan.program).map_err(
        |error| failed(Step::SwapProgram)(anyhow!("could not put {} in place ({error})", plan.to)),
    )?;
    say(out, &format!("zerohead {} is in place.", plan.to));
    // 5.
    start_new(plan, machine, out).map_err(failed(Step::StartNew))?;
    // The new version answers: the old copies but this one go, and `done` is written.
    let _ = zerohead_store::prune_data_copies(&plan.home, &plan.from);
    write_phase(
        plan,
        &UpdatePhase::Done {
            version: plan.to.clone(),
        },
        Some((&format!("Updated to {}.", plan.to), false)),
        None,
    )
    .map_err(failed(Step::WriteDone))?;
    say(out, &format!("Updated to {}.", plan.to));
    Ok(())
}

/// Runs the new program's `service install` and waits for it to say its version. The time is the
/// plan's, in all, counted from before `service install`: that command waits 30 seconds for the
/// server and then fails, but a release that needs longer (a migration of a big database) still
/// has the rest of the plan's time, since the unit is started and goes on (`plan/10` §4).
fn start_new(plan: &Plan, machine: &dyn Machine, out: &mut dyn Write) -> Result<()> {
    let started = Instant::now();
    writeln!(out, "Starting zerohead {}.", plan.to)?;
    let installed = machine.service_install(&plan.program);
    let mut last = None;
    loop {
        match machine.health_version() {
            Some(version) if version == plan.to => return Ok(()),
            other => last = other.or(last),
        }
        if started.elapsed() >= plan.health_wait {
            return Err(match last {
                Some(version) => anyhow!(
                    "the server answers, but as {version}, not {} (waited {} seconds)",
                    plan.to,
                    plan.health_wait.as_secs()
                ),
                None => match installed {
                    Err(error) => anyhow!(
                        "the server did not answer within {} seconds ({error:#})",
                        plan.health_wait.as_secs()
                    ),
                    Ok(()) => anyhow!(
                        "the server did not answer within {} seconds",
                        plan.health_wait.as_secs()
                    ),
                },
            });
        }
        std::thread::sleep(plan.poll);
    }
}

/// `trial` and `done` and the words of how it ended, written without the schema check (the
/// database may already be the new version's).
fn write_phase(
    plan: &Plan,
    phase: &UpdatePhase,
    words: Option<(&str, bool)>,
    skip: Option<&str>,
) -> Result<()> {
    write_update_outcome(&plan.home, &HelperOutcome { phase, words, skip })
        .map_err(|error| anyhow!("could not write the update state ({error})"))
}

/// A step before the new program was in place failed: start the old version again, say so, and
/// skip the version. The program and the data are the old ones.
fn start_old_again(
    plan: &Plan,
    machine: &dyn Machine,
    out: &mut dyn Write,
    why: &anyhow::Error,
) -> Result<()> {
    let _ = std::fs::remove_file(plan.new_file());
    let words = format!(
        "The update to {} did not start ({why:#}). zerohead is still {}.",
        plan.to, plan.from
    );
    // `service install` rewrites the unit and restarts it with the old program, which is right
    // after a stop and also after a stop that failed (the old program is what is in place).
    let started = machine.service_install(&plan.program);
    if let Err(error) = &started {
        writeln!(out, "Could not start {} again: {error:#}", plan.from)?;
    }
    write_phase(
        plan,
        &UpdatePhase::Idle,
        Some((&words, true)),
        Some(&plan.to),
    )?;
    writeln!(out, "{words}")?;
    Ok(())
}

/// The new version did not answer: back to the old one (`plan/10` §4, "Rollback").
fn roll_back(
    plan: &Plan,
    machine: &dyn Machine,
    out: &mut dyn Write,
    why: &anyhow::Error,
) -> Result<()> {
    writeln!(out, "Going back to {}.", plan.from)?;
    let words = format!(
        "{} did not start, so zerohead went back to {}.",
        plan.to, plan.from
    );
    let mut problems = Vec::new();
    let mut note = |what: &str, result: Result<()>| {
        let failed = result.is_err();
        if let Err(error) = result {
            problems.push(format!("{what}: {error:#}"));
        }
        failed
    };
    // A unit that keeps failing is stopped by the manager's own start limit: forget that first
    // or the old version could not start either.
    let stopped = !note("stop", machine.stop_unit());
    note("reset-failed", machine.reset_failed());
    // A database file is replaced only under a stopped service: a server that is still running
    // would keep the old file open.
    let copy = data_copy_dir(&plan.home, &plan.from);
    if stopped {
        note(
            "restore the data",
            restore_data(&copy, &plan.home)
                .map(drop)
                .map_err(|error| anyhow!("{error}")),
        );
    } else {
        note(
            "restore the data",
            Err(anyhow!(
                "the data was not put back because the service did not stop"
            )),
        );
    }
    let put_back = !note(
        "put the old program back",
        zerohead_runner::platform::program::put_in_place(&plan.previous_file(), &plan.program)
            .map_err(|error| anyhow!("{error}")),
    );
    note("start", machine.service_install(&plan.program));
    let old_program = if put_back {
        plan.program.clone()
    } else {
        plan.previous_file()
    };
    if problems.is_empty() {
        write_phase(
            plan,
            &UpdatePhase::Idle,
            Some((&words, true)),
            Some(&plan.to),
        )?;
        writeln!(out, "{words}")?;
        bail!("{words} ({why:#})");
    }
    // The way back did not work either. The words say what to do; nothing here goes on guessing.
    let words = format!(
        "{} did not start, and zerohead could not go back to {} ({}). The old program is {} and a copy of the data is in {}.",
        plan.to,
        plan.from,
        problems.join("; "),
        old_program.display(),
        copy.display()
    );
    let _ = write_phase(
        plan,
        &UpdatePhase::Idle,
        Some((&words, true)),
        Some(&plan.to),
    );
    writeln!(out, "{words}")?;
    bail!("{words}")
}

/// The real machine: the user's service manager and the address the service listens on.
pub struct SystemMachine {
    pub service: zerohead_runner::platform::service::Service,
    pub address: std::net::SocketAddr,
}

/// The arguments of `zerohead service install` for the helper: `--name` belongs to `service`.
fn install_args(name: &str) -> Vec<String> {
    ["service", "--name", name, "install", "--no-pairing-link"]
        .map(str::to_owned)
        .to_vec()
}

impl Machine for SystemMachine {
    fn stop_unit(&self) -> Result<()> {
        self.service.stop().map_err(Into::into)
    }

    fn reset_failed(&self) -> Result<()> {
        self.service.reset_failed().map_err(Into::into)
    }

    fn service_install(&self, program: &Path) -> Result<()> {
        // The program at its usual path (never `.zerohead.previous`), so the unit names it. The
        // data folder, address and port are the unit's own: `service install` reads them back.
        let mut command = std::process::Command::new(program);
        command.args(install_args(&self.service.name));
        if self.service.runtime {
            command.env("ZEROHEAD_SERVICE_RUNTIME", "1");
        }
        let output = command.output()?;
        if output.status.success() {
            return Ok(());
        }
        Err(anyhow!(
            "`service install` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }

    fn health_version(&self) -> Option<String> {
        let body = super::health(self.address)?;
        serde_json::from_str::<serde_json::Value>(&body)
            .ok()?
            .get("version")?
            .as_str()
            .map(str::to_owned)
    }
}

// Unix: the stand-in programs are shell scripts (`#!/bin/sh`).
#[cfg(all(test, unix))]
mod tests {
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;
    use std::rc::Rc;

    use super::*;
    use zerohead_store::Store;

    #[test]
    fn the_install_command_the_helper_runs_is_one_the_program_understands() {
        use clap::Parser;
        let mut argv = vec!["zerohead".to_owned()];
        argv.extend(install_args("zerohead-test"));
        let cli = crate::Cli::try_parse_from(&argv).unwrap_or_else(|error| panic!("{error}"));
        let crate::Command::Service { name, action, .. } = cli.command else {
            panic!("not a service command: {argv:?}");
        };
        assert_eq!(name, "zerohead-test");
        assert!(matches!(
            action,
            crate::ServiceAction::Install {
                no_pairing_link: true
            }
        ));
    }

    const OLD: &str = "0.1.4";
    const NEW: &str = "0.2.0";

    /// What the new program does when the unit is started with it.
    #[derive(Clone)]
    enum Behaviour {
        Serves,
        /// `service install` itself fails (the program exits at once).
        InstallFails,
        /// The unit starts, but the server never answers.
        Silent,
        /// The server answers as another version.
        WrongVersion(&'static str),
        /// `service install` waits its own 30 seconds and fails with "does not answer", though
        /// the server then answers: `install_takes` is how long it waits, `serves_after` when
        /// the server really answers, both from the start of `service install`.
        Slow {
            install_takes: Duration,
            serves_after: Option<Duration>,
        },
    }

    /// A made-up service manager. Each `Event` carries what the folder looked like at the time.
    struct Fake {
        dir: PathBuf,
        home: PathBuf,
        log: Rc<RefCell<Vec<String>>>,
        serving: RefCell<Option<String>>,
        /// How the program that is in place at `service install` behaves, by what it says.
        behaviour: Box<dyn Fn(&str) -> Behaviour>,
        /// Fails these calls by name.
        fail: Vec<&'static str>,
        /// When the server answers, for [`Behaviour::Slow`]: the version and the moment.
        late: RefCell<Option<(String, Instant)>>,
        stops: RefCell<u32>,
    }

    fn says(path: &Path) -> String {
        let output = std::process::Command::new(path)
            .arg("--version")
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    impl Fake {
        fn note(&self, what: &str) {
            let program = self.dir.join("zerohead");
            self.log.borrow_mut().push(format!(
                "{what} [program {}; new {}; previous {}]",
                says(&program),
                self.dir.join(".zerohead.new").exists(),
                self.dir.join(".zerohead.previous").exists()
            ));
        }
    }

    impl Machine for Fake {
        fn stop_unit(&self) -> Result<()> {
            self.note("stop");
            *self.serving.borrow_mut() = None;
            *self.late.borrow_mut() = None;
            let nth = {
                *self.stops.borrow_mut() += 1;
                *self.stops.borrow()
            };
            if self.fail.contains(&"stop") || (nth > 1 && self.fail.contains(&"stop-again")) {
                bail!("the manager would not stop it");
            }
            Ok(())
        }

        fn reset_failed(&self) -> Result<()> {
            self.note("reset-failed");
            Ok(())
        }

        fn service_install(&self, program: &Path) -> Result<()> {
            assert_eq!(program, self.dir.join("zerohead"), "always the usual path");
            let version = says(program);
            self.note(&format!("service install ({version})"));
            if self.fail.contains(&"install-old") && version == format!("zerohead {OLD}") {
                bail!("the old one would not start either");
            }
            let behaviour = (self.behaviour)(&version);
            // What the new version does to the data as soon as it starts, whether or not it then
            // answers: it migrates.
            if version == format!("zerohead {NEW}") && !matches!(behaviour, Behaviour::InstallFails)
            {
                let conn = rusqlite::Connection::open(self.home.join("instance.sqlite")).unwrap();
                conn.execute(
                    "INSERT INTO marks VALUES ('written by the new version')",
                    [],
                )
                .unwrap();
                conn.pragma_update(None, "user_version", 99).unwrap();
                // What it wrote is in the database file; the journal beside it is stale.
                conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                    .unwrap();
                drop(conn);
                std::fs::write(self.home.join("instance.sqlite-wal"), "new wal").unwrap();
            }
            match behaviour {
                Behaviour::Serves => {
                    *self.serving.borrow_mut() =
                        version.strip_prefix("zerohead ").map(str::to_owned);
                    Ok(())
                }
                Behaviour::InstallFails => bail!("`service install` failed: it exited at once"),
                Behaviour::Silent => Ok(()),
                Behaviour::Slow {
                    install_takes,
                    serves_after,
                } => {
                    let began = Instant::now();
                    if let Some(after) = serves_after {
                        *self.late.borrow_mut() = Some((
                            version.strip_prefix("zerohead ").unwrap().to_owned(),
                            began + after,
                        ));
                    }
                    std::thread::sleep(install_takes);
                    bail!("the service was started but does not answer")
                }
                Behaviour::WrongVersion(other) => {
                    *self.serving.borrow_mut() = Some(other.to_owned());
                    Ok(())
                }
            }
        }

        fn health_version(&self) -> Option<String> {
            if let Some((version, at)) = &*self.late.borrow()
                && Instant::now() >= *at
            {
                return Some(version.clone());
            }
            self.serving.borrow().clone()
        }
    }

    struct Fixture {
        root: tempfile::TempDir,
        log: Rc<RefCell<Vec<String>>>,
    }

    impl Fixture {
        fn bin(&self) -> PathBuf {
            self.root.path().join("bin")
        }

        fn home(&self) -> PathBuf {
            self.root.path().join("data")
        }

        /// The old program in place with `.zerohead.previous` linked to it, the new one as
        /// `.zerohead.new`, a data folder with a marked database, and the phase the server
        /// leaves: `restarting`.
        fn new() -> Fixture {
            let root = tempfile::tempdir().unwrap();
            let fixture = Fixture {
                root,
                log: Rc::default(),
            };
            let bin = fixture.bin();
            std::fs::create_dir_all(&bin).unwrap();
            for (name, version) in [("zerohead", OLD), (".zerohead.new", NEW)] {
                std::fs::write(
                    bin.join(name),
                    crate::update_common::program_saying(version),
                )
                .unwrap();
                std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755))
                    .unwrap();
            }
            std::fs::hard_link(bin.join("zerohead"), bin.join(".zerohead.previous")).unwrap();
            let home = fixture.home();
            let store = Store::open(&home).unwrap();
            store
                .set_update_phase(&UpdatePhase::Restarting {
                    version: NEW.into(),
                })
                .unwrap();
            drop(store);
            let conn = rusqlite::Connection::open(home.join("instance.sqlite")).unwrap();
            conn.execute("CREATE TABLE marks (v TEXT)", []).unwrap();
            conn.execute(
                "INSERT INTO marks VALUES ('written by the old version')",
                [],
            )
            .unwrap();
            // A company with a database of its own.
            let company = home.join("companies/c1");
            std::fs::create_dir_all(&company).unwrap();
            let conn = rusqlite::Connection::open(company.join("company.sqlite")).unwrap();
            conn.execute("CREATE TABLE marks (v TEXT)", []).unwrap();
            conn.execute("INSERT INTO marks VALUES ('company data')", [])
                .unwrap();
            fixture
        }

        fn machine(
            &self,
            behaviour: impl Fn(&str) -> Behaviour + 'static,
            fail: &[&'static str],
        ) -> Fake {
            Fake {
                dir: self.bin(),
                home: self.home(),
                log: self.log.clone(),
                serving: RefCell::new(Some(OLD.into())),
                behaviour: Box::new(behaviour),
                fail: fail.to_vec(),
                late: RefCell::default(),
                stops: RefCell::default(),
            }
        }

        fn plan(&self) -> Plan {
            Plan {
                home: self.home(),
                program: self.bin().join("zerohead"),
                from: OLD.into(),
                to: NEW.into(),
                health_wait: Duration::from_millis(300),
                poll: Duration::from_millis(10),
            }
        }

        fn run(&self, machine: &Fake) -> (Result<()>, String) {
            let mut out = Vec::new();
            let result = finish(&self.plan(), machine, &mut out);
            (result, String::from_utf8(out).unwrap())
        }

        fn marks(&self) -> Vec<String> {
            let conn = rusqlite::Connection::open(self.home().join("instance.sqlite")).unwrap();
            let mut stmt = conn.prepare("SELECT v FROM marks ORDER BY rowid").unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .map(std::result::Result::unwrap)
                .collect()
        }

        fn state(&self) -> (String, Option<String>, Option<String>, Option<String>) {
            let conn = rusqlite::Connection::open(self.home().join("instance.sqlite")).unwrap();
            conn.query_row(
                "SELECT phase, result, error, skip FROM update_state",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
        }

        fn program(&self) -> String {
            says(&self.bin().join("zerohead"))
        }

        fn files(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(self.bin())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    #[test]
    fn a_good_update_takes_every_step_in_order_and_ends_done() {
        let fixture = Fixture::new();
        let machine = fixture.machine(|_| Behaviour::Serves, &[]);
        let (result, said) = fixture.run(&machine);
        result.unwrap();

        let log = fixture.log.borrow().clone();
        assert_eq!(
            log,
            [
                // 1. stopped with the old program in place and the new one waiting.
                format!("stop [program zerohead {OLD}; new true; previous true]"),
                // 5. the new program is at the usual path and the new file is gone.
                format!(
                    "service install (zerohead {NEW}) [program zerohead {NEW}; new false; previous true]"
                ),
            ]
        );
        // 2. The copy was made before the new version touched anything.
        let copy = fixture.home().join("updates").join(OLD);
        let copied = rusqlite::Connection::open(copy.join("instance.sqlite")).unwrap();
        let marks: Vec<String> = copied
            .prepare("SELECT v FROM marks")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(std::result::Result::unwrap)
            .collect();
        assert_eq!(marks, ["written by the old version"]);
        assert!(copy.join("companies/c1/company.sqlite").is_file());
        // 3 and 6.
        let (phase, result, error, skip) = fixture.state();
        assert_eq!(phase, format!("done: {NEW}"));
        assert_eq!(result.as_deref(), Some("Updated to 0.2.0."));
        assert_eq!((error, skip), (None, None));
        // 4. The program is the new one, and the old one is kept.
        assert_eq!(fixture.program(), format!("zerohead {NEW}"));
        assert_eq!(
            says(&fixture.bin().join(".zerohead.previous")),
            format!("zerohead {OLD}")
        );
        // The sentences are the journal's: no code, no secret.
        assert!(said.contains("Updated to 0.2.0."), "{said}");
        assert!(!said.to_lowercase().contains("pairing"), "{said}");
    }

    #[test]
    fn only_the_last_copy_of_the_data_is_kept_after_a_good_update() {
        let fixture = Fixture::new();
        let older = fixture.home().join("updates/0.1.3");
        std::fs::create_dir_all(&older).unwrap();
        std::fs::write(older.join("instance.sqlite"), "old copy").unwrap();
        let machine = fixture.machine(|_| Behaviour::Serves, &[]);
        fixture.run(&machine).0.unwrap();
        let kept: Vec<_> = std::fs::read_dir(fixture.home().join("updates"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(kept, [OLD]);
    }

    fn rolled_back(fixture: &Fixture, machine: &Fake) -> String {
        let (result, said) = fixture.run(machine);
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains("0.2.0 did not start, so zerohead went back to 0.1.4."),
            "{error}"
        );
        said
    }

    fn assert_old_version_is_back(fixture: &Fixture) {
        // The old program, the old data, the version skipped, and the words.
        assert_eq!(fixture.program(), format!("zerohead {OLD}"));
        assert!(!fixture.bin().join(".zerohead.new").exists());
        assert_eq!(
            fixture.files(),
            ["zerohead"],
            "no .zerohead.previous: it is the program again"
        );
        assert_eq!(
            fixture.marks(),
            ["written by the old version"],
            "the databases are put back: nothing the new version wrote is left"
        );
        let home = fixture.home();
        assert!(!home.join("instance.sqlite-wal").exists());
        let company = rusqlite::Connection::open(home.join("companies/c1/company.sqlite")).unwrap();
        let count: i64 = company
            .query_row("SELECT count(*) FROM marks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let conn = rusqlite::Connection::open(home.join("instance.sqlite")).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_ne!(version, 99, "the old schema is back");
        let (phase, result, error, skip) = fixture.state();
        assert_eq!(phase, "idle");
        let words = "0.2.0 did not start, so zerohead went back to 0.1.4.";
        assert_eq!(result.as_deref(), Some(words));
        assert_eq!(error.as_deref(), Some(words));
        assert_eq!(skip.as_deref(), Some("0.2.0"), "skipped until a later one");
    }

    #[test]
    fn a_new_version_that_exits_at_once_is_rolled_back() {
        let fixture = Fixture::new();
        let machine = fixture.machine(
            |version| {
                if version.ends_with(NEW) {
                    Behaviour::InstallFails
                } else {
                    Behaviour::Serves
                }
            },
            &[],
        );
        let said = rolled_back(&fixture, &machine);
        assert_old_version_is_back(&fixture);
        let log = fixture.log.borrow().clone();
        // stop, then the new one fails, then: stop, reset-failed (before the old one starts),
        // and the old program is started with `service install`.
        let steps: Vec<&str> = log
            .iter()
            .map(|line| line.split(" [").next().unwrap())
            .collect();
        assert_eq!(
            steps,
            [
                "stop",
                "service install (zerohead 0.2.0)",
                "stop",
                "reset-failed",
                "service install (zerohead 0.1.4)"
            ],
            "{said}"
        );
        // The old program is already back when the old one is started.
        assert!(
            log.last()
                .unwrap()
                .contains("[program zerohead 0.1.4; new false; previous false]")
        );
    }

    #[test]
    fn a_new_version_that_never_answers_or_answers_as_another_is_rolled_back() {
        for behaviour in [Behaviour::Silent, Behaviour::WrongVersion("0.1.9")] {
            let fixture = Fixture::new();
            let machine = fixture.machine(
                move |version| {
                    if version.ends_with(NEW) {
                        behaviour.clone()
                    } else {
                        Behaviour::Serves
                    }
                },
                &[],
            );
            let said = rolled_back(&fixture, &machine);
            assert_old_version_is_back(&fixture);
            assert!(said.contains("Going back to 0.1.4."), "{said}");
        }
    }

    fn slow(install_takes: u64, serves_after: Option<u64>) -> impl Fn(&str) -> Behaviour {
        move |version| {
            if version.ends_with(NEW) {
                Behaviour::Slow {
                    install_takes: Duration::from_millis(install_takes),
                    serves_after: serves_after.map(Duration::from_millis),
                }
            } else {
                Behaviour::Serves
            }
        }
    }

    #[test]
    fn a_new_version_slower_than_service_installs_own_wait_still_gets_the_whole_budget() {
        // `service install` gave up after 100 ms ("does not answer"), the budget is 300 ms in
        // all, and the server answers at 200 ms: that is an update, not a rollback.
        let fixture = Fixture::new();
        let machine = fixture.machine(slow(100, Some(200)), &[]);
        let (result, said) = fixture.run(&machine);
        result.unwrap_or_else(|error| panic!("{error:#}\n{said}"));
        assert_eq!(fixture.program(), format!("zerohead {NEW}"));
        assert_eq!(fixture.state().0, format!("done: {NEW}"));
    }

    #[test]
    fn the_new_version_has_the_budget_in_all_not_more() {
        // `service install` waits 200 ms and fails, the server never answers, the budget is
        // 400 ms: the helper stops at 400 ms from the start, not 600 ms.
        let fixture = Fixture::new();
        let machine = fixture.machine(slow(200, None), &[]);
        let mut plan = fixture.plan();
        plan.health_wait = Duration::from_millis(400);
        let started = Instant::now();
        let mut out = Vec::new();
        let result = finish(&plan, &machine, &mut out);
        let took = started.elapsed();
        assert!(result.is_err());
        assert!(took >= Duration::from_millis(400), "{took:?}");
        assert!(took < Duration::from_millis(550), "{took:?}");
        assert_eq!(fixture.program(), format!("zerohead {OLD}"), "rolled back");
    }

    #[test]
    fn a_helper_that_found_the_new_file_gone_stops_nothing() {
        // The server gave up on this helper and deleted `.zerohead.new` (and lifted its hold):
        // stopping the unit now would cut a run the server let start again.
        let fixture = Fixture::new();
        std::fs::remove_file(fixture.bin().join(".zerohead.new")).unwrap();
        let machine = fixture.machine(|_| Behaviour::Serves, &[]);
        let (result, said) = fixture.run(&machine);
        assert!(result.is_err());
        assert!(
            fixture.log.borrow().is_empty(),
            "no stop, no start: {:?}",
            fixture.log.borrow()
        );
        assert!(said.contains("gave up"), "{said}");
        assert_eq!(fixture.program(), format!("zerohead {OLD}"));
        assert!(
            !fixture.home().join("updates").join(OLD).exists(),
            "no copy was made"
        );
        assert_eq!(
            fixture.state().0,
            format!("restarting: {NEW}"),
            "the state is the server's to settle"
        );
    }

    #[test]
    fn a_rollback_whose_stop_failed_puts_no_database_back_and_says_so() {
        let fixture = Fixture::new();
        let machine = fixture.machine(
            |version| {
                if version.ends_with(NEW) {
                    Behaviour::Silent
                } else {
                    Behaviour::Serves
                }
            },
            &["stop-again"],
        );
        let (result, _) = fixture.run(&machine);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("could not go back to 0.1.4"), "{error}");
        assert!(
            error.contains("the data was not put back because the service did not stop"),
            "{error}"
        );
        // What the new version wrote is still there: no file under a running server was replaced.
        assert_eq!(
            fixture.marks(),
            ["written by the old version", "written by the new version"]
        );
        let (_, _, _, skip) = fixture.state();
        assert_eq!(skip.as_deref(), Some("0.2.0"));
    }

    #[test]
    fn a_stop_that_fails_changes_nothing_and_says_so() {
        let fixture = Fixture::new();
        let machine = fixture.machine(|_| Behaviour::Serves, &["stop"]);
        let (result, _) = fixture.run(&machine);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("would not stop it")
        );
        // The old program and data stand; the new file is deleted; the version is skipped.
        assert_eq!(fixture.program(), format!("zerohead {OLD}"));
        assert!(!fixture.bin().join(".zerohead.new").exists());
        assert_eq!(fixture.marks(), ["written by the old version"]);
        assert!(
            !fixture.home().join("updates").join(OLD).exists(),
            "no copy was made"
        );
        let (phase, _, error, skip) = fixture.state();
        assert_eq!(phase, "idle");
        assert!(error.unwrap().contains("did not start"));
        assert_eq!(skip.as_deref(), Some("0.2.0"));
    }

    #[test]
    fn a_swap_that_fails_starts_the_old_version_again() {
        let fixture = Fixture::new();
        // The new file is a folder: the rename fails after the unit was stopped and the data
        // copied.
        std::fs::remove_file(fixture.bin().join(".zerohead.new")).unwrap();
        std::fs::create_dir(fixture.bin().join(".zerohead.new")).unwrap();
        let machine = fixture.machine(|_| Behaviour::Serves, &[]);
        let (result, _) = fixture.run(&machine);
        assert!(result.is_err());
        assert_eq!(fixture.program(), format!("zerohead {OLD}"));
        let steps: Vec<String> = fixture
            .log
            .borrow()
            .iter()
            .map(|line| line.split(" [").next().unwrap().to_owned())
            .collect();
        assert_eq!(steps, ["stop", "service install (zerohead 0.1.4)"]);
        assert_eq!(fixture.state().0, "idle");
    }

    #[test]
    fn a_way_back_that_fails_says_where_everything_is() {
        let fixture = Fixture::new();
        let machine = fixture.machine(
            |version| {
                if version.ends_with(NEW) {
                    Behaviour::Silent
                } else {
                    Behaviour::Serves
                }
            },
            &["install-old"],
        );
        let (result, _) = fixture.run(&machine);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("could not go back to 0.1.4"), "{error}");
        // The old program was put back before the last step failed: it is `zerohead` now.
        assert!(
            error.contains(&format!(
                "The old program is {}",
                fixture.bin().join("zerohead").display()
            )),
            "{error}"
        );
        assert!(!error.contains(".zerohead.previous"), "{error}");
        assert!(error.contains("updates"), "{error}");
        let (phase, result, error, skip) = fixture.state();
        assert_eq!(phase, "idle");
        assert!(result.unwrap().contains("could not go back"));
        assert!(error.is_some());
        assert_eq!(skip.as_deref(), Some("0.2.0"));
    }
}
