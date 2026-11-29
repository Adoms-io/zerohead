//! A server that talks for ever costs time, not memory. This runs alone in its own process
//! so that nothing else moves the process's memory while it is measured.

mod standin;

use std::time::Duration;

use serde_json::json;
use standin::{Era, Standin};
use tokio_util::sync::CancellationToken;
use zerohead_connectors::{
    Access, ApprovalRule, AuthScheme, CallRequest, Connector, ConnectorConfig, FailureKind,
    Gateway, Grant, GrantScope, Limits,
};

/// The process's resident memory in bytes, where the system says.
#[cfg(target_os = "linux")]
fn resident() -> Option<usize> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: usize = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}

#[cfg(not(target_os = "linux"))]
fn resident() -> Option<usize> {
    None
}

#[tokio::test]
async fn an_endless_stream_is_ended_by_the_time_limit_without_growing_memory() {
    let server = Standin::start(Era::Modern).await;
    server.trick(|tricks| tricks.fast_flood = true);
    let connector = Connector::new(
        ConnectorConfig {
            id: "id-s".to_owned(),
            slug: "s".to_owned(),
            name: "Stand-in".to_owned(),
            url: server.url.clone(),
            auth: AuthScheme::None,
            headers: Default::default(),
            enabled: true,
            approval: ApprovalRule::Never,
        },
        None,
    )
    .unwrap();
    let access = Access::new(
        vec![connector],
        vec![Grant {
            agent_id: "agent-1".to_owned(),
            connector_id: "id-s".to_owned(),
            scope: GrantScope::Connector,
        }],
    )
    .unwrap();
    let gateway = Gateway::new(Limits {
        call_timeout: Duration::from_millis(1500),
        ..Limits::default()
    })
    .unwrap();
    let token = CancellationToken::new();
    let call = || {
        gateway.call(
            &access,
            CallRequest {
                agent_id: "agent-1".to_owned(),
                tool: "x_s_flood".to_owned(),
                arguments: json!({}),
            },
            &token,
        )
    };
    // One run to warm up, so what is measured is growth and not first use.
    call().await;
    let before = resident();
    let sent_before = server.flooded();
    let report = call().await;
    let sent = server.flooded() - sent_before;
    let after = resident();

    match report.outcome {
        zerohead_connectors::CallOutcome::Failed(failure) => {
            assert_eq!(failure.kind, FailureKind::TimedOut)
        }
        other => panic!("expected a time-out, got {other:?}"),
    }
    // A great deal was sent, and a small part of it is still held.
    assert!(sent > 16 * 1024 * 1024, "only {sent} bytes were sent");
    if let (Some(before), Some(after)) = (before, after) {
        let grown = after.saturating_sub(before);
        assert!(
            grown < sent / 8,
            "memory grew by {grown} bytes while {sent} were sent"
        );
        assert!(grown < 32 * 1024 * 1024, "memory grew by {grown} bytes");
    }
}
