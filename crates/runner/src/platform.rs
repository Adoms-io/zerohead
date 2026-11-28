//! The OS differences: starting a process as the root of its own tree and killing that tree
//! (process groups on macOS and Linux, a Job Object on Windows, both through `process-wrap`),
//! and the signals that ask zerohead itself to stop.

use std::io;
use std::process::ExitStatus;

use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use tokio::process::Command;

pub(crate) type Child = Box<dyn ChildWrapper>;

/// Starts the command so that it and everything it starts can be killed together.
pub(crate) fn spawn(command: Command) -> io::Result<Child> {
    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop);
    #[cfg(unix)]
    command.wrap(process_wrap::tokio::ProcessGroup::leader());
    #[cfg(windows)]
    command.wrap(process_wrap::tokio::JobObject);
    command.spawn()
}

/// Kills the process and everything it started. Fine to call after the process has exited: it
/// then removes whatever the process left running.
pub(crate) fn kill_tree(child: &mut Child) {
    // An error here means there was nothing left to kill.
    let _ = child.start_kill();
}

/// Waits for the process itself, not for the processes it started.
pub(crate) async fn wait(child: &mut Child) -> io::Result<ExitStatus> {
    child.inner_mut().wait().await
}

/// Completes when zerohead is asked to stop: Ctrl-C on every OS, and also SIGTERM on macOS and
/// Linux, which is what service managers send.
pub async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            },
            Err(_) => drop(tokio::signal::ctrl_c().await),
        }
    }
    #[cfg(not(unix))]
    drop(tokio::signal::ctrl_c().await);
}
