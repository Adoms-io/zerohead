//! Runs the real `zerohead` binary.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use zerohead_store::Store;

/// No test should ever wait longer than this for anything.
const PATIENCE: Duration = Duration::from_secs(30);

fn zerohead(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zerohead"));
    command.arg("--home").arg(home).args(args);
    // The tests must not pick up settings from the machine they run on.
    for name in [
        "ZEROHEAD_HOME",
        "ZEROHEAD_BIND",
        "ZEROHEAD_PORT",
        "ZEROHEAD_TICK_MS",
        "ZEROHEAD_MAX_RUNS",
        "ZEROHEAD_RUNS_PER_HOUR",
        "ZEROHEAD_RUN_TIMEOUT_S",
        "ZEROHEAD_ALLOWED_HOSTS",
        "ZEROHEAD_WEB_DIR",
        "ZEROHEAD_SERVICE_NAME",
        "ZEROHEAD_SERVICE_RUNTIME",
    ] {
        command.env_remove(name);
    }
    command
}

fn run(home: &Path, args: &[&str]) -> String {
    let Output {
        status,
        stdout,
        stderr,
    } = zerohead(home, args).output().unwrap();
    let (stdout, stderr) = (
        String::from_utf8_lossy(&stdout),
        String::from_utf8_lossy(&stderr),
    );
    assert!(
        status.success(),
        "zerohead {args:?} failed:\n{stdout}\n{stderr}"
    );
    stdout.into_owned()
}

/// The pairing code in a line like `Pairing code: K7QF-2MXW (works once, for 10 minutes)`.
fn pairing_code(output: &str) -> &str {
    let line = output
        .lines()
        .find(|line| line.starts_with("Pairing code: "))
        .expect("a pairing code line");
    line["Pairing code: ".len()..].split(' ').next().unwrap()
}

/// Kills the server process when the test ends, however it ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn pair_prints_a_code_that_works_once_and_the_pairing_url() {
    let home = tempfile::tempdir().unwrap();
    let output = run(home.path(), &["--port", "5151", "pair"]);
    let code = pairing_code(&output);
    assert!(
        output.contains(&format!("http://localhost:5151/pair#code={code}")),
        "{output}"
    );
    assert!(output.contains("10 minutes"), "{output}");

    let store = Store::open(home.path()).unwrap();
    assert!(store.redeem_pairing_code(code).unwrap());
    assert!(!store.redeem_pairing_code(code).unwrap());
}

#[test]
fn status_reports_a_stopped_server_without_creating_data() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("never-used");
    // Port 9 (discard) has no zerohead behind it.
    let output = run(&data, &["--port", "9", "status"]);
    assert!(
        output.contains("Server: not running at http://127.0.0.1:9"),
        "{output}"
    );
    assert!(output.contains("No data yet"), "{output}");
    assert!(!data.exists(), "status must not create the data directory");
}

