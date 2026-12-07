//! Only with the feature `test-update` (never in a release: `scripts/check-release-features.sh`).
//! A program built for the end-to-end run of updating (`scripts/test-update.sh`) can say another
//! version and trust another key and address than the release's, which the script appends to a
//! copy of the program as a trailer, so the "old" and the "new" release are two copies of one
//! build and one test needs no second build.
//!
//! ```text
//! <the program>\nzerohead-test-update\nversion=0.9.0\nurl=http://127.0.0.1:5000\nkey=<64 hex>\n
//! ```

use std::io::{Read, Seek, SeekFrom};
use std::sync::OnceLock;

const MARK: &[u8] = b"\nzerohead-test-update\n";
const TAIL: u64 = 2048;

#[derive(Debug, PartialEq)]
pub struct Settings {
    pub version: String,
    pub url: String,
    pub key: [u8; 32],
    /// A release that cannot serve (`broken=1`).
    pub broken: bool,
}

/// Makes this program say the version of its trailer; before anything reads the version. A
/// `broken` release stops at once when asked to serve.
pub fn init() {
    if let Some(settings) = settings() {
        zerohead_core::set_test_version(&settings.version);
        if settings.broken && std::env::args().any(|arg| arg == "serve") {
            eprintln!(
                "zerohead {}: this release is broken on purpose",
                settings.version
            );
            std::process::exit(1);
        }
    }
}

pub fn settings() -> Option<&'static Settings> {
    static SETTINGS: OnceLock<Option<Settings>> = OnceLock::new();
    SETTINGS
        .get_or_init(|| {
            let mut file = std::fs::File::open(std::env::current_exe().ok()?).ok()?;
            let size = file.metadata().ok()?.len();
            file.seek(SeekFrom::Start(size.saturating_sub(TAIL))).ok()?;
            let mut tail = Vec::new();
            file.read_to_end(&mut tail).ok()?;
            parse(&tail)
        })
        .as_ref()
}

fn parse(tail: &[u8]) -> Option<Settings> {
    let at = tail
        .windows(MARK.len())
        .rposition(|window| window == MARK)?;
    let text = std::str::from_utf8(&tail[at + MARK.len()..]).ok()?;
    let value = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
    };
    let hex = value("key")?;
    if hex.len() != 64 {
        return None;
    }
    let mut key = [0u8; 32];
    for (byte, pair) in key.iter_mut().zip(hex.as_bytes().chunks(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(Settings {
        version: value("version")?.to_owned(),
        url: value("url")?.to_owned(),
        key,
        broken: value("broken") == Some("1"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trailer_is_read_and_an_ordinary_program_has_none() {
        let mut program = b"\x7fELF binary bytes".to_vec();
        assert_eq!(parse(&program), None);
        let key: String = (0..32).map(|i| format!("{:02x}", i * 3)).collect();
        program.extend(
            format!(
                "\nzerohead-test-update\nversion=0.9.0\nurl=http://127.0.0.1:5000\nkey={key}\n"
            )
            .bytes(),
        );
        let settings = parse(&program).unwrap();
        assert_eq!(settings.version, "0.9.0");
        assert_eq!(settings.url, "http://127.0.0.1:5000");
        assert_eq!(settings.key[..3], [0, 3, 6]);
        assert!(!settings.broken);
        program.extend(b"broken=1\n");
        assert!(parse(&program).unwrap().broken);
        // A key that is not 64 hex digits is no trailer.
        let broken = format!(
            "\nzerohead-test-update\nversion=0.9.0\nurl=u\nkey={}\n",
            "zz".repeat(32)
        );
        assert_eq!(parse(broken.as_bytes()), None);
    }
}
