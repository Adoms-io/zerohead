//! Runs one agent process: reads its output into `RunEvent`s and makes sure the stream ends with
//! `Finished`, whether the process exits, is cancelled or times out.

use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::{self, Sender};
use tokio::task::JoinHandle;

use crate::claude_stream::Parser;
use crate::platform::{self, Child};
use crate::{CancelHandle, RunEvent, RunHandle, RunOutcome, RunnerError};

/// How long to keep reading output after the process is gone. Only matters when something that
/// escaped the kill still holds the pipes open.
const DRAIN: Duration = Duration::from_secs(2);

enum Ended {
    Exited(std::io::Result<ExitStatus>),
    Cancelled,
    TimedOut,
}

pub(crate) fn start(
    mut command: Command,
    timeout: Duration,
    parser: Parser,
) -> Result<RunHandle, RunnerError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let program = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    let child = platform::spawn(command).map_err(|source| RunnerError::Spawn {
        command: program,
        source,
    })?;
    let (events, receiver) = mpsc::channel(256);
    let cancel = CancelHandle::new();
    tokio::spawn(supervise(child, events, cancel.clone(), timeout, parser));
    Ok(RunHandle {
        events: receiver,
        cancel,
    })
}

/// The agent's process tree. It is killed exactly once: when the run ends, or on drop if the
/// run is abandoned midway (its task dropped at shutdown, say), so nothing is left running.
struct Tree {
    child: Child,
    killed: bool,
}

impl Tree {
    fn kill(&mut self) {
        // Only once: after the process is reaped, its group ID is free for the OS to reuse.
        if !self.killed {
            self.killed = true;
            platform::kill_tree(&mut self.child);
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.kill();
    }
}

async fn supervise(
    child: Child,
    events: Sender<RunEvent>,
    cancel: CancelHandle,
    timeout: Duration,
    parser: Parser,
) {
    let mut tree = Tree {
        child,
        killed: false,
    };
    let pid = tree.child.id().unwrap_or_default();
    let _ = events.send(RunEvent::Started { pid }).await;
    let stdout = tree.child.stdout().take();
    let stdout = tokio::spawn(read_stdout(stdout, events.clone(), parser));
    let stderr = tree.child.stderr().take();
    let stderr = tokio::spawn(read_stderr(stderr, events.clone()));

    let ended = tokio::select! {
        status = platform::wait(&mut tree.child) => Ended::Exited(status),
        () = cancel.cancelled() => Ended::Cancelled,
        // nobody is listening any more
        () = events.closed() => Ended::Cancelled,
        () = tokio::time::sleep(timeout) => Ended::TimedOut,
    };
    // Always, so nothing the agent started outlives the run.
    tree.kill();
    if !matches!(ended, Ended::Exited(_)) {
        let _ = platform::wait(&mut tree.child).await;
    }
    let parser = drain(stdout).await.unwrap_or_default();
    let last_stderr = drain(stderr).await.flatten();

    let mut exit_code = None;
    let (outcome, error) = match ended {
        Ended::Cancelled => (RunOutcome::Cancelled, Some("cancelled".to_owned())),
        Ended::TimedOut => {
            let error = format!("timed out after {} s", timeout.as_secs());
            (RunOutcome::TimedOut, Some(error))
        }
        Ended::Exited(Err(error)) => (RunOutcome::Failed, Some(error.to_string())),
        Ended::Exited(Ok(status)) => {
            exit_code = status.code();
            if status.success() && !parser.is_error {
                (RunOutcome::Succeeded, None)
            } else {
                let error = if parser.is_error && parser.result_text.is_some() {
                    parser.result_text.clone()
                } else {
                    let exit = match status.code() {
                        Some(code) => format!("exited with code {code}"),
                        None => "killed by a signal".to_owned(),
                    };
                    Some(match last_stderr {
                        Some(line) => format!("{exit}: {line}"),
                        None => exit,
                    })
                };
                (RunOutcome::Failed, error)
            }
        }
    };
    let finished = RunEvent::Finished {
        outcome,
        exit_code,
        result_text: parser.result_text,
        error,
    };
    let _ = events.send(finished).await;
}

/// Waits for a reader to reach the end of its pipe, but not for long.
async fn drain<T>(mut reader: JoinHandle<T>) -> Option<T> {
    match tokio::time::timeout(DRAIN, &mut reader).await {
        Ok(result) => result.ok(),
        Err(_) => {
            reader.abort();
            None
        }
    }
}

async fn read_stdout(
    stdout: Option<impl AsyncRead + Unpin>,
    events: Sender<RunEvent>,
    mut parser: Parser,
) -> Parser {
    let Some(stdout) = stdout else { return parser };
    let mut lines = Lines::new(stdout);
    while let Some(line) = lines.next().await {
        for event in parser.line(&line) {
            let _ = events.send(event).await;
        }
    }
    parser
}

/// Forwards stderr and returns its last non-empty line, which usually says why a run failed.
async fn read_stderr(
    stderr: Option<impl AsyncRead + Unpin>,
    events: Sender<RunEvent>,
) -> Option<String> {
    let mut lines = Lines::new(stderr?);
    let mut last = None;
    while let Some(line) = lines.next().await {
        if !line.trim().is_empty() {
            last = Some(line.clone());
        }
        let _ = events.send(RunEvent::Stderr { line }).await;
    }
    last
}

/// Lines of a pipe. Bytes that are not UTF-8 are replaced rather than ending the stream.
struct Lines<R> {
    reader: BufReader<R>,
    buffer: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
            buffer: Vec::new(),
        }
    }

    async fn next(&mut self) -> Option<String> {
        self.buffer.clear();
        match self.reader.read_until(b'\n', &mut self.buffer).await {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                let line = String::from_utf8_lossy(&self.buffer);
                Some(line.trim_end_matches(['\n', '\r']).to_owned())
            }
        }
    }
}
