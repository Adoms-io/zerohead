//! Dedicated MCP-only HTTP listener for containerized / sandboxed runs (`plan/34` §4.3).
//!
//! Serves **only** `POST /mcp` with the existing per-run 256-bit bearer token (`ActiveRun.token`).
//! Never serves `/`, `/ws`, `/api`, or pairing routes, and never binds `0.0.0.0` or `::`.

use std::net::{IpAddr, SocketAddr};

use axum::Router;
use axum::routing::post;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::{AppState, ServerError};

/// Running MCP-only bridge listener. Stops cleanly when [`McpBridge::stop`] is called or dropped.
pub struct McpBridge {
    addr: SocketAddr,
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl McpBridge {
    /// Starts an ephemeral MCP-only listener on `bind_ip:0`.
    /// Refuses unspecified addresses (`0.0.0.0` / `::`) to prevent LAN exposure.
    pub(crate) async fn start(bind_ip: IpAddr, state: AppState) -> Result<Self, ServerError> {
        if bind_ip.is_unspecified() {
            return Err(ServerError::Bind {
                address: SocketAddr::new(bind_ip, 0),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "MCP bridge must bind to loopback or the Docker bridge IP, never 0.0.0.0 or ::",
                ),
            });
        }
        let target = SocketAddr::new(bind_ip, 0);
        let listener = TcpListener::bind(target)
            .await
            .map_err(|source| ServerError::Bind {
                address: target,
                source,
            })?;
        let addr = listener.local_addr().map_err(|source| ServerError::Bind {
            address: target,
            source,
        })?;

        let router = Router::new()
            .route("/mcp", post(crate::mcp::handle))
            .with_state(state);

        let stop = CancellationToken::new();
        let stop_child = stop.clone();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    stop_child.cancelled().await;
                })
                .await;
        });

        Ok(Self {
            addr,
            stop,
            task: Some(task),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn mcp_url(&self, host_override: Option<&str>) -> String {
        match host_override {
            Some(host) => format!("http://{host}:{}/mcp", self.addr.port()),
            None => format!("http://{}/mcp", self.addr),
        }
    }

    pub async fn stop(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for McpBridge {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
