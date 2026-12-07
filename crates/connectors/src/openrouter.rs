//! The owner's OpenRouter API key (`plan/15`): checking it with OpenRouter, and sealing it.
//!
//! zerohead itself only asks OpenRouter whether a key is good (`GET /api/v1/key`); the agents'
//! own tools (Pi, OpenCode) talk to OpenRouter with it. The address is fixed: a release build
//! has no way to send the key anywhere else. Only the `test-support` feature adds
//! [`OpenRouterClient::for_test`], for a stand-in on loopback.

use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderValue};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::{Limits, Secret, SecretKey, VaultError};

const OPENROUTER_BASE_URL: &str = "https://openrouter.ai";
/// What the key is sealed to in `instance.sqlite`.
const KEY_CONTEXT: [&str; 2] = ["instance", "openrouter_key"];
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 64 * 1024;
/// The longest key zerohead accepts (OpenRouter's are about 70 characters).
const MAX_KEY_LEN: usize = 1024;

/// What OpenRouter said of a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    /// OpenRouter knows the key.
    Accepted,
    /// OpenRouter refused it (401 or 403).
    Refused,
    /// No answer that says either: a timeout, a 429, a 5xx, a body that is not OpenRouter's.
    Unreachable,
}

/// Why a typed key cannot be a key, or `None` when it can.
pub fn openrouter_key_problem(key: &str) -> Option<&'static str> {
    if key.len() < crate::MIN_SECRET_LEN || key.len() > MAX_KEY_LEN {
        return Some("an OpenRouter key is 8 to 1024 characters");
    }
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("an OpenRouter key has no spaces or line breaks");
    }
    None
}

/// Seals a key for `instance.sqlite`.
pub fn seal_openrouter_key(key: &SecretKey, secret: &Secret) -> Result<String, VaultError> {
    crate::seal(key, &KEY_CONTEXT, secret)
}

/// Opens the sealed key, only to put it in a run's environment.
pub fn open_openrouter_key(key: &SecretKey, sealed: &str) -> Result<Zeroizing<String>, VaultError> {
    let secret = crate::open(key, &KEY_CONTEXT, sealed)?;
    Ok(Zeroizing::new(secret.expose().to_owned()))
}

/// Opens the sealed key as a [`Secret`], to check it with OpenRouter.
pub fn open_openrouter_secret(key: &SecretKey, sealed: &str) -> Result<Secret, VaultError> {
    crate::open(key, &KEY_CONTEXT, sealed)
}

#[derive(Clone, Debug)]
pub struct OpenRouterClient {
    http: reqwest::Client,
    base_url: String,
}

impl OpenRouterClient {
    pub fn new(limits: &Limits) -> Result<Self, String> {
        let http = crate::upstream::http_client(limits).map_err(|e| e.to_string())?;
        Ok(Self {
            http,
            base_url: OPENROUTER_BASE_URL.to_owned(),
        })
    }

    #[cfg(feature = "test-support")]
    pub fn for_test(base_url: String, limits: &Limits) -> Result<Self, String> {
        let mut client = Self::new(limits)?;
        client.base_url = base_url.trim_end_matches('/').to_owned();
        Ok(client)
    }

    /// Asks OpenRouter about the key. The answer's `label`, which can hold part of the key, is
    /// never read.
    pub async fn check_key(&self, key: &Secret, cancel: &CancellationToken) -> KeyCheck {
        let Ok(mut bearer) = HeaderValue::from_str(&format!("Bearer {}", key.expose())) else {
            return KeyCheck::Refused;
        };
        bearer.set_sensitive(true);
        let request = self
            .http
            .get(format!("{}/api/v1/key", self.base_url))
            .header(AUTHORIZATION, bearer)
            .header(ACCEPT, "application/json")
            .timeout(TIMEOUT);
        let work = async {
            let mut response = request.send().await.ok()?;
            let status = response.status().as_u16();
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.ok()? {
                if body.len() + chunk.len() > MAX_BODY {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            Some((status, body))
        };
        let answer = tokio::select! {
            () = cancel.cancelled() => None,
            answer = tokio::time::timeout(TIMEOUT, work) => answer.ok().flatten(),
        };
        match answer {
            Some((401 | 403, _)) => KeyCheck::Refused,
            Some((200, body))
                if serde_json::from_slice::<Value>(&body).is_ok_and(|v| v["data"].is_object()) =>
            {
                KeyCheck::Accepted
            }
            _ => KeyCheck::Unreachable,
        }
    }
}
