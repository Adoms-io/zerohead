//! No log line may carry the credential, at any level, from this crate or from what it is
//! built on. This runs alone in its own process so it can capture every log line there is.

mod standin;

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::json;
use standin::{Era, Standin};
use tokio_util::sync::CancellationToken;
use tracing_subscriber::fmt::MakeWriter;
use zerohead_connectors::{
    Access, ApprovalRule, AuthScheme, CallRequest, Connector, ConnectorConfig, Gateway, Grant,
    GrantScope, Limits, Secret,
};

const CANARY: &str = "zh-canary-9f8e7d6c5b4a39281706f5e4d3c2b1a0";

/// Everything logged, from `tracing` and from the `log` crate.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Captured {
    type Writer = Captured;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

impl log::Log for Captured {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let line = format!(
            "{} {}: {}\n",
            record.level(),
            record.target(),
            record.args()
        );
        self.0.lock().unwrap().extend_from_slice(line.as_bytes());
    }

    fn flush(&self) {}
}

fn connector(slug: &str, url: &str, auth: AuthScheme) -> Connector {
    let config = ConnectorConfig {
        id: slug.to_owned(),
        slug: slug.to_owned(),
        name: slug.to_owned(),
        url: url.to_owned(),
        auth,
        headers: BTreeMap::new(),
        enabled: true,
        approval: ApprovalRule::Never,
        disabled_tools: Default::default(),
    };
    Connector::new(config, Some(Secret::new(CANARY))).unwrap()
}

#[tokio::test]
async fn nothing_logged_at_any_level_carries_the_credential() {
    let captured = Captured::default();
    log::set_boxed_logger(Box::new(captured.clone())).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(captured.clone())
        .finish();
    // For every thread of this process that has not chosen otherwise.
    tracing::subscriber::set_global_default(subscriber).unwrap();
    tracing::info!("the capture works for tracing");
    log::info!("the capture works for log");

    let modern = Standin::start(Era::Modern).await;
    let legacy = Standin::start(Era::Legacy).await;
    let refusing = Standin::start(Era::Modern).await;
    refusing.trick(|tricks| tricks.require_authorization = Some("Bearer another".to_owned()));
    let header = AuthScheme::Header {
        name: "X-Api-Key".to_owned(),
    };
    let access = Access::new(
        vec![
            connector("modern", &modern.url, AuthScheme::Bearer),
            connector("legacy", &legacy.url, header),
            connector("refusing", &refusing.url, AuthScheme::Bearer),
        ],
        ["modern", "legacy", "refusing"]
            .into_iter()
            .map(|id| Grant {
                agent_id: "agent".to_owned(),
                connector_id: id.to_owned(),
                scope: GrantScope::Connector,
            })
            .collect(),
    )
    .unwrap();
    let gateway = Gateway::new(Limits::default()).unwrap();
    let token = CancellationToken::new();

    gateway.tools_for(&access, "agent", &token).await;
    for tool in [
        "x_modern_headers",
        "x_modern_rpc_error",
        "x_modern_tool_error",
        "x_modern_garbage",
        "x_modern_die",
        "x_legacy_headers",
        "x_legacy_rpc_error",
        "x_refusing_echo",
    ] {
        let request = CallRequest {
            agent_id: "agent".to_owned(),
            tool: tool.to_owned(),
            arguments: json!({}),
        };
        gateway.call(&access, request, &token).await;
    }

    let logged = String::from_utf8_lossy(&captured.0.lock().unwrap()).into_owned();
    assert!(logged.contains("the capture works for tracing"), "{logged}");
    assert!(logged.contains("the capture works for log"), "{logged}");
    for window in CANARY.as_bytes().windows(8) {
        let piece = std::str::from_utf8(window).unwrap();
        if let Some(at) = logged.find(piece) {
            let from = logged[..at].rfind('\n').map_or(0, |start| start + 1);
            let line: String = logged[from..].chars().take(400).collect();
            panic!("a log line carries `{piece}` of the credential: {line}");
        }
    }
}
