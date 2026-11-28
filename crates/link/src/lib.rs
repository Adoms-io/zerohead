//! Computer-side client for zerohead Connect.
//!
//! This crate implements the hosted device-code flow, computer registration,
//! authenticated relay transport, offline access-pass verification and E2EE.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::{fmt, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::Instant;
use url::Url;
use zeroize::Zeroize;

mod crypto;
mod framing;
mod http;
mod relay;

pub use crypto::{AccessPassBindings, AccessPassVerifier, Jwk as AccessPassJwk};
pub use framing::{CloseFrame, Frame, FrameType};
pub use http::{
    poll_device_login, register_computer, send_push, start_device_login, unlink_computer,
};
pub use relay::{Link, LinkStatus, Session, Urgency};

#[derive(Clone, Debug)]
pub struct ConnectConfig {
    pub base_url: Url,
    pub(crate) client: reqwest::Client,
}

impl ConnectConfig {
    pub fn new(base_url: Url) -> Self {
        Self {
            base_url,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .expect("reqwest rustls client"),
        }
    }
    pub(crate) fn endpoint(&self, path: &str) -> Result<Url, LinkError> {
        self.base_url
            .join(path)
            .map_err(|_| LinkError::InvalidConfiguration)
    }
}

#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    #[error("Connect request failed")]
    Request,
    #[error("Connect rejected the request")]
    Rejected,
    #[error("computer limit reached")]
    PlanLimit,
    #[error("invalid Connect response")]
    InvalidResponse,
    #[error("invalid Connect configuration")]
    InvalidConfiguration,
    #[error("cryptographic verification failed")]
    Crypto,
    #[error("protocol violation")]
    Protocol,
    #[error("link was unlinked")]
    Unlinked,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceLogin {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: Url,
    pub verification_uri_complete: Url,
    pub expires_in: u64,
    pub interval: u64,
    #[serde(skip, default = "new_poll_state")]
    pub(crate) poll_state: Arc<Mutex<PollState>>,
}
pub(crate) struct PollState {
    pub interval: u64,
    pub next_poll: Option<Instant>,
}
fn new_poll_state() -> Arc<Mutex<PollState>> {
    Arc::new(Mutex::new(PollState {
        interval: 0,
        next_poll: None,
    }))
}
impl fmt::Debug for DeviceLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceLogin")
            .field("device_code", &"[REDACTED]")
            .field("user_code", &"[REDACTED]")
            .field("verification_uri", &self.verification_uri)
            .field("verification_uri_complete", &"[REDACTED]")
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish()
    }
}
impl Drop for DeviceLogin {
    fn drop(&mut self) {
        self.device_code.zeroize();
        self.user_code.zeroize();
        if let Ok(safe) = Url::parse("http://localhost/") {
            self.verification_uri = safe.clone();
            self.verification_uri_complete = safe;
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountSession {
    pub token: String,
    pub expires_in: u64,
}
impl fmt::Debug for AccountSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountSession")
            .field("token", &"[REDACTED]")
            .field("expires_in", &self.expires_in)
            .finish()
    }
}
impl Drop for AccountSession {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ComputerKeys {
    private_key: Vec<u8>,
    pub public_key: Vec<u8>,
}
impl ComputerKeys {
    pub fn private_key_bytes(&self) -> &[u8] {
        &self.private_key
    }
}
impl fmt::Debug for ComputerKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComputerKeys")
            .field("private_key", &"[REDACTED]")
            .field("public_key", &"[REDACTED]")
            .finish()
    }
}
impl Drop for ComputerKeys {
    fn drop(&mut self) {
        self.private_key.zeroize();
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ComputerLink {
    pub computer_id: String,
    pub user_id: String,
    pub credential: String,
}
impl fmt::Debug for ComputerLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComputerLink")
            .field("computer_id", &self.computer_id)
            .field("user_id", &self.user_id)
            .field("credential", &"[REDACTED]")
            .finish()
    }
}
impl Drop for ComputerLink {
    fn drop(&mut self) {
        self.credential.zeroize();
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PushKeys {
    pub endpoint: Url,
    pub p256dh: String,
    pub auth: String,
}
impl fmt::Debug for PushKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushKeys")
            .field("endpoint", &"[REDACTED]")
            .field("p256dh", &"[REDACTED]")
            .field("auth", &"[REDACTED]")
            .finish()
    }
}
impl Drop for PushKeys {
    fn drop(&mut self) {
        self.p256dh.zeroize();
        self.auth.zeroize();
        if let Ok(safe) = Url::parse("http://localhost/") {
            self.endpoint = safe;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginPoll {
    Pending,
    SlowDown,
    Approved(AccountSession),
    Denied,
    Expired,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Sent { status: u16 },
    SubscriptionGone,
    Rejected,
}

pub trait DevicePins: Send + Sync + 'static {
    fn get(&self, device_id: &str) -> Option<Vec<u8>>;
    fn pin(&self, device_id: &str, public_key: &[u8]);
}

pub fn generate_computer_keys() -> ComputerKeys {
    crypto::generate_computer_keys()
}

pub(crate) fn b64(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

#[cfg(test)]
mod tests;
