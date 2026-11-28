//! The zerohead server: the client protocol over a WebSocket at `/ws`, pairing and health over
//! plain HTTP, the agent tool endpoint at `/mcp`, and the web app at everything else.

mod http;
mod mcp;
mod rpc;
mod ws;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::{any, get, post};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use zerohead_core::DeviceId;
use zerohead_engine::{Engine, EngineConfig, EngineError};
use zerohead_store::{Store, StoreError};

/// How long a pairing code works.
pub const PAIRING_CODE_LIFETIME: Duration = Duration::from_secs(10 * 60);

pub struct Config {
    /// The data directory.
    pub home: PathBuf,
    pub bind: IpAddr,
    /// 0 picks a free port.
    pub port: u16,
    /// The built web app. A placeholder page is served when the folder does not exist.
    pub web_dir: PathBuf,
    /// Scheduler settings. `mcp_url` is filled in by the server.
    pub engine: EngineConfig,
}

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error("could not listen on {address}: {source}")]
    Bind {
        address: SocketAddr,
        source: std::io::Error,
    },
}

/// What every request handler can reach.
#[derive(Clone)]
pub(crate) struct AppState {
    pub store: Arc<Store>,
    pub engine: Engine,
    /// Devices that were just revoked, so their open connections close.
    pub revoked: broadcast::Sender<DeviceId>,
    pub shutdown: CancellationToken,
}

/// A running server.
pub struct Server {
    address: SocketAddr,
    state: AppState,
    serving: JoinHandle<()>,
}

impl Server {
    /// Opens the data directory, recovers from an unclean stop, starts the scheduler and starts
    /// listening.
    pub async fn start(config: Config) -> Result<Self, ServerError> {
        let store = Arc::new(Store::open(&config.home)?);
        let requested = SocketAddr::new(config.bind, config.port);
        let bind_error = |source| ServerError::Bind {
            address: requested,
            source,
        };
        let listener = TcpListener::bind(requested).await.map_err(bind_error)?;
        let address = listener.local_addr().map_err(bind_error)?;

        let engine_config = EngineConfig {
            mcp_url: Some(format!("http://{}/mcp", local_address(address))),
            ..config.engine
        };
        let engine = Engine::new(store.clone(), engine_config);
        engine.recover()?;
        engine.start();

        let state = AppState {
            store,
            engine,
            revoked: broadcast::channel(16).0,
            shutdown: CancellationToken::new(),
        };
        let app = router(state.clone(), &config.web_dir);
        let stop = state.shutdown.clone();
        let serving = tokio::spawn(async move {
            let serve = axum::serve(listener, app).with_graceful_shutdown(stop.cancelled_owned());
            if let Err(error) = serve.await {
                tracing::error!(%error, "the server stopped");
            }
        });
        Ok(Self {
            address,
            state,
            serving,
        })
    }

    /// The address the server listens on.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// The address a program on this machine reaches the server at.
    pub fn local_address(&self) -> SocketAddr {
        local_address(self.address)
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.state.store
    }

    pub fn engine(&self) -> &Engine {
        &self.state.engine
    }

    /// Stops listening, closes client connections, cancels every run and waits for all of it.
    pub async fn shutdown(self) {
        self.state.shutdown.cancel();
        let _ = self.serving.await;
        self.state.engine.shutdown().await;
    }
}

/// A server bound to every interface is reached through loopback.
fn local_address(address: SocketAddr) -> SocketAddr {
    let ip = match address.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, address.port())
}

fn router(state: AppState, web_dir: &std::path::Path) -> Router {
    let api = Router::new()
        .route("/api/health", get(http::health))
        .route("/api/pair", post(http::pair))
        .route("/api/{*rest}", any(http::not_found))
        .route("/ws", get(ws::upgrade))
        .route("/mcp", post(mcp::handle))
        .with_state(state);
    http::with_web_app(api, web_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wildcard_bind_is_reached_through_loopback() {
        let cases = [
            ("0.0.0.0:4747", "127.0.0.1:4747"),
            ("[::]:4747", "[::1]:4747"),
            ("127.0.0.1:80", "127.0.0.1:80"),
            ("192.168.1.5:4747", "192.168.1.5:4747"),
        ];
        for (bound, reached) in cases {
            let bound: SocketAddr = bound.parse().unwrap();
            assert_eq!(local_address(bound).to_string(), reached);
        }
    }
}
