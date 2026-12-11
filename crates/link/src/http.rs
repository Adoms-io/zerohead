use crate::{
    AccessPass, AccountInfo, AccountSession, ComputerKeys, ComputerLink, ConnectConfig, DeviceKeys,
    DeviceLink, DeviceLogin, LinkError, LoginPoll, PairingCode, PairingOutcome, PairingProgress,
    PollState, PushKeys, PushOutcome, RegisteredDevice, b64,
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

pub(crate) fn percent_encode_path_segment(segment: &str) -> String {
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
        Some(code @ ("rate_limited" | "too_many_paired_devices")) => {
            LinkError::Refused(code.to_owned())
        }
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

// Signing in for the owner, from the computer's own server (a browser is not involved).

#[derive(Deserialize)]
struct SignInResponse {
    token: Option<String>,
}

/// Better Auth answers `{"message", "code"}` where the other routes answer `{"error": {...}}`.
fn account_error(status: u16, raw: &[u8]) -> LinkError {
    if status >= 500 || (300..400).contains(&status) {
        return LinkError::Request;
    }
    let code = serde_json::from_slice::<serde_json::Value>(raw)
        .ok()
        .and_then(|value| value["code"].as_str().map(str::to_owned))
        // Only the service's own codes: all capitals, digits and underscores.
        .filter(|code| {
            !code.is_empty()
                && code.len() <= 64
                && code
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        });
    match code {
        Some(code) => LinkError::Refused(code),
        None if status == 429 => LinkError::Refused("rate_limited".to_owned()),
        None => LinkError::Rejected,
    }
}

async fn account_session(
    cfg: &ConnectConfig,
    path: &str,
    body: serde_json::Value,
) -> Result<AccountSession, LinkError> {
    let url = cfg.endpoint(path)?;
    // A client that is not a browser sends no `Origin`, no cookie and no Fetch Metadata header,
    // which is what the service takes for the computer itself (PROTOCOL.md §3.1).
    let response = cfg
        .client
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = response.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    let bytes = read_bounded_body(response, MAX_HTTP_RESPONSE_BYTES).await?;
    if !status.is_success() {
        return Err(account_error(status.as_u16(), &bytes));
    }
    let answer: SignInResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    match answer.token {
        Some(token) if !token.trim().is_empty() => Ok(AccountSession {
            token,
            expires_in: 604_800,
        }),
        _ => Err(LinkError::InvalidResponse),
    }
}

/// `POST /api/auth/sign-in/email`. The password is sent once and kept nowhere.
pub async fn sign_in_with_password(
    cfg: &ConnectConfig,
    email: &str,
    password: &str,
) -> Result<AccountSession, LinkError> {
    account_session(
        cfg,
        "api/auth/sign-in/email",
        serde_json::json!({"email": email, "password": password}),
    )
    .await
}

/// `POST /api/auth/sign-up/email`. The password is sent once and kept nowhere.
///
/// `marketing_opt_in` is the box "Email me news about zerohead" (PROTOCOL.md §13). It is sent
/// only when it was ticked: a service that does not know the field, and one that does, both read
/// a sign-up without it as "no". A tick is only a request; the service asks the address to
/// confirm it.
pub async fn sign_up_with_password(
    cfg: &ConnectConfig,
    name: &str,
    email: &str,
    password: &str,
    marketing_opt_in: bool,
) -> Result<AccountSession, LinkError> {
    let mut body = serde_json::json!({"name": name, "email": email, "password": password});
    if marketing_opt_in {
        body["marketing_opt_in"] = serde_json::Value::Bool(true);
    }
    account_session(cfg, "api/auth/sign-up/email", body).await
}

// Pairing by code (PROTOCOL.md §10.1), with the computer's credential.

async fn computer_call(
    cfg: &ConnectConfig,
    link: &ComputerLink,
    method: reqwest::Method,
    path: &str,
) -> Result<Vec<u8>, LinkError> {
    let url = cfg.endpoint(path)?;
    let response = cfg
        .client
        .request(method, url)
        .bearer_auth(&link.credential)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = response.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    if status.as_u16() == 401 {
        return Err(LinkError::Unlinked);
    }
    let bytes = read_bounded_body(response, MAX_HTTP_RESPONSE_BYTES).await?;
    if status.is_success() {
        Ok(bytes)
    } else if status.as_u16() == 404 {
        Err(LinkError::Rejected)
    } else {
        Err(map_error(status.as_u16(), &bytes))
    }
}

#[derive(Deserialize)]
struct PairingCodeResponse {
    pairing: PairingCode,
}

/// `POST /v1/computers/me/pairing-codes`: a new code. Earlier unused ones stop working.
pub async fn create_pairing_code(
    cfg: &ConnectConfig,
    link: &ComputerLink,
) -> Result<PairingCode, LinkError> {
    let bytes = computer_call(
        cfg,
        link,
        reqwest::Method::POST,
        "v1/computers/me/pairing-codes",
    )
    .await?;
    let created: PairingCodeResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    if created.pairing.id.is_empty() || created.pairing.code.is_empty() {
        return Err(LinkError::InvalidResponse);
    }
    Ok(created.pairing)
}

#[derive(Deserialize)]
struct PairingProgressResponse {
    pairing: PairingProgress,
}

/// `GET /v1/computers/me/pairing-codes/:id`. `Rejected` when the service does not know the code.
pub async fn pairing_status(
    cfg: &ConnectConfig,
    link: &ComputerLink,
    id: &str,
) -> Result<PairingProgress, LinkError> {
    let path = format!(
        "v1/computers/me/pairing-codes/{}",
        percent_encode_path_segment(id)
    );
    let bytes = computer_call(cfg, link, reqwest::Method::GET, &path).await?;
    let progress: PairingProgressResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    Ok(progress.pairing)
}

/// `DELETE /v1/computers/me/pairing-codes/:id`: the code stops working.
pub async fn cancel_pairing_code(
    cfg: &ConnectConfig,
    link: &ComputerLink,
    id: &str,
) -> Result<(), LinkError> {
    let path = format!(
        "v1/computers/me/pairing-codes/{}",
        percent_encode_path_segment(id)
    );
    computer_call(cfg, link, reqwest::Method::DELETE, &path).await?;
    Ok(())
}

/// `DELETE /v1/computers/me/devices/:id`: removes a device paired to this computer, so its
/// credential stops working. `Ok(false)` when it is not one of this computer's paired devices.
pub async fn remove_paired_device(
    cfg: &ConnectConfig,
    link: &ComputerLink,
    device_id: &str,
) -> Result<bool, LinkError> {
    let path = format!(
        "v1/computers/me/devices/{}",
        percent_encode_path_segment(device_id)
    );
    match computer_call(cfg, link, reqwest::Method::DELETE, &path).await {
        Ok(_) => Ok(true),
        Err(LinkError::Rejected) => Ok(false),
        Err(error) => Err(error),
    }
}

#[derive(Deserialize)]
struct HookResponse {
    hook: crate::HookAddress,
}

/// `POST /v1/computers/me/hook`: the computer's hook address, made new (PROTOCOL.md §12.1). The
/// old one stops working at once; deliveries already queued stay.
pub async fn create_hook(
    cfg: &ConnectConfig,
    link: &ComputerLink,
) -> Result<crate::HookAddress, LinkError> {
    let bytes = computer_call(cfg, link, reqwest::Method::POST, "v1/computers/me/hook").await?;
    let created: HookResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    let url = url::Url::parse(created.hook.url()).map_err(|_| LinkError::InvalidResponse)?;
    if url.origin() != cfg.base_url.origin() {
        return Err(LinkError::InvalidResponse);
    }
    Ok(created.hook)
}

/// `DELETE /v1/computers/me/hook`: no address any more, and nothing queued. `false` when there
/// was none.
pub async fn delete_hook(cfg: &ConnectConfig, link: &ComputerLink) -> Result<bool, LinkError> {
    let bytes = computer_call(cfg, link, reqwest::Method::DELETE, "v1/computers/me/hook").await?;
    let answer: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    Ok(answer["removed"].as_bool().unwrap_or(false))
}

/// `POST /v1/computers/me/hooks/whatsapp`: creates a separate WhatsApp Cloud API hook address
/// (`PROTOCOL.md` §12.6) without overwriting the computer's Composio hook.
pub async fn create_whatsapp_hook(
    cfg: &ConnectConfig,
    link: &ComputerLink,
    verify_token: &str,
) -> Result<crate::HookAddress, LinkError> {
    let url = cfg.endpoint("v1/computers/me/hooks/whatsapp")?;
    let res = cfg
        .client
        .post(url)
        .bearer_auth(&link.credential)
        .json(&serde_json::json!({ "verify_token": verify_token }))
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
    let created: HookResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    let parsed = url::Url::parse(created.hook.url()).map_err(|_| LinkError::InvalidResponse)?;
    if parsed.origin() != cfg.base_url.origin() {
        return Err(LinkError::InvalidResponse);
    }
    Ok(created.hook)
}

/// `DELETE /v1/computers/me/hooks/whatsapp`: removes the computer's WhatsApp hook without
/// disturbing Composio's hook.
pub async fn delete_whatsapp_hook(
    cfg: &ConnectConfig,
    link: &ComputerLink,
) -> Result<bool, LinkError> {
    let bytes = computer_call(
        cfg,
        link,
        reqwest::Method::DELETE,
        "v1/computers/me/hooks/whatsapp",
    )
    .await?;
    let answer: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    Ok(answer["removed"].as_bool().unwrap_or(false))
}

impl PairingOutcome {
    /// Whether the code can still be used.
    pub fn is_open(self) -> bool {
        self == Self::Pending
    }
}

// Code-paired device routes (PROTOCOL.md §4.5, §10.2, §10.3).

fn map_device_error(status: u16, raw: &[u8]) -> LinkError {
    if status >= 500 || (300..400).contains(&status) {
        return LinkError::Request;
    }
    if status == 401 {
        return LinkError::Unlinked;
    }
    match parse_code(raw).as_deref() {
        Some("unauthenticated") => LinkError::Unlinked,
        Some(
            code @ ("invalid_pairing_code"
            | "too_many_paired_devices"
            | "rate_limited"
            | "computer_not_found"
            | "device_not_found"
            | "device_not_registered"),
        ) => LinkError::Refused(code.to_owned()),
        Some(_) => LinkError::Rejected,
        None if (400..500).contains(&status) => LinkError::Rejected,
        _ => LinkError::Request,
    }
}

#[derive(Deserialize)]
struct RedeemDeviceRecord {
    id: String,
    #[serde(default)]
    computer_id: Option<String>,
}

#[derive(Deserialize)]
struct RedeemComputerRecord {
    id: String,
    name: String,
    public_key: String,
}

#[derive(Deserialize)]
struct RedeemResponse {
    device: RedeemDeviceRecord,
    computer: RedeemComputerRecord,
    credential: Option<String>,
}

/// `POST /v1/pairing/redeem`: redeems a computer's pairing code with this device's public key
/// (PROTOCOL.md §10.2). Sends no browser headers so Connect returns the `zhd_...` device
/// credential in the response body.
pub async fn redeem_pairing_code(
    cfg: &ConnectConfig,
    code: &str,
    name: &str,
    keys: &DeviceKeys,
) -> Result<DeviceLink, LinkError> {
    crate::crypto::validate_p256_public_key(&keys.public_key)?;
    let url = cfg.endpoint("v1/pairing/redeem")?;
    let res = cfg
        .client
        .post(url)
        .json(&serde_json::json!({
            "code": code,
            "name": name,
            "public_key": b64(&keys.public_key),
        }))
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    if status.is_redirection() {
        return Err(LinkError::Request);
    }
    let bytes = read_bounded_body(res, MAX_HTTP_RESPONSE_BYTES).await?;
    if !status.is_success() {
        return Err(map_device_error(status.as_u16(), &bytes));
    }
    let parsed: RedeemResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    let credential = parsed
        .credential
        .filter(|c| !c.trim().is_empty())
        .ok_or(LinkError::InvalidResponse)?;
    if parsed.device.id.is_empty() || parsed.computer.id.is_empty() {
        return Err(LinkError::InvalidResponse);
    }
    if let Some(ref dev_computer_id) = parsed.device.computer_id
        && dev_computer_id != &parsed.computer.id
    {
        return Err(LinkError::InvalidResponse);
    }
    let computer_public_key = URL_SAFE_NO_PAD
        .decode(&parsed.computer.public_key)
        .map_err(|_| LinkError::InvalidResponse)?;
    crate::crypto::validate_p256_public_key(&computer_public_key)
        .map_err(|_| LinkError::InvalidResponse)?;
    Ok(DeviceLink {
        device_id: parsed.device.id,
        computer_id: parsed.computer.id,
        computer_name: parsed.computer.name,
        computer_public_key,
        credential,
    })
}

#[derive(Deserialize)]
struct AccessPassResponse {
    token: String,
    expires_at: i64,
    computer_id: String,
    computer_public_key: String,
    device_id: String,
}

/// `POST /v1/computers/:computerId/access-pass`: fetches a fresh 60-second single-use access
/// pass using a code-paired device credential (PROTOCOL.md §4.5, §10.3).
pub async fn fetch_access_pass(
    cfg: &ConnectConfig,
    link: &DeviceLink,
) -> Result<AccessPass, LinkError> {
    if link.computer_id.is_empty() || link.device_id.is_empty() || link.credential.is_empty() {
        return Err(LinkError::InvalidConfiguration);
    }
    let encoded_id = percent_encode_path_segment(&link.computer_id);
    let url = cfg.endpoint(&format!("v1/computers/{encoded_id}/access-pass"))?;
    let res = cfg
        .client
        .post(url)
        .bearer_auth(&link.credential)
        .json(&serde_json::json!({ "device_id": link.device_id }))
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
        return Err(map_device_error(status.as_u16(), &bytes));
    }
    let parsed: AccessPassResponse =
        serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
    if parsed.token.trim().is_empty()
        || parsed.computer_id.is_empty()
        || parsed.device_id.is_empty()
    {
        return Err(LinkError::InvalidResponse);
    }
    let computer_public_key = URL_SAFE_NO_PAD
        .decode(&parsed.computer_public_key)
        .map_err(|_| LinkError::InvalidResponse)?;
    Ok(AccessPass {
        token: parsed.token,
        expires_at: parsed.expires_at,
        computer_id: parsed.computer_id,
        computer_public_key,
        device_id: parsed.device_id,
    })
}

/// `DELETE /v1/devices/me`: removes this code-paired device at the service (PROTOCOL.md §10.2).
/// `Ok` also when the service returns `401` (already removed or computer unlinked).
pub async fn delete_paired_device_self(
    cfg: &ConnectConfig,
    link: &DeviceLink,
) -> Result<(), LinkError> {
    if link.credential.is_empty() {
        return Err(LinkError::InvalidConfiguration);
    }
    let url = cfg.endpoint("v1/devices/me")?;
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
        Err(map_device_error(status.as_u16(), &bytes))
    }
}
