//! The stand-in OpenRouter as a program, for the browser test.
//!
//! Takes the made-up key it accepts as its first argument, listens on loopback, prints
//! `LISTENING <address>` and runs until killed. Nothing contacts the real OpenRouter.

#[path = "../tests/openrouter_standin/mod.rs"]
mod openrouter_standin;

use std::io::Write;
use std::time::Duration;

#[tokio::main]
async fn main() {
    let key = std::env::args()
        .nth(1)
        .unwrap_or_else(|| ["standin", "openrouter", "key", "e2e"].join("-"));
    let server = openrouter_standin::OpenRouterStandin::start(key).await;
    println!("LISTENING {}", server.url);
    let _ = std::io::stdout().flush();
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}