#[test]
fn serve_starts_prints_a_first_pairing_code_and_answers_status() {
    let home = tempfile::tempdir().unwrap();
    let mut command = zerohead(home.path(), &["--port", "0", "serve", "--tick-ms", "50"]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.current_dir(home.path());
    let mut server = Running(command.spawn().unwrap());

    // Read the server's first lines on a thread, so a silent server fails the test in time.
    let stdout = BufReader::new(server.0.stdout.take().unwrap());
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in stdout.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut output = String::new();
    while !output.contains("/pair#code=") {
        let line = lines
            .recv_timeout(PATIENCE)
            .expect("the server did not finish starting");
        output.push_str(&line);
        output.push('\n');
    }
    let listening = output
        .lines()
        .find(|line| line.starts_with("zerohead is listening on "))
        .unwrap();
    let port = listening.rsplit(':').next().unwrap();
    assert_ne!(
        port, "0",
        "port 0 means a free port, and the real one is printed"
    );
    let code = pairing_code(&output);
    assert!(
        output.contains(&format!("http://localhost:{port}/pair#code={code}")),
        "{output}"
    );

    // The running server answers `status`, and the first-start code is in its database.
    let status = run(home.path(), &["--port", port, "status"]);
    assert!(
        status.contains(&format!("Server: running at http://127.0.0.1:{port}")),
        "{status}"
    );
    assert!(status.contains("\"ok\":true"), "{status}");
    assert!(
        status.contains("Companies: 0") && status.contains("Paired devices: 0"),
        "{status}"
    );
    assert!(
        Store::open(home.path())
            .unwrap()
            .redeem_pairing_code(code)
            .unwrap()
    );
}

#[test]
fn serve_warns_when_bound_beyond_loopback() {
    let home = tempfile::tempdir().unwrap();
    let mut command = zerohead(
        home.path(),
        &[
            "--bind",
            "0.0.0.0",
            "--port",
            "0",
            "serve",
            "--tick-ms",
            "50",
        ],
    );
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    command.current_dir(home.path());
    let mut server = Running(command.spawn().unwrap());

    let stderr = BufReader::new(server.0.stderr.take().unwrap());
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in stderr.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let warning = loop {
        let line = lines
            .recv_timeout(PATIENCE)
            .expect("serve did not warn about the network bind");
        if line.contains("WARNING: zerohead is reachable from the network") {
            break line;
        }
    };
    assert!(warning.contains("ZEROHEAD_ALLOWED_HOSTS"), "{warning}");
}

#[test]
fn serve_reads_run_limits_from_environment() {
    for (variable, option) in [
        ("ZEROHEAD_RUNS_PER_HOUR", "--runs-per-hour"),
        ("ZEROHEAD_RUN_TIMEOUT_S", "--run-timeout-s"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let output = zerohead(home.path(), &["--bind", "192.0.2.123", "serve"])
            .env(variable, "not-a-number")
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("invalid value") && stderr.contains(option),
            "{variable} was not parsed as {option}: {stderr}"
        );
    }
}

#[cfg(unix)]
#[test]
fn serve_shuts_down_cleanly_on_sigterm() {
    let home = tempfile::tempdir().unwrap();
    let mut command = zerohead(home.path(), &["--port", "0", "serve", "--tick-ms", "50"]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.current_dir(home.path());
    let mut server = Running(command.spawn().unwrap());

    let stdout = BufReader::new(server.0.stdout.take().unwrap());
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in stdout.lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut output = String::new();
    while !output.contains("/pair#code=") {
        output.push_str(&lines.recv_timeout(PATIENCE).expect("server did not start"));
    }
    let signal = Command::new("kill")
        .arg("-TERM")
        .arg(server.0.id().to_string())
        .status()
        .unwrap();
    assert!(signal.success());
    let deadline = std::time::Instant::now() + PATIENCE;
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success(), "graceful shutdown exited with {status}");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "SIGTERM did not stop serve"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn version_prints_the_version() {
    let home = tempfile::tempdir().unwrap();
    let output = run(home.path(), &["--version"]);
    assert_eq!(
        output.trim(),
        format!("zerohead {}", env!("CARGO_PKG_VERSION"))
    );
}

/// `zerohead harness ...` with a home folder and `PATH` of its own, so nothing real is seen.
fn harness(home: &Path, user_home: &Path, args: &[&str]) -> Output {
    zerohead(home, &[&["harness"], args].concat())
        .env("HOME", user_home)
        .env("USERPROFILE", user_home)
        .env("PATH", "")
        // A workspace test build turns the runner's guard on, which takes this program's own
        // HOME for the real one. It is a temporary folder here, so the guard may stand down.
        .env("ZEROHEAD_REAL_AGENTS", "1")
        .output()
        .unwrap()
}

fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn harness_connect_and_disconnect_work_without_a_server() {
    let dir = tempfile::tempdir().unwrap();
    let (home, user) = (dir.path().join("data"), dir.path().join("user"));
    std::fs::create_dir_all(&user).unwrap();
    let fake = zerohead_fake_agent::binary_path();
    let fake = fake.to_str().unwrap();

    let all = harness(&home, &user, &["status"]);
    assert!(all.status.success(), "{}", said(&all));
    let all = said(&all);
    for label in ["Claude Code", "Codex", "Cursor", "OpenCode", "Pi"] {
        assert!(all.contains(label), "{label} missing:\n{all}");
    }
    assert!(!all.contains("is connected"), "{all}");
    assert!(all.contains("not installed"), "{all}");

    let missing = harness(&home, &user, &["connect", "claude"]);
    assert!(!missing.status.success());
    assert!(
        said(&missing).contains("was not found"),
        "{}",
        said(&missing)
    );
    let not_a_tool = harness(&home, &user, &["connect", "http"]);
    assert!(!not_a_tool.status.success());
    assert!(said(&not_a_tool).contains("not an agent tool"));

    let connected = harness(&home, &user, &["connect", "claude_code", "--path", fake]);
    assert!(connected.status.success(), "{}", said(&connected));
    let connected = said(&connected);
    assert!(connected.contains("fake-agent 1.0.0"), "{connected}");
    assert!(
        connected.contains("Claude Code is connected"),
        "{connected}"
    );
    assert!(
        Store::open(&home)
            .unwrap()
            .harness_connection(zerohead_core::AdapterKind::ClaudeCode)
            .unwrap()
            .is_some()
    );
    let one = said(&harness(&home, &user, &["status", "claude"]));
    assert!(one.contains("connected") && one.contains(fake), "{one}");

    let gone = harness(&home, &user, &["disconnect", "claude"]);
    assert!(gone.status.success(), "{}", said(&gone));
    assert!(said(&gone).contains("start no new run"));
    assert!(
        Store::open(&home)
            .unwrap()
            .harness_connection(zerohead_core::AdapterKind::ClaudeCode)
            .unwrap()
            .is_none()
    );
}

#[test]
fn harness_connect_adds_cursors_entry_under_the_users_home_and_disconnect_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    let (home, user) = (dir.path().join("data"), dir.path().join("user"));
    std::fs::create_dir_all(&user).unwrap();
    let fake = zerohead_fake_agent::binary_path();
    let fake = fake.to_str().unwrap();
    let settings = user.join(".cursor/mcp.json");

    let connected = harness(&home, &user, &["connect", "cursor", "--path", fake]);
    assert!(connected.status.success(), "{}", said(&connected));
    assert!(said(&connected).contains("mcp.json"));
    let text = std::fs::read_to_string(&settings).unwrap();
    assert!(text.contains("${env:ZEROHEAD_MCP_TOKEN}"), "{text}");
    let gone = harness(&home, &user, &["disconnect", "cursor"]);
    assert!(gone.status.success(), "{}", said(&gone));
    let text = std::fs::read_to_string(&settings).unwrap();
    assert!(!text.contains("zerohead"), "{text}");
}

#[test]
fn tui_reports_missing_data_without_creating_data_directory() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("never-used");
    let output = zerohead(&data, &["--port", "9", "tui"]).output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no zerohead data found"),
        "expected missing data message, got: {stderr}"
    );
    assert!(
        !data.exists(),
        "tui must not create the data directory when no install exists"
    );
}
