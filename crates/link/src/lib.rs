//! Client for zerohead Connect, on the computer and on a code-paired device.
//!
//! The computer side is the hosted device-code flow, computer registration,
//! the authenticated relay, offline access-pass checks, and E2EE. The device
//! side is pairing-code redemption, access passes, and the device relay channel.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::{fmt, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::Instant;
use url::Url;
use zeroize::Zeroize;

mod crypto;
mod device;
mod framing;
mod http;
mod relay;
#[cfg(feature = "test-support")]
pub mod testing;

pub use crypto::{
    AccessPassBindings, AccessPassVerifier, Jwk as AccessPassJwk, MAX_CLOCK_SKEW_SECS,
};
pub use device::{
    DEVICE_PACE_LIMIT, DEVICE_PACE_WINDOW, DeviceChannel, DeviceCrypto, DeviceError, DevicePacer,
    DeviceReceiver, DeviceSender, MAX_DEVICE_PLAINTEXT_BYTES,
};
pub use framing::{CloseFrame, Frame, FrameType};
pub use http::{
    account_info, cancel_pairing_code, create_hook, create_pairing_code, create_whatsapp_hook,
    delete_hook, delete_paired_device_self, delete_whatsapp_hook, fetch_access_pass,
    list_account_devices, pairing_status, poll_device_login, redeem_pairing_code,
    register_computer, remove_paired_device, send_push, sign_in_with_password, sign_out,
    sign_up_with_password, start_device_login, unlink_computer, unlink_this_computer,
};
pub use relay::{
    CloseDone, DEVICE_REFUSED, HookDelivery, Link, LinkStatus, Session, SessionCloser,
    SessionParts, Urgency,
};

const DEFAULT_HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug)]
pub struct ConnectConfig {
    pub base_url: Url,
    pub(crate) client: reqwest::Client,
    pub(crate) ws_connect_timeout: Duration,
    pub(crate) ws_write_timeout: Duration,
    /// How often the computer pings the relay, and how long a link may hear nothing before
    /// it is dropped and dialled again (a half-open socket after a sleep or a network change).
    pub(crate) ws_ping_interval: Duration,
    pub(crate) ws_silence_limit: Duration,
}

