//! A release build has no way to add a key or move the address: the crate reads no environment
//! variable at all, and the test-only constructor exists only behind the `test-support` feature.
//! (`cargo build --locked -p zerohead-update` builds it without the feature; this test reads the
//! source instead, because the tests themselves are built with the feature on.)

use std::fs;
use std::path::Path;

fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push((
                path.display().to_string(),
                fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

#[test]
fn the_crate_reads_no_environment_variable() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    assert!(files.len() >= 3);
    for (name, text) in files {
        // Only the code, not this kind of sentence in a comment.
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
                "{name} touches the environment: {word}"
            );
        }
    }
}

#[test]
fn the_only_way_to_add_a_key_is_behind_the_feature() {
    let lib = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs")).unwrap();
    // `for_test` is the one function that takes keys; it must sit right under the cfg.
    let at = lib.find("pub fn for_test").expect("for_test");
    let before = &lib[..at];
    assert!(
        before
            .trim_end()
            .ends_with("#[cfg(feature = \"test-support\")]"),
        "for_test is not behind the test-support feature"
    );
    assert_eq!(lib.matches("pub fn for_test").count(), 1);
    // `Updater::new` and `build` give the built-in list and no other.
    assert!(lib.contains("keys::BUILT_IN.to_vec()"));
    assert!(!lib.contains("pub fn with_keys") && !lib.contains("pub fn set_key"));
}

#[test]
fn the_built_in_list_is_the_owners_one_key() {
    // One key until a rotation adds a second (`plan/10` §3); `src/keys.rs` checks its bytes.
    assert_eq!(zerohead_update::keys::BUILT_IN.len(), 1);
}
