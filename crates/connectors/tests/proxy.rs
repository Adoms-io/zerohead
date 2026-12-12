//! A proxy named in the environment is never used: it would see every credential. This runs
//! alone in its own process because it sets environment variables.

mod standin;

use std::net::SocketAddr;
use std::time::Duration;

use serde_json::json;
use standin::{Era, Standin};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use zerohead_connectors::{
    Access, ApprovalRule, AuthScheme, CallOutcome, CallRequest, Connector, ConnectorConfig,
    Gateway, Grant, GrantScope, Limits, Secret,
};

#[tokio::test]
#[allow(unsafe_code)] // Setting the environment is unsafe while other threads might read it.
async fn the_environments_proxy_is_never_used() {
    // A listener standing in for the proxy. Anything that connects to it is counted.
    let proxy = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .unwrap();
    let proxy_address = proxy.local_addr().unwrap();
    let connections = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = connections.clone();
    let task = tokio::spawn(async move {
        while let Ok((socket, _)) = proxy.accept().await {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(socket);
        }
    });
    let url = format!("http://{proxy_address}");
    // SAFETY: this test is the only one in its process, and nothing else is running yet
    // that could read the environment.
    unsafe {
        for name in [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
        ] {
            std::env::set_var(name, &url);
        }
        std::env::remove_var("NO_PROXY");
        std::env::remove_var("no_proxy");
    }

    let server = Standin::start(Era::Modern).await;
    let connector = Connector::new(
        ConnectorConfig {
            id: "id-s".to_owned(),
            slug: "s".to_owned(),
            name: "Stand-in".to_owned(),
            url: server.url.clone(),
            auth: AuthScheme::Bearer,
            headers: Default::default(),
            enabled: true,
            approval: ApprovalRule::Never,
            disabled_tools: Default::default(),
        },
        Some(Secret::new("zh-canary-9f8e7d6c5b4a39281706f5e4d3c2b1a0")),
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
    let gateway = Gateway::new(Limits::default()).unwrap();
    let report = gateway
        .call(
            &access,
            CallRequest {
                agent_id: "agent-1".to_owned(),
                tool: "x_s_echo".to_owned(),
                arguments: json!({}),
            },
            &CancellationToken::new(),
        )
        .await;
    // The call went straight to the server, and the proxy heard nothing.
    assert!(
        matches!(report.outcome, CallOutcome::Completed(_)),
        "{report:?}"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(connections.load(std::sync::atomic::Ordering::SeqCst), 0);
    task.abort();
}