impl ConnectConfig {
    pub fn new(base_url: Url) -> Result<Self, LinkError> {
        if !matches!(base_url.scheme(), "http" | "https") || base_url.host_str().is_none() {
            return Err(LinkError::InvalidConfiguration);
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(DEFAULT_HTTP_CONNECT_TIMEOUT)
            .timeout(DEFAULT_HTTP_TIMEOUT)
            .build()
            .map_err(|_| LinkError::InvalidConfiguration)?;
        Ok(Self {
            base_url,
            client,
            ws_connect_timeout: DEFAULT_WS_CONNECT_TIMEOUT,
            ws_write_timeout: relay::DEFAULT_WS_WRITE_TIMEOUT,
            ws_ping_interval: relay::DEFAULT_WS_PING_INTERVAL,
            ws_silence_limit: relay::DEFAULT_WS_SILENCE_LIMIT,
        })
    }

    pub(crate) fn endpoint(&self, path: &str) -> Result<Url, LinkError> {
        self.base_url
            .join(path)
            .map_err(|_| LinkError::InvalidConfiguration)
    }

    #[cfg(test)]
    pub(crate) fn with_ws_connect_timeout(mut self, timeout: Duration) -> Self {
        self.ws_connect_timeout = timeout;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_ws_keepalive(
        mut self,
        ping_interval: Duration,
        silence_limit: Duration,
    ) -> Self {
        self.ws_ping_interval = ping_interval;
        self.ws_silence_limit = silence_limit;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_ws_write_timeout(mut self, timeout: Duration) -> Self {
        self.ws_write_timeout = timeout;
        self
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
    /// The service refused with a reason that is worth telling the owner. The text is the
    /// service's own error code (`INVALID_EMAIL_OR_PASSWORD`, `rate_limited`,
    /// `too_many_paired_devices`, ...), never anything the owner typed.
    #[error("the service refused: {0}")]
    Refused(String),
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
    #[error("push delivery failed")]
    DeliveryFailed,
}

/// Device-code login state returned by [`start_device_login`].
///
/// # Secret handling
///
/// Serializing this type writes `device_code`, `user_code`, and
/// `verification_uri_complete` in plaintext. The caller is responsible for
/// storing any serialized representation securely (for example with 0600 file
/// permissions or in an OS keychain). [`fmt::Debug`] redacts secret fields
/// (`verification_uri` is printed because it is the public approval page URL),
/// and [`Drop`] zeroizes secrets in memory.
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

/// Account session token returned after device-code approval.
///
/// # Secret handling
///
/// Serializing this type writes `token` in plaintext. The caller is
/// responsible for storing any serialized representation securely and
/// discarding the session once registration completes. [`fmt::Debug`] redacts
/// `token`, and [`Drop`] zeroizes it in memory.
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

/// Long-lived P-256 HPKE key pair for this computer.
///
/// # Secret handling
///
/// Serializing this type writes `private_key` in plaintext. The caller is
/// responsible for storing any serialized representation securely (OS keychain
/// or 0600-permissioned file). [`fmt::Debug`] redacts key material, and
/// [`Drop`] zeroizes `private_key` in memory.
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

/// Registered computer identity and long-lived relay/push credential.
///
/// # Secret handling
///
/// Serializing this type writes `credential` in plaintext. The caller is
/// responsible for storing any serialized representation securely. [`fmt::Debug`]
/// redacts `credential`, and [`Drop`] zeroizes it in memory.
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

/// Device Web Push subscription keys received over the E2EE channel.
///
/// # Secret handling
///
/// Serializing this type writes `endpoint`, `p256dh`, and `auth` in plaintext.
/// The caller is responsible for storing any serialized representation
/// securely. [`fmt::Debug`] redacts all fields, and [`Drop`] zeroizes key
/// material in memory.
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

/// The computer's own record of devices: the public key pinned for each one (PROTOCOL.md §7.3
/// step 4), and the devices the owner refused on this computer.
pub trait DevicePins: Send + Sync + 'static {
    fn get(&self, device_id: &str) -> Option<Vec<u8>>;
    fn pin(&self, device_id: &str, public_key: &[u8]);
    /// `true` turns the device's sockets away with `4401` as they open, before a handshake is
    /// read, whatever the service says. Called on the link's own task, so it must not block.
    fn is_refused(&self, device_id: &str) -> bool;
}

/// The account a computer is linked to, from `GET /v1/me`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInfo {
    pub id: String,
    pub email: String,
    pub name: String,
}

/// A device registered to the linked account, from `GET /v1/computers/me/devices`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredDevice {
    pub id: String,
    pub name: String,
}

/// A pairing code a computer asked for, to be shown to the owner (PROTOCOL.md §10.1).
///
/// # Secret handling
///
/// The code is a secret for ten minutes: whoever enters it first becomes a device of this
/// computer. Serializing this type writes it in plaintext, [`fmt::Debug`] redacts it, and
/// [`Drop`] zeroizes it.
#[derive(Clone, Serialize, Deserialize)]
pub struct PairingCode {
    pub id: String,
    /// `ABCDE-FGHJK`.
    pub code: String,
    /// Unix milliseconds.
    pub expires_at: i64,
}
impl fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingCode")
            .field("id", &self.id)
            .field("code", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}
impl Drop for PairingCode {
    fn drop(&mut self) {
        self.code.zeroize();
    }
}

/// The computer's hook address (`POST /v1/computers/me/hook`, PROTOCOL.md §12.1). Whoever holds
/// it can post deliveries, so it is a secret: [`fmt::Debug`] redacts it and [`Drop`] zeroizes it.
#[derive(Clone, Deserialize)]
pub struct HookAddress {
    url: String,
    /// Unix milliseconds.
    pub created_at: i64,
}
impl HookAddress {
    /// The address, to give to the sender (Composio) and nobody else.
    pub fn url(&self) -> &str {
        &self.url
    }
}
impl fmt::Debug for HookAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookAddress")
            .field("url", &"[REDACTED]")
            .field("created_at", &self.created_at)
            .finish()
    }
}
impl Drop for HookAddress {
    fn drop(&mut self) {
        self.url.zeroize();
    }
}

