use crate::{
    AccountInfo, AccountSession, ComputerKeys, ComputerLink, ConnectConfig, DeviceLogin, LinkError,
    LoginPoll, PollState, PushKeys, PushOutcome, RegisteredDevice, b64,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use web_push_native::{Auth, encrypt as encrypt_web_push, p256::PublicKey};

pub(crate) const MAX_HTTP_RESPONSE_BYTES: usize = 64 * 1024;

pub(crate) async fn read_bounded_body(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, LinkError> {
    if let Some(len) = response.content_length()
        && len > max_bytes as u64
    {
        return Err(LinkError::InvalidResponse);
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| LinkError::Request)? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(LinkError::InvalidResponse);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn percent_encode_path_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    let dot_segment = segment == "." || segment == "..";
    for &byte in segment.as_bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'~')
            || (byte == b'.' && !dot_segment);
        if is_unreserved {
            encoded.push(byte as char);
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            encoded.push('%');
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    encoded
}

#[derive(Deserialize)]
struct StartResponse {
    device_code: String,
    user_code: String,
    verification_uri: url::Url,
    verification_uri_complete: url::Url,
    expires_in: u64,
    interval: u64,
}
fn parse_code(raw: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(raw).ok()?;
    value["error"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| value["error"]["code"].as_str().map(str::to_owned))
}
fn map_error(status: u16, raw: &[u8]) -> LinkError {
    if status >= 500 || (300..400).contains(&status) {
        return LinkError::Request;
    }
    match parse_code(raw).as_deref() {
        Some("plan_limit_exceeded") => LinkError::PlanLimit,
        Some(_) => LinkError::Rejected,
        None if (400..500).contains(&status) => LinkError::Rejected,
        _ => LinkError::Request,
    }
}

pub async fn start_device_login(cfg: &ConnectConfig) -> Result<DeviceLogin, LinkError> {
    let url = cfg.endpoint("api/auth/device/code")?;
    let res = cfg
        .client
        .post(url)
        .json(&serde_json::json!({"client_id":"zerohead-server","scope":"computer:link"}))
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    let bytes = read_bounded_body(res, MAX_HTTP_RESPONSE_BYTES).await?;
    if !status.is_success() {
        return Err(map_error(status.as_u16(), &bytes));
    }
    let r: StartResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    if r.device_code.is_empty() || r.user_code.is_empty() || r.interval == 0 || r.expires_in == 0 {
        return Err(LinkError::InvalidResponse);
    }
    Ok(DeviceLogin {
        device_code: r.device_code,
        user_code: r.user_code,
        verification_uri: r.verification_uri,
        verification_uri_complete: r.verification_uri_complete,
        expires_in: r.expires_in,
        interval: r.interval,
        poll_state: std::sync::Arc::new(tokio::sync::Mutex::new(PollState {
            interval: r.interval,
            next_poll: None,
        })),
    })
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: u64,
}
pub async fn poll_device_login(
    cfg: &ConnectConfig,
    login: &DeviceLogin,
) -> Result<LoginPoll, LinkError> {
    let mut timing = login.poll_state.lock().await;
    if timing.interval == 0 {
        timing.interval = login.interval.max(1);
    }
    if let Some(permitted) = timing.next_poll {
        tokio::time::sleep_until(permitted).await;
    }
    timing.next_poll =
        Some(tokio::time::Instant::now() + std::time::Duration::from_secs(timing.interval));
    let url = cfg.endpoint("api/auth/device/token")?;
    let response = cfg
        .client
        .post(url)
        .json(&serde_json::json!({
            "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
            "device_code": login.device_code,
            "client_id": "zerohead-server",
        }))
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = response.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    let bytes = read_bounded_body(response, MAX_HTTP_RESPONSE_BYTES).await?;
    // The service counts the interval from when it handled this poll, so the
    // wait starts now, when its answer is in, not when the request was sent.
    timing.next_poll =
        Some(tokio::time::Instant::now() + std::time::Duration::from_secs(timing.interval));
    if status.is_success() {
        let token: TokenResponse =
            serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
        if token.access_token.trim().is_empty() {
            return Err(LinkError::InvalidResponse);
        }
        return Ok(LoginPoll::Approved(AccountSession {
            token: token.access_token,
            expires_in: token.expires_in,
        }));
    }
    Ok(match parse_code(&bytes).as_deref() {
        Some("authorization_pending") => LoginPoll::Pending,
        Some("slow_down") => {
            timing.interval = timing.interval.saturating_add(5);
            timing.next_poll =
                Some(tokio::time::Instant::now() + std::time::Duration::from_secs(timing.interval));
            LoginPoll::SlowDown
        }
        Some("access_denied") => LoginPoll::Denied,
        Some("expired_token") => LoginPoll::Expired,
        _ => return Err(map_error(status.as_u16(), &bytes)),
    })
}

#[derive(Deserialize)]
struct ComputerRecord {
    id: String,
    user_id: String,
}
#[derive(Deserialize)]
struct RegisterResponse {
    computer: ComputerRecord,
    credential: String,
}
pub async fn register_computer(
    cfg: &ConnectConfig,
    session: &AccountSession,
    name: &str,
    keys: &ComputerKeys,
) -> Result<ComputerLink, LinkError> {
    let url = cfg.endpoint("v1/computers")?;
    let res = cfg
        .client
        .post(url)
        .bearer_auth(&session.token)
        .json(&serde_json::json!({"name":name,"public_key":b64(&keys.public_key)}))
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    let bytes = read_bounded_body(res, MAX_HTTP_RESPONSE_BYTES).await?;
    if !status.is_success() {
        return Err(map_error(status.as_u16(), &bytes));
    }
    let r: RegisterResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    if r.computer.id.is_empty() || r.computer.user_id.is_empty() || r.credential.is_empty() {
        return Err(LinkError::InvalidResponse);
    }
    Ok(ComputerLink {
        computer_id: r.computer.id,
        user_id: r.computer.user_id,
        credential: r.credential,
    })
}

pub async fn unlink_computer(
    cfg: &ConnectConfig,
    session: &AccountSession,
    link: &ComputerLink,
) -> Result<(), LinkError> {
    if link.computer_id.is_empty() {
        return Err(LinkError::InvalidConfiguration);
    }
    let encoded_id = percent_encode_path_segment(&link.computer_id);
    let url = cfg.endpoint(&format!("v1/computers/{encoded_id}"))?;
    let res = cfg
        .client
        .delete(url)
        .bearer_auth(&session.token)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    let bytes = read_bounded_body(res, MAX_HTTP_RESPONSE_BYTES).await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(map_error(status.as_u16(), &bytes))
    }
}

/// Signs an account session out (`POST /api/auth/sign-out`), once the computer has linked
/// itself and no longer needs it (PROTOCOL.md §3.2 step 6).
pub async fn sign_out(cfg: &ConnectConfig, session: &AccountSession) -> Result<(), LinkError> {
    let url = cfg.endpoint("api/auth/sign-out")?;
    let res = cfg
        .client
        .post(url)
        .bearer_auth(&session.token)
        .json(&serde_json::json!({}))
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    let bytes = read_bounded_body(res, MAX_HTTP_RESPONSE_BYTES).await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(map_error(status.as_u16(), &bytes))
    }
}

