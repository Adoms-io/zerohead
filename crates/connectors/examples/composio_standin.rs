//! The stand-in Composio server as a standalone program, for the browser E2E test.
//!
//! Reads the made-up valid API key from its first CLI argument, listens on loopback, prints
//! `LISTENING <address>`, and runs until killed. Nothing contacts the real Composio service.

#[path = "../tests/composio_standin/mod.rs"]
mod composio_standin;

use std::io::Write;
use std::time::Duration;

#[tokio::main]
async fn main() {
    let api_key = std::env::args()
        .nth(1)
        .unwrap_or_else(|| ["standin", "composio", "key", "e2e"].join("-"));
    let server = composio_standin::ComposioStandin::start(api_key).await;
    println!("LISTENING {}", server.url);
    let _ = std::io::stdout().flush();
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}
