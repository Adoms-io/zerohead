//! Runs one agent process: reads its output into `RunEvent`s and makes sure the stream ends with
//! `Finished`, whether the process exits, is cancelled or times out.

use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::mpsc::{self, Sender};
use tokio::task::JoinHandle;

use crate::mcp_file::PrivateFile;
use crate::platform::{self, Child};
use crate::redact::{self, redact};
use crate::{CancelHandle, RunEvent, RunHandle, RunOutcome, RunnerError};

/// How long to keep reading output after the process is gone. Only matters when something that
/// escaped the kill still holds the pipes open.
const DRAIN: Duration = Duration::from_secs(2);

/// After a cancel or timeout, give the process this long to exit. Then the run ends anyway.
const REAP_DEADLINE: Duration = Duration::from_secs(10);

/// One stdout or stderr line. Longer input is discarded, not stored.
pub(crate) const LINE_CAP: usize = 64 * 1024;

const MARKER: &str = "…[truncated]";
const STORE_LIMIT: usize = LINE_CAP - MARKER.len();

/// The stderr text kept for `Finished.error`. The last lines, not one unbounded line.
const STDERR_TAIL: usize = 4 * 1024;

const _: () = assert!(MARKER.len() < LINE_CAP);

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
    secrets: Vec<String>,
    cleanup: Option<PrivateFile>,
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
        secrets,
        cleanup,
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

#[allow(clippy::too_many_arguments)]
async fn supervise<P: StreamParser + Default>(
    child: Child,
    events: Sender<RunEvent>,
    cancel: CancelHandle,
    timeout: Duration,
    parser: P,
    prompt: String,
    secrets: Vec<String>,
    cleanup: Option<PrivateFile>,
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
    let stdout = tokio::spawn(read_stdout(stdout, events.clone(), parser, secrets.clone()));
    let stderr = tree.child.stderr().take();
    let stderr = tokio::spawn(read_stderr(stderr, events.clone(), secrets.clone()));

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
        // `platform::wait` can block in a worker until the whole process group is reaped.
        // Dropping it at the deadline releases this task. The worker unblocks once the kill
        // lands; if the process cannot be reaped, that worker stays blocked and the run does not.
        let _ = reap_or_give_up(&mut tree.child, REAP_DEADLINE).await;
    }
    let _ = tokio::time::timeout(DRAIN, writer).await;
    let parser = drain(stdout).await.unwrap_or_default();
    let stderr_tail = drain(stderr).await.flatten();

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
                    Some(failure_text(&parser, &status, stderr_tail)),
                )
            }
        }
    };
    let mut finished = RunEvent::Finished {
        outcome,
        exit_code,
        result_text: parser.result_text().map(|text| redact(&text, &secrets)),
        error: error.map(|text| redact(&text, &secrets)),
    };
    redact_event(&mut finished, &secrets);
    // Gone before any listener can observe `Finished`, so a test that waits for the event
    // cannot race the removal.
    drop(cleanup);
    let _ = events.send(finished).await;
}