/// Unlinks this computer with its own credential (`DELETE /v1/computers/me`), so the owner can
/// cut the computer off without an account session. `Ok` also when the service no longer knows
/// the computer (`401`): either way it is not linked any more.
pub async fn unlink_this_computer(
    cfg: &ConnectConfig,
    link: &ComputerLink,
) -> Result<(), LinkError> {
    let url = cfg.endpoint("v1/computers/me")?;
    let res = cfg
        .client
        .delete(url)
        .bearer_auth(&link.credential)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    if status.as_u16() == 401 {
        return Ok(());
    }
    let bytes = read_bounded_body(res, MAX_HTTP_RESPONSE_BYTES).await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(map_error(status.as_u16(), &bytes))
    }
}

#[derive(Deserialize)]
struct MeResponse {
    user: AccountInfo,
}

/// The account behind a session (`GET /v1/me`), shown to the owner after linking.
pub async fn account_info(
    cfg: &ConnectConfig,
    session: &AccountSession,
) -> Result<AccountInfo, LinkError> {
    let url = cfg.endpoint("v1/me")?;
    let res = cfg
        .client
        .get(url)
        .bearer_auth(&session.token)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    let bytes = read_bounded_body(res, MAX_HTTP_RESPONSE_BYTES).await?;
    if !status.is_success() {
        return Err(map_error(status.as_u16(), &bytes));
    }
    let me: MeResponse = serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    if me.user.id.is_empty() {
        return Err(LinkError::InvalidResponse);
    }
    Ok(me.user)
}

