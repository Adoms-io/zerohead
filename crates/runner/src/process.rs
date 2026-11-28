//! Runs one agent process: reads its output into `RunEvent`s and makes sure the stream ends with
//! `Finished`, whether the process exits, is cancelled or times out.

use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::mpsc::{self, Sender};
use tokio::task::JoinHandle;

use crate::platform::{self, Child};
use crate::{CancelHandle, RunEvent, RunHandle, RunOutcome, RunnerError};

/// How long to keep reading output after the process is gone. Only matters when something that
/// escaped the kill still holds the pipes open.
const DRAIN: Duration = Duration::from_secs(2);

/// What an adapter's parser must tell the supervisor, besides the events in each line.
pub(crate) trait StreamParser: Send + 'static {
    fn on_line(&mut self, line: &str) -> Vec<RunEvent>;
    fn result_text(&self) -> Option<String>;
    /// Why the stream itself says the run failed. `None` when the exit code should decide.
    fn failure_message(&self) -> Option<String>;
    /// An exit code of 0 is success only when the stream reached a normal end.
    fn zero_exit_succeeds(&self) -> bool;
}

enum Ended {
    Exited(std::io::Result<ExitStatus>),
    Cancelled,
    TimedOut,
}

pub(crate) fn start<P: StreamParser + Default>(
    mut command: Command,
    prompt: String,
    timeout: Duration,
    parser: P,
) -> Result<RunHandle, RunnerError> {
    command
        .stdin(Stdio::piped())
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
    tokio::spawn(supervise(
        child,
        events,
        cancel.clone(),
        timeout,
        parser,
        prompt,
    ));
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

async fn supervise<P: StreamParser + Default>(
    child: Child,
    events: Sender<RunEvent>,
    cancel: CancelHandle,
    timeout: Duration,
    parser: P,
    prompt: String,
) {
    let mut tree = Tree {
        child,
        killed: false,
    };
    let pid = tree.child.id().unwrap_or_default();
    let _ = events.send(RunEvent::Started { pid }).await;
    let stdin = tree.child.stdin().take();
    let writer = tokio::spawn(write_prompt(stdin, prompt));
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
    let _ = tokio::time::timeout(DRAIN, writer).await;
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
            if status.success() && parser.zero_exit_succeeds() {
                (RunOutcome::Succeeded, None)
            } else {
                (
                    RunOutcome::Failed,
                    Some(failure_text(&parser, &status, last_stderr)),
                )
            }
        }
    };
    let finished = RunEvent::Finished {
        outcome,
        exit_code,
        result_text: parser.result_text(),
        error,
    };
    let _ = events.send(finished).await;
}

/// The prompt is the whole of stdin. It is written and then the pipe is closed, so a CLI that
/// reads "until EOF" cannot sit waiting, and the prompt never has to fit on the command line.
async fn write_prompt(stdin: Option<ChildStdin>, prompt: String) {
    let Some(mut stdin) = stdin else { return };
    let _ = stdin.write_all(prompt.as_bytes()).await;
    let _ = stdin.shutdown().await;
}

fn failure_text(
    parser: &impl StreamParser,
    status: &ExitStatus,
    last_stderr: Option<String>,
) -> String {
    if let Some(message) = parser.failure_message() {
        return message;
    }
    if status.success() {
        return "the agent exited before it finished".to_owned();
    }
    let exit = match status.code() {
        Some(code) => format!("exited with code {code}"),
        None => "killed by a signal".to_owned(),
    };
    match last_stderr {
        Some(line) => format!("{exit}: {line}"),
        None => exit,
    }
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

async fn read_stdout<P: StreamParser>(
    stdout: Option<impl AsyncRead + Unpin>,
    events: Sender<RunEvent>,
    mut parser: P,
) -> P {
    let Some(stdout) = stdout else { return parser };
    let mut lines = Lines::new(stdout);
    while let Some(line) = lines.next().await {
        for event in parser.on_line(&line) {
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
        if ignored_stderr(&line) {
            continue;
        }
        if !line.trim().is_empty() {
            last = Some(line.clone());
        }
        let _ = events.send(RunEvent::Stderr { line }).await;
    }
    last
}

/// Codex prints this on every run once stdin is closed, including successful ones.
fn ignored_stderr(line: &str) -> bool {
    line.trim() == "Reading additional input from stdin..."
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
