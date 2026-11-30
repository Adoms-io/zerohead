//! Replaces a run's secrets in text that has already been parsed.

use crate::RunSpec;

const REDACTED: &str = "[redacted]";

/// Secrets shorter than this are ignored. A short secret would replace ordinary words,
/// and would also match inside the `[redacted]` marker.
const MIN_SECRET: usize = 8;

/// Secrets for one run: the MCP bearer token, plus anything the adapter config names.
pub(crate) fn for_run(spec: &RunSpec, extra: &[String]) -> Vec<String> {
    let mut secrets = Vec::new();
    if let Some(mcp) = &spec.mcp {
        secrets.push(mcp.token.clone());
    }
    secrets.extend(extra.iter().cloned());
    secrets.retain(|secret| secret.len() >= MIN_SECRET);
    secrets
}

/// Replaces every occurrence of each secret in one left-to-right pass over `text`.
///
/// Longer secrets win when two match at the same place, so a secret that contains a shorter
/// one is not partially revealed. The replacement is written to the output and is not scanned,
/// so `[redacted]` is never rewritten. Secrets shorter than 8 characters are ignored.
pub(crate) fn redact(text: &str, secrets: &[String]) -> String {
    let mut ordered: Vec<&str> = secrets
        .iter()
        .map(String::as_str)
        .filter(|secret| secret.len() >= MIN_SECRET)
        .collect();
    ordered.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    ordered.dedup();
    if ordered.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let matched = ordered
            .iter()
            .filter_map(|secret| rest.find(secret).map(|at| (at, *secret)))
            .min_by_key(|(at, secret)| (*at, std::cmp::Reverse(secret.len())));
        match matched {
            Some((0, secret)) => {
                out.push_str(REDACTED);
                rest = &rest[secret.len()..];
            }
            Some((at, _)) => {
                out.push_str(&rest[..at]);
                rest = &rest[at..];
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    out
}

/// Drops a trailing fragment of a secret. Used when a line was cut and the cut may have landed
/// inside a secret: the kept prefix must not remain in what is stored. Secrets shorter than
/// 8 characters are ignored, same as [`redact`].
pub(crate) fn strip_partial_secret(text: &mut String, secrets: &[String]) {
    let bytes = text.as_bytes();
    let mut cut = 0usize;
    for secret in secrets {
        let secret = secret.as_bytes();
        if secret.len() < MIN_SECRET {
            continue;
        }
        let max = secret.len().saturating_sub(1).min(bytes.len());
        for len in (1..=max).rev() {
            if bytes.ends_with(&secret[..len]) && text.is_char_boundary(text.len() - len) {
                cut = cut.max(len);
                break;
            }
        }
    }
    if cut > 0 {
        text.truncate(text.len() - cut);
    }
}

/// Drops a leading fragment of a secret: the text starts with the last characters of a secret
/// whose first part was cut away. Used when the front of kept text was cut inside a line.
/// Secrets shorter than 8 characters are ignored, same as [`redact`].
pub(crate) fn strip_leading_partial_secret(text: &mut String, secrets: &[String]) {
    let bytes = text.as_bytes();
    let mut cut = 0usize;
    for secret in secrets {
        let secret = secret.as_bytes();
        if secret.len() < MIN_SECRET {
            continue;
        }
        let max = secret.len().saturating_sub(1).min(bytes.len());
        for len in (1..=max).rev() {
            if bytes.starts_with(&secret[secret.len() - len..]) && text.is_char_boundary(len) {
                cut = cut.max(len);
                break;
            }
        }
    }
    text.drain(..cut);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_copy_is_replaced_and_longer_secrets_win() {
        assert_eq!(
            redact("x SECRET-VALUE y SECRET-VALUE", &["SECRET-VALUE".into()]),
            "x [redacted] y [redacted]"
        );
        assert_eq!(
            redact(
                "abcdefghij",
                &["abc".into(), "abcdefghij".into(), String::new()]
            ),
            "[redacted]"
        );
        assert_eq!(redact("nothing", &[]), "nothing");
        assert_eq!(redact("abc", &["abc".into(), String::new()]), "abc");
    }

    #[test]
    fn a_short_secret_is_ignored_and_the_marker_is_not_rewritten() {
        assert_eq!(redact("red red", &["red".into()]), "red red");
        assert_eq!(
            redact("redacted!!", &["redacted!!".into(), "redacted".into()]),
            "[redacted]"
        );
        let mut text = "prefix re".to_owned();
        strip_partial_secret(&mut text, &["red".into()]);
        assert_eq!(text, "prefix re");
    }

    #[test]
    fn a_split_secret_prefix_is_removed() {
        let mut text = "prefix sekret".to_owned();
        strip_partial_secret(&mut text, &["sekret-token".into()]);
        assert_eq!(text, "prefix ");
        assert!(!text.contains("sekret"));
    }

    #[test]
    fn a_leading_secret_fragment_is_removed() {
        let mut text = "-token rest".to_owned();
        strip_leading_partial_secret(&mut text, &["sekret-token".into()]);
        assert_eq!(text, " rest");
        let mut text = "short rest".to_owned();
        strip_leading_partial_secret(&mut text, &["tiny".into()]);
        assert_eq!(text, "short rest");
    }
}
