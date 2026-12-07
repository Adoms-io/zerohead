//! A release build has no way to send the OpenRouter key anywhere but `https://openrouter.ai`
//! (`plan/15` §7): `src/openrouter.rs` reads no environment variable and fixes the address, the
//! test constructor sits behind `test-support`, and the program reads
//! `ZEROHEAD_TEST_OPENROUTER_URL` only behind `test-openrouter`.

use std::fs;
use std::path::Path;

fn code_of(path: &Path) -> (String, String) {
    let text = fs::read_to_string(path).unwrap_or_else(|_| panic!("{} exists", path.display()));
    let code = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    (text, code)
}

#[test]
fn the_client_reads_no_environment_variable_and_fixes_the_address() {
    let (text, code) = code_of(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/openrouter.rs"));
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
            "src/openrouter.rs touches the environment: {word}"
        );
    }
    assert!(code.contains("\"https://openrouter.ai\""));
    let at = text.find("pub fn for_test").expect("for_test");
    assert!(
        text[..at]
            .trim_end()
            .ends_with("#[cfg(feature = \"test-support\")]"),
        "OpenRouterClient::for_test must sit directly behind #[cfg(feature = \"test-support\")]"
    );
    assert_eq!(text.matches("pub fn for_test").count(), 1);
}

#[test]
fn the_program_reads_the_override_only_behind_its_test_feature() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    assert!(
        code_of(&root.join("cli/src/main.rs"))
            .1
            .contains("ZEROHEAD_TEST_OPENROUTER_URL")
    );
    assert!(
        code_of(&root.join("server/src/lib.rs"))
            .1
            .contains("fn point_openrouter_at")
    );
    for file in ["cli/src/main.rs", "server/src/lib.rs"] {
        let (text, _) = code_of(&root.join(file));
        let lines: Vec<&str> = text.lines().collect();
        for (at, line) in lines.iter().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            if trimmed.contains("ZEROHEAD_TEST_OPENROUTER_URL")
                || trimmed.contains("fn point_openrouter_at")
            {
                let gated = lines[at.saturating_sub(3)..at]
                    .iter()
                    .any(|l| l.trim() == "#[cfg(feature = \"test-openrouter\")]");
                assert!(
                    gated,
                    "{file}:{}: not behind test-openrouter: {line}",
                    at + 1
                );
            }
        }
    }
}
