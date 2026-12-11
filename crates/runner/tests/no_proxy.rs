//! Every command-line agent the adapters start is told never to proxy loopback, because it
//! calls zerohead's `/mcp` on loopback with the run's token. The environment this reads is the
//! server's own, so the checks run in a child copy of this test binary that has proxy settings.

use std::time::Duration;

use serde_json::{Value, json};
use zerohead_runner::{AdapterKind, McpEndpoint, RunEvent, RunSpec, adapter};

const CHILD: &str = "ZEROHEAD_NO_PROXY_TEST_CHILD";
const ADAPTERS: [AdapterKind; 7] = [
    AdapterKind::ClaudeCode,
    AdapterKind::Codex,
    AdapterKind::Opencode,
    AdapterKind::Cursor,
    AdapterKind::Pi,
    AdapterKind::Antigravity,
    AdapterKind::Process,
];

#[test]
fn agents_never_send_loopback_through_the_servers_proxy() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "no_proxy_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .env("HTTP_PROXY", "http://proxy.invalid:3128")
        .env("HTTPS_PROXY", "http://proxy.invalid:3128")
        .env("ALL_PROXY", "http://proxy.invalid:3128")
        .env("NO_PROXY", "corp.example,10.0.0.0/8")
        .env("no_proxy", "corp.example,localhost,intranet.example")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[tokio::test]
async fn no_proxy_child() {
    if std::env::var(CHILD).is_err() {
        return;
    }
    for kind in ADAPTERS {
        let report = run_and_report(kind, json!({})).await;
        // The agent still sees the proxy the owner configured for its other traffic.
        assert_eq!(
            report["http_proxy"], "http://proxy.invalid:3128",
            "{kind:?}"
        );
        // On Windows a variable's name ignores case, so `NO_PROXY` and `no_proxy` are one
        // variable and the server sees only the value set last. Elsewhere the two are merged.
        let expected = if cfg!(windows) {
            "corp.example,localhost,intranet.example,127.0.0.1,::1"
        } else {
            "corp.example,10.0.0.0/8,localhost,intranet.example,127.0.0.1,::1"
        };
        assert_eq!(report["no_proxy"], expected, "{kind:?}");
        assert_eq!(report["no_proxy_lower"], expected, "{kind:?}");
    }
    // An `env` setting of the agent is applied after this, so the owner can replace it.
    let report = run_and_report(
        AdapterKind::ClaudeCode,
        json!({"NO_PROXY": "only.example", "no_proxy": "only.example"}),
    )
    .await;
    assert_eq!(report["no_proxy"], "only.example");
    assert_eq!(report["no_proxy_lower"], "only.example");
}

async fn run_and_report(kind: AdapterKind, owner_env: Value) -> Value {
    let report =
        std::env::temp_dir().join(format!("zerohead-noproxy-{}-{kind:?}", std::process::id()));
    let _ = std::fs::remove_file(&report);
    // The Cursor adapter adds its entry to the settings under the home folder: never the real one.
    let home = tempfile::tempdir().unwrap();
    let mut env = json!({
        "ZEROHEAD_FAKE_SCENARIO": "text_only",
        "ZEROHEAD_FAKE_REPORT": report,
        "HOME": home.path(),
        "USERPROFILE": home.path(),
    });
    for (name, value) in owner_env.as_object().unwrap() {
        env[name] = value.clone();
    }
    let spec = RunSpec {
        run_id: "run-no-proxy".into(),
        agent_id: "agent-1".into(),
        task_id: None,
        adapter: kind,
        config: json!({"command": zerohead_fake_agent::binary_path(), "env": env}),
        // A temporary folder: from inside a checkout under the real home folder, the project-file
        // check would find the owner's own `~/.cursor/mcp.json` above it.
        cwd: home.path().to_path_buf(),
        prompt: "Say hello".into(),
        system_append: None,
        mcp: Some(McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            token: "sekret-token-should-not-leak".into(),
        }),
        env: Vec::new(),
        resume_session: None,
        timeout: Duration::from_secs(30),
    };
    let mut run = adapter(kind).unwrap().start(spec).await.unwrap();
    while let Some(event) = tokio::time::timeout(Duration::from_secs(30), run.events.recv())
        .await
        .expect("the run went quiet")
    {
        if matches!(event, RunEvent::Finished { .. }) {
            break;
        }
    }
    let text = std::fs::read_to_string(&report).expect("the fake agent wrote a report");
    let _ = std::fs::remove_file(&report);
    serde_json::from_str(&text).unwrap()
}