/// What became of a pairing code (`GET /v1/computers/me/pairing-codes/:id`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingProgress {
    pub status: PairingOutcome,
    pub expires_at: i64,
    /// The device that used the code, once one has.
    pub device: Option<RegisteredDevice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingOutcome {
    Pending,
    Redeemed,
    Expired,
}

pub fn generate_computer_keys() -> ComputerKeys {
    crypto::generate_computer_keys()
}

/// Long-lived P-256 ECDH HPKE sender key pair for a code-paired device (PROTOCOL.md §7.1).
///
/// # Secret handling
///
/// Serializing this type writes `private_key` in plaintext. The caller is
/// responsible for storing any serialized representation securely (for example
/// in a 0600-permissioned file or OS keychain). [`fmt::Debug`] redacts key
/// material, and [`Drop`] zeroizes `private_key` in memory.
#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceKeys {
    private_key: Vec<u8>,
    pub public_key: Vec<u8>,
}

impl DeviceKeys {
    pub fn generate() -> Self {
        let (private_key, public_key) = crypto::generate_device_key_bytes();
        Self {
            private_key,
            public_key,
        }
    }

    pub fn from_raw(mut private_key: Vec<u8>, public_key: Vec<u8>) -> Result<Self, LinkError> {
        if let Err(err) = crypto::validate_p256_keypair(&private_key, &public_key) {
            private_key.zeroize();
            return Err(err);
        }
        Ok(Self {
            private_key,
            public_key,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn derive_from_ikm(ikm: &[u8]) -> Self {
        let (private_key, public_key) = crypto::derive_p256_keypair_bytes(ikm);
        Self {
            private_key,
            public_key,
        }
    }

    pub fn private_key_bytes(&self) -> &[u8] {
        &self.private_key
    }

    pub fn public_key_hash(&self) -> String {
        crypto::hash_b64(&self.public_key)
    }
}

impl fmt::Debug for DeviceKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceKeys")
            .field("private_key", &"[REDACTED]")
            .field("public_key", &"[REDACTED]")
            .finish()
    }
}

impl Drop for DeviceKeys {
    fn drop(&mut self) {
        self.private_key.zeroize();
    }
}

pub fn generate_device_keys() -> DeviceKeys {
    DeviceKeys::generate()
}

/// Registered code-paired device identity, pinned computer public key, and long-lived device
/// credential (`zhd_...`, PROTOCOL.md §10.2).
///
/// # Secret handling
///
/// Serializing this type writes `credential` in plaintext. The caller is
/// responsible for storing any serialized representation securely (for example
/// in a 0600-permissioned file). [`fmt::Debug`] redacts `credential` and
/// `computer_public_key`, and [`Drop`] zeroizes `credential` in memory.
#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceLink {
    pub device_id: String,
    pub computer_id: String,
    pub computer_name: String,
    pub computer_public_key: Vec<u8>,
    pub credential: String,
}

impl fmt::Debug for DeviceLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceLink")
            .field("device_id", &self.device_id)
            .field("computer_id", &self.computer_id)
            .field("computer_name", &self.computer_name)
            .field("computer_public_key", &"[REDACTED]")
            .field("credential", &"[REDACTED]")
            .finish()
    }
}

impl Drop for DeviceLink {
    fn drop(&mut self) {
        self.credential.zeroize();
    }
}

/// Short-lived (60-second) single-use Connect access pass for opening one relay channel
/// (PROTOCOL.md §4.5, §9.1).
///
/// # Secret handling
///
/// [`fmt::Debug`] redacts `token` and `computer_public_key`, and [`Drop`]
/// zeroizes `token` in memory. Do not persist or reuse a pass.
#[derive(Clone)]
pub struct AccessPass {
    pub token: String,
    pub expires_at: i64,
    pub computer_id: String,
    pub computer_public_key: Vec<u8>,
    pub device_id: String,
}

impl fmt::Debug for AccessPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessPass")
            .field("token", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .field("computer_id", &self.computer_id)
            .field("computer_public_key", &"[REDACTED]")
            .field("device_id", &self.device_id)
            .finish()
    }
}

impl Drop for AccessPass {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

pub(crate) fn b64(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

#[cfg(test)]
mod tests;