#[derive(Deserialize)]
struct DevicesResponse {
    devices: Vec<RegisteredDevice>,
}

/// The devices registered to the linked account, with the names they were registered under
/// (`GET /v1/computers/me/devices`, computer credential). `401` is [`LinkError::Unlinked`].
pub async fn list_account_devices(
    cfg: &ConnectConfig,
    link: &ComputerLink,
) -> Result<Vec<RegisteredDevice>, LinkError> {
    let url = cfg.endpoint("v1/computers/me/devices")?;
    let res = cfg
        .client
        .get(url)
        .bearer_auth(&link.credential)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    if status.as_u16() == 401 {
        return Err(LinkError::Unlinked);
    }
    let bytes = read_bounded_body(res, MAX_HTTP_RESPONSE_BYTES).await?;
    if !status.is_success() {
        return Err(map_error(status.as_u16(), &bytes));
    }
    let list: DevicesResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    Ok(list.devices)
}

#[derive(Serialize)]
struct PushRequest<'a> {
    device_id: &'a str,
    ciphertext: String,
    ttl: u32,
    urgency: &'static str,
}
pub async fn send_push(
    cfg: &ConnectConfig,
    link: &ComputerLink,
    device_id: &str,
    subscription: &PushKeys,
    payload: &[u8],
    ttl: u32,
    urgency: crate::Urgency,
) -> Result<PushOutcome, LinkError> {
    if ttl > 2_419_200 || device_id.trim().is_empty() {
        return Err(LinkError::Rejected);
    }
    let p256dh = URL_SAFE_NO_PAD
        .decode(&subscription.p256dh)
        .map_err(|_| LinkError::Crypto)?;
    let auth = URL_SAFE_NO_PAD
        .decode(&subscription.auth)
        .map_err(|_| LinkError::Crypto)?;
    if auth.len() != 16 {
        return Err(LinkError::Crypto);
    }
    let public = PublicKey::from_sec1_bytes(&p256dh).map_err(|_| LinkError::Crypto)?;
    let auth = Auth::clone_from_slice(&auth);
    let encrypted =
        encrypt_web_push(payload.to_vec(), &public, &auth).map_err(|_| LinkError::Crypto)?;
    if !(1..=4096).contains(&encrypted.len()) {
        return Err(LinkError::Rejected);
    }
    let req = PushRequest {
        device_id,
        ciphertext: b64(&encrypted),
        ttl,
        urgency: urgency.as_str(),
    };
    let url = cfg.endpoint("v1/push/send")?;
    let response = cfg
        .client
        .post(url)
        .bearer_auth(&link.credential)
        .json(&req)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = response.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    // 401 means the computer credential is dead. Check it before reading the
    // body so an oversized 401 cannot be reported as InvalidResponse.
    if status.as_u16() == 401 {
        return Err(LinkError::Unlinked);
    }
    let bytes = read_bounded_body(response, MAX_HTTP_RESPONSE_BYTES).await?;
    if status.is_success() {
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
        return Ok(PushOutcome::Sent {
            status: v["status"].as_u64().unwrap_or(status.as_u16() as u64) as u16,
        });
    }
    let code = parse_code(&bytes);
    // Status 401 already returned above; this is the same refusal named in the body.
    if code.as_deref() == Some("unauthenticated") {
        return Err(LinkError::Unlinked);
    }
    match code.as_deref() {
        Some("push_subscription_gone") => Ok(PushOutcome::SubscriptionGone),
        Some("push_subscription_not_found") | Some("invalid_push_endpoint") => {
            Ok(PushOutcome::Rejected)
        }
        Some("push_delivery_failed") => Err(LinkError::DeliveryFailed),
        _ if status.as_u16() == 410 => Ok(PushOutcome::SubscriptionGone),
        _ if status.as_u16() == 502 => Err(LinkError::DeliveryFailed),
        _ if status.is_client_error() => Err(LinkError::Rejected),
        _ => Err(LinkError::Request),
    }
}
