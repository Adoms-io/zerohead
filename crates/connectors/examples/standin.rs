//! The stand-in MCP server of the tests, as a program, for the browser test. It listens on
//! loopback, prints `LISTENING <address>` and then one `CALL <tool> <arguments>` line for every
//! tool call it receives, so a test can see what reached it. It never contacts anything and
//! runs until it is killed.

#[path = "../tests/standin/mod.rs"]
mod standin;

use std::io::Write;
use std::time::Duration;

#[tokio::main]
async fn main() {
    let server = standin::Standin::start(standin::Era::Modern).await;
    println!("LISTENING {}", server.url);
    let _ = std::io::stdout().flush();
    let mut reported = 0;
    loop {
        let calls: Vec<_> = server
            .seen()
            .into_iter()
            .filter(|seen| seen.method == "tools/call")
            .collect();
        for call in calls.iter().skip(reported) {
            println!(
                "CALL {} {}",
                call.tool.as_deref().unwrap_or("?"),
                call.body["params"]["arguments"]
            );
        }
        reported = calls.len();
        let _ = std::io::stdout().flush();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
