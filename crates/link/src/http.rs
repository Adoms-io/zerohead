use crate::{
    AccountSession, ComputerKeys, ComputerLink, ConnectConfig, DeviceLogin, LinkError, LoginPoll,
    PollState, PushKeys, PushOutcome, b64,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use web_push_native::{Auth, encrypt as encrypt_web_push, p256::PublicKey};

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
    match parse_code(raw).as_deref() {
        Some("plan_limit_exceeded") => LinkError::PlanLimit,
        Some(_) => LinkError::Rejected,
        None if status == 403 => LinkError::Rejected,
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
    let bytes = res.bytes().await.map_err(|_| LinkError::Request)?;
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
        timing.interval = login.interval.max(1)
    }
    let permitted = timing.next_poll.unwrap_or_else(|| {
        tokio::time::Instant::now() + std::time::Duration::from_secs(timing.interval)
    });
    tokio::time::sleep_until(permitted).await;
    timing.next_poll =
        Some(tokio::time::Instant::now() + std::time::Duration::from_secs(timing.interval));
    let url = cfg.endpoint("api/auth/device/token")?;
    let response=cfg.client.post(url).json(&serde_json::json!({"grant_type":"urn:ietf:params:oauth:grant-type:device_code","device_code":login.device_code,"client_id":"zerohead-server"})).send().await.map_err(|_|LinkError::Request)?;
    let status = response.status();
    let bytes = response.bytes().await.map_err(|_| LinkError::Request)?;
    if status.is_success() {
        let token: TokenResponse =
            serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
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
    let bytes = res.bytes().await.map_err(|_| LinkError::Request)?;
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
    let url = cfg.endpoint(&format!("v1/computers/{}", link.computer_id))?;
    let res = cfg
        .client
        .delete(url)
        .bearer_auth(&session.token)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    let status = res.status();
    let bytes = res.bytes().await.map_err(|_| LinkError::Request)?;
    if status.is_success() {
        Ok(())
    } else {
        Err(map_error(status.as_u16(), &bytes))
    }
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
    let bytes = response.bytes().await.map_err(|_| LinkError::Request)?;
    if status.is_success() {
        let v: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| LinkError::InvalidResponse)?;
        return Ok(PushOutcome::Sent {
            status: v["status"].as_u64().unwrap_or(status.as_u16() as u64) as u16,
        });
    }
    match parse_code(&bytes).as_deref() {
        Some("push_subscription_gone") => Ok(PushOutcome::SubscriptionGone),
        Some("push_subscription_not_found") => Ok(PushOutcome::Rejected),
        _ if status.is_client_error() => Ok(PushOutcome::Rejected),
        _ => Err(map_error(status.as_u16(), &bytes)),
    }
}
