//! A release build has no way to move the Composio base address: `src/composio.rs` reads no
//! environment variable and fixes the address to `https://backend.composio.dev`. The test-only
//! constructors exist only behind the `test-support` feature.

use std::fs;
use std::path::Path;

#[test]
fn composio_module_reads_no_environment_variable_and_fixes_the_address() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/composio.rs");
    let text = fs::read_to_string(&path).expect("src/composio.rs exists");
    let code: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for word in [
        "env::",
        "std::env",
        "env!(",
        "option_env",
        "getenv",
        "dotenv",
    ] {
        assert!(
            !code.contains(word),
            "src/composio.rs touches the environment: {word}"
        );
    }
    assert!(code.contains("https://backend.composio.dev"));
    let at = text.find("pub fn for_test").expect("for_test");
    let before = &text[..at];
    assert!(
        before
            .trim_end()
            .ends_with("#[cfg(feature = \"test-support\")]"),
        "ComposioClient::for_test must sit directly behind #[cfg(feature = \"test-support\")]"
    );
    assert_eq!(text.matches("pub fn for_test").count(), 1);
}

#[test]
fn gateway_composio_override_is_behind_test_support() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/gateway.rs");
    let text = fs::read_to_string(&path).expect("src/gateway.rs exists");
    let at = text
        .find("pub fn with_composio_base_url")
        .expect("with_composio_base_url");
    let before = &text[..at];
    assert!(
        before
            .trim_end()
            .ends_with("#[cfg(feature = \"test-support\")]"),
        "Gateway::with_composio_base_url must sit directly behind #[cfg(feature = \"test-support\")]"
    );
    assert_eq!(text.matches("pub fn with_composio_base_url").count(), 1);
}