/// `true` when the process exited within `deadline`.
pub(crate) async fn reap_or_give_up(child: &mut Child, deadline: Duration) -> bool {
    matches!(
        tokio::time::timeout(deadline, platform::wait(child)).await,
        Ok(Ok(_))
    )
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
    stderr_tail: Option<String>,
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
    match stderr_tail {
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
    secrets: Vec<String>,
) -> P {
    let Some(stdout) = stdout else {
        return parser;
    };
    let mut lines = Lines::new(stdout);
    while let Some(raw) = lines.next().await {
        let line = finish_line(raw, &secrets);
        for mut event in parser.on_line(&line) {
            redact_event(&mut event, &secrets);
            let _ = events.send(event).await;
        }
    }
    parser
}

/// Forwards stderr and returns its last lines, which usually say why a run failed.
async fn read_stderr(
    stderr: Option<impl AsyncRead + Unpin>,
    events: Sender<RunEvent>,
    secrets: Vec<String>,
) -> Option<String> {
    let mut lines = Lines::new(stderr?);
    let mut tail = String::new();
    while let Some(raw) = lines.next().await {
        let line = finish_line(raw, &secrets);
        if ignored_stderr(&line) {
            continue;
        }
        if !line.trim().is_empty() {
            push_tail(&mut tail, &line);
        }
        let _ = events.send(RunEvent::Stderr { line: line.clone() }).await;
    }
    if tail.is_empty() { None } else { Some(tail) }
}

/// Codex prints this on every run once stdin is closed, including successful ones.
fn ignored_stderr(line: &str) -> bool {
    line.trim() == "Reading additional input from stdin..."
}

fn finish_line(raw: RawLine, secrets: &[String]) -> String {
    let mut text = raw.text;
    if raw.truncated {
        truncate_to(&mut text, STORE_LIMIT);
        redact::strip_partial_secret(&mut text, secrets);
    }
    let mut text = redact(&text, secrets);
    if raw.truncated || text.len() > LINE_CAP {
        truncate_to(&mut text, STORE_LIMIT);
        redact::strip_partial_secret(&mut text, secrets);
        text.push_str(MARKER);
    }
    text
}

fn truncate_to(text: &mut String, max: usize) {
    if text.len() <= max {
        return;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
}

fn push_tail(tail: &mut String, line: &str) {
    if !tail.is_empty() {
        tail.push('\n');
    }
    tail.push_str(line);
    if tail.len() <= STDERR_TAIL {
        return;
    }
    let mut start = tail.len() - STDERR_TAIL;
    while !tail.is_char_boundary(start) {
        start += 1;
    }
    if let Some(offset) = tail[start..].find('\n') {
        start += offset + 1;
    }
    tail.replace_range(..start, "");
}

fn redact_event(event: &mut RunEvent, secrets: &[String]) {
    match event {
        RunEvent::Session { id } => *id = redact(id, secrets),
        RunEvent::Text { text } => *text = redact(text, secrets),
        RunEvent::ToolCall { name, summary } => {
            *name = redact(name, secrets);
            *summary = redact(summary, secrets);
        }
        RunEvent::ToolResult { name, summary, .. } => {
            *name = redact(name, secrets);
            *summary = redact(summary, secrets);
        }
        RunEvent::UsageWindow { label, .. } => *label = redact(label, secrets),
        RunEvent::Stderr { line } => *line = redact(line, secrets),
        RunEvent::Finished {
            result_text, error, ..
        } => {
            if let Some(text) = result_text {
                *text = redact(text, secrets);
            }
            if let Some(text) = error {
                *text = redact(text, secrets);
            }
        }
        RunEvent::Started { .. } | RunEvent::Usage { .. } => {}
    }
}

struct RawLine {
    text: String,
    truncated: bool,
}

/// Lines of a pipe. Bytes that are not UTF-8 are replaced rather than ending the stream.
/// At most [`STORE_LIMIT`] bytes of a line are kept; the rest is discarded until the newline.
struct Lines<R> {
    reader: BufReader<R>,
}

impl<R: AsyncRead + Unpin> Lines<R> {
    fn new(reader: R) -> Self {
        Self {
            reader: BufReader::new(reader),
        }
    }

    async fn next(&mut self) -> Option<RawLine> {
        let mut kept = Vec::new();
        let mut truncated = false;
        let mut saw = false;
        loop {
            let step = {
                let buf = match self.reader.fill_buf().await {
                    Ok(buf) => buf,
                    Err(_) => {
                        if saw {
                            break;
                        }
                        return None;
                    }
                };
                if buf.is_empty() {
                    if saw {
                        break;
                    }
                    return None;
                }
                if let Some(pos) = buf.iter().position(|byte| *byte == b'\n') {
                    let room = STORE_LIMIT.saturating_sub(kept.len());
                    let take = if truncated { 0 } else { pos.min(room) };
                    let truncated_now = !truncated && pos > room;
                    Step {
                        take: buf[..take].to_vec(),
                        consume: pos + 1,
                        truncated_now,
                        done: true,
                    }
                } else {
                    let len = buf.len();
                    let room = STORE_LIMIT.saturating_sub(kept.len());
                    let take = if truncated { 0 } else { len.min(room) };
                    let truncated_now = !truncated && len > room;
                    Step {
                        take: buf[..take].to_vec(),
                        consume: len,
                        truncated_now,
                        done: false,
                    }
                }
            };
            kept.extend_from_slice(&step.take);
            self.reader.consume(step.consume);
            truncated |= step.truncated_now;
            saw = true;
            if step.done {
                break;
            }
        }
        let mut text = String::from_utf8_lossy(&kept).into_owned();
        if text.ends_with('\r') {
            text.pop();
        }
        Some(RawLine { text, truncated })
    }
}

struct Step {
    take: Vec<u8>,
    consume: usize,
    truncated_now: bool,
    done: bool,
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use tokio::io::AsyncWriteExt;

    use super::*;

    async fn collect(bytes: &[u8]) -> Vec<String> {
        let mut lines = Lines::new(std::io::Cursor::new(bytes.to_vec()));
        let mut out = Vec::new();
        while let Some(raw) = lines.next().await {
            out.push(finish_line(raw, &[]));
        }
        out
    }

    #[tokio::test]
    async fn a_partial_line_and_invalid_utf8_are_kept() {
        let mut bytes = b"ok\npre".to_vec();
        bytes.push(0xff);
        bytes.extend(b"post\nno-newline");
        let lines = collect(&bytes).await;
        assert_eq!(lines[0], "ok");
        assert_eq!(lines[1], "pre\u{FFFD}post");
        assert_eq!(lines[2], "no-newline");
    }

    #[tokio::test]
    async fn a_line_over_the_cap_is_cut_and_the_rest_is_not_stored() {
        let mut bytes = vec![b'a'; 200_000];
        bytes.push(b'\n');
        bytes.extend(b"after\n");
        let lines = collect(&bytes).await;
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with(MARKER), "{}", lines[0].len());
        assert!(lines[0].len() <= LINE_CAP);
        assert_eq!(lines[1], "after");
        assert!(!lines[0].contains(&"a".repeat(STORE_LIMIT + 1)));
    }

    #[tokio::test]
    async fn a_secret_cut_by_the_cap_is_not_kept() {
        let secret = "sekret-token-should-not-leak";
        let mut bytes = vec![b'b'; STORE_LIMIT - 6];
        bytes.extend(secret.as_bytes());
        bytes.push(b'\n');
        let mut lines = Lines::new(std::io::Cursor::new(bytes));
        let raw = lines.next().await.unwrap();
        assert!(raw.truncated);
        let line = finish_line(raw, &[secret.to_owned()]);
        assert!(!line.contains("sekret"));
        assert!(line.ends_with(MARKER));
        assert!(line.len() <= LINE_CAP);
    }

    #[test]
    fn stderr_tail_keeps_the_last_4kib() {
        let mut tail = String::new();
        for index in 0..200 {
            push_tail(&mut tail, &format!("line-{index}-{}", "x".repeat(80)));
        }
        assert!(tail.len() <= STDERR_TAIL, "{}", tail.len());
        assert!(tail.contains("line-199-"));
        assert!(!tail.contains("line-0-"));
    }

    #[tokio::test]
    async fn a_process_that_does_not_exit_is_released_at_the_deadline() {
        let mut command = if cfg!(windows) {
            let mut command = tokio::process::Command::new("ping");
            command.args(["-n", "30", "127.0.0.1"]);
            command
        } else {
            let mut command = tokio::process::Command::new("sleep");
            command.arg("30");
            command
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = platform::spawn(command).unwrap();
        let started = Instant::now();
        let exited = reap_or_give_up(&mut child, Duration::from_millis(200)).await;
        assert!(!exited);
        assert!(started.elapsed() < Duration::from_secs(2));
        platform::kill_tree(&mut child);
        let reaped = tokio::time::timeout(Duration::from_secs(5), platform::wait(&mut child)).await;
        assert!(
            reaped.is_ok(),
            "the process was not reaped after it was killed"
        );
    }

    #[tokio::test]
    async fn finish_line_redacts_before_the_marker() {
        let (client, mut server) = tokio::io::duplex(64);
        let mut lines = Lines::new(client);
        let write = tokio::spawn(async move {
            let _ = server.write_all(b"token-value and more\n").await;
        });
        let raw = lines.next().await.unwrap();
        let line = finish_line(raw, &["token-value".into()]);
        assert_eq!(line, "[redacted] and more");
        let _ = write.await;
    }
}
