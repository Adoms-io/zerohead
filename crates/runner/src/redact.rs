//! Replaces a run's secrets before any agent text is stored or sent.

use crate::RunSpec;

const REDACTED: &str = "[redacted]";

/// Secrets for one run: the MCP bearer token, plus anything the adapter config names.
pub(crate) fn for_run(spec: &RunSpec, extra: &[String]) -> Vec<String> {
    let mut secrets = Vec::new();
    if let Some(mcp) = &spec.mcp {
        secrets.push(mcp.token.clone());
    }
    secrets.extend(extra.iter().cloned());
    secrets.retain(|secret| !secret.is_empty());
    secrets
}

/// Replaces every occurrence of each secret. Longer secrets are replaced first, so a secret
/// that contains a shorter one is not partially revealed. Empty secrets are ignored.
pub(crate) fn redact(text: &str, secrets: &[String]) -> String {
    let mut ordered: Vec<&str> = secrets
        .iter()
        .map(String::as_str)
        .filter(|secret| !secret.is_empty())
        .collect();
    ordered.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    ordered.dedup();
    let mut out = text.to_owned();
    for secret in ordered {
        if out.contains(secret) {
            out = out.replace(secret, REDACTED);
        }
    }
    out
}

/// Drops a trailing fragment of a secret. Used when a line was cut and the cut may have landed
/// inside a secret: the kept prefix must not remain in what is stored.
pub(crate) fn strip_partial_secret(text: &mut String, secrets: &[String]) {
    let bytes = text.as_bytes();
    let mut cut = 0usize;
    for secret in secrets {
        let secret = secret.as_bytes();
        if secret.len() < 2 {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_copy_is_replaced_and_longer_secrets_win() {
        assert_eq!(
            redact("x SECRET y SECRET", &["SECRET".into()]),
            "x [redacted] y [redacted]"
        );
        assert_eq!(
            redact("abcdef", &["abc".into(), "abcdef".into(), String::new()]),
            "[redacted]"
        );
        assert_eq!(redact("nothing", &[]), "nothing");
    }

    #[test]
    fn a_split_secret_prefix_is_removed() {
        let mut text = "prefix sekret".to_owned();
        strip_partial_secret(&mut text, &["sekret-token".into()]);
        assert_eq!(text, "prefix ");
        assert!(!text.contains("sekret"));
    }
}
