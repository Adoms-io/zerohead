use crate::{
    ComputerKeys, ComputerLink, ConnectConfig, DevicePins, LinkError,
    crypto::{AccessPassVerifier, Jwk, PendingSecureChannel, SecureChannel},
    framing::{CloseFrame, Frame, FrameType, MAX_RELAY_PAYLOAD},
};
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest,
        protocol::{CloseFrame as WsCloseFrame, Message, frame::coding::CloseCode},
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkStatus {
    Connecting,
    Online,
    Offline { retry_in: Duration },
    Unlinked,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    VeryLow,
    Low,
    Normal,
    High,
}
impl Urgency {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::VeryLow => "very-low",
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }
}

pub struct Session {
    pub device_id: String,
    pub incoming: mpsc::Receiver<Vec<u8>>,
    pub outgoing: mpsc::Sender<Vec<u8>>,
}

pub struct Link {
    status: Arc<Mutex<LinkStatus>>,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}
impl Link {
    pub fn start(
        cfg: ConnectConfig,
        link: ComputerLink,
        keys: ComputerKeys,
        pins: Arc<dyn DevicePins>,
    ) -> (Self, mpsc::Receiver<Session>) {
        let (sessions_tx, sessions_rx) = mpsc::channel(16);
        let (stop_tx, stop_rx) = watch::channel(false);
        let status = Arc::new(Mutex::new(LinkStatus::Connecting));
        let task = tokio::spawn(link_loop(
            cfg,
            link,
            keys,
            pins,
            sessions_tx,
            status.clone(),
            stop_rx,
        ));
        (
            Self {
                status,
                stop: stop_tx,
                task: Some(task),
            },
            sessions_rx,
        )
    }
    pub fn status(&self) -> LinkStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(LinkStatus::Unlinked)
    }
    pub async fn shutdown(mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

#[derive(Clone, Deserialize)]
struct JwksDoc {
    keys: Vec<Jwk>,
}
#[derive(Deserialize)]
struct MeDoc {
    computer: MeComputer,
}
#[derive(Deserialize)]
struct MeComputer {
    user_id: String,
}
struct LiveSession {
    secure: SecureChannel,
    incoming: mpsc::Sender<Vec<u8>>,
}
enum Outbound {
    Data(u32, Vec<u8>),
    Close(u32),
}

async fn link_loop(
    cfg: ConnectConfig,
    link: ComputerLink,
    keys: ComputerKeys,
    pins: Arc<dyn DevicePins>,
    sessions_tx: mpsc::Sender<Session>,
    status: Arc<Mutex<LinkStatus>>,
    mut stop: watch::Receiver<bool>,
) {
    let verifier = AccessPassVerifier::new();
    let mut backoff = 1u64;
    let mut jwks_refresh_at: Option<Instant> = None;
    let mut cached_jwks: Option<JwksDoc> = None;
    let mut jwks_fetched_at: Option<Instant> = None;
    loop {
        if *stop.borrow() {
            break;
        }
        set_status(&status, LinkStatus::Connecting);
        match connect_once(
            &cfg,
            &link,
            &keys,
            &*pins,
            &sessions_tx,
            &verifier,
            &status,
            &mut cached_jwks,
            &mut jwks_fetched_at,
            &mut jwks_refresh_at,
            &mut stop,
        )
        .await
        {
            Ok(()) => {
                if *stop.borrow() {
                    break;
                }
                backoff = 1;
            }
            Err(LinkError::Unlinked) => {
                set_status(&status, LinkStatus::Unlinked);
                break;
            }
            Err(_) => {
                let jitter = rand::thread_rng().gen_range(0..=(backoff / 4).max(1));
                let delay = Duration::from_secs((backoff + jitter).min(60));
                set_status(&status, LinkStatus::Offline { retry_in: delay });
                tokio::select! {_ = tokio::time::sleep(delay)=>{}, r=stop.changed()=>{if r.is_err()||*stop.borrow(){break}}}
                backoff = (backoff.saturating_mul(2)).min(60);
            }
        }
    }
}
fn set_status(status: &Arc<Mutex<LinkStatus>>, next: LinkStatus) {
    if let Ok(mut s) = status.lock() {
        *s = next
    }
}

#[allow(clippy::too_many_arguments, clippy::map_entry)]
async fn connect_once(
    cfg: &ConnectConfig,
    link: &ComputerLink,
    keys: &ComputerKeys,
    pins: &dyn DevicePins,
    sessions_tx: &mpsc::Sender<Session>,
    verifier: &AccessPassVerifier,
    status: &Arc<Mutex<LinkStatus>>,
    cached_jwks: &mut Option<JwksDoc>,
    jwks_fetched_at: &mut Option<Instant>,
    jwks_refresh_at: &mut Option<Instant>,
    stop: &mut watch::Receiver<bool>,
) -> Result<(), LinkError> {
    let me_url = cfg.endpoint("v1/computers/me")?;
    let me = cfg
        .client
        .get(me_url)
        .bearer_auth(&link.credential)
        .send()
        .await
        .map_err(|_| LinkError::Request)?;
    if me.status().as_u16() == 401 || me.status().as_u16() == 404 {
        return Err(LinkError::Unlinked);
    }
    if !me.status().is_success() {
        return Err(LinkError::Request);
    }
    let me: MeDoc = me.json().await.map_err(|_| LinkError::InvalidResponse)?;
    if me.computer.user_id != link.user_id {
        return Err(LinkError::Unlinked);
    }
    if cached_jwks.is_none()
        || jwks_fetched_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(300))
    {
        let jwks_url = cfg.endpoint(".well-known/jwks.json")?;
        let response = cfg
            .client
            .get(jwks_url)
            .send()
            .await
            .map_err(|_| LinkError::Request)?;
        if !response.status().is_success() {
            return Err(LinkError::Request);
        }
        *cached_jwks = Some(
            response
                .json()
                .await
                .map_err(|_| LinkError::InvalidResponse)?,
        );
        *jwks_fetched_at = Some(Instant::now());
    }
    let mut jwks = cached_jwks.clone().ok_or(LinkError::InvalidResponse)?;
    let mut ws_url = cfg.endpoint("v1/relay/computer")?;
    match ws_url.scheme() {
        "https" => ws_url
            .set_scheme("wss")
            .map_err(|_| LinkError::InvalidConfiguration)?,
        "http" => ws_url
            .set_scheme("ws")
            .map_err(|_| LinkError::InvalidConfiguration)?,
        _ => return Err(LinkError::InvalidConfiguration),
    }
    let mut req = ws_url
        .as_str()
        .into_client_request()
        .map_err(|_| LinkError::InvalidConfiguration)?;
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {}", link.credential)
            .parse()
            .map_err(|_| LinkError::InvalidConfiguration)?,
    );
    let (socket, _) = match connect_async(req).await {
        Ok(v) => v,
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) if response.status() == 401 => {
            return Err(LinkError::Unlinked);
        }
        Err(_) => return Err(LinkError::Request),
    };
    let (mut sink, mut stream) = socket.split();
    set_status(status, LinkStatus::Online);
    let (out_tx, mut out_rx) = mpsc::channel::<Outbound>(64);
    let mut live: HashMap<u32, LiveSession> = HashMap::new();
    let mut expect_open: HashMap<u32, String> = HashMap::new();
    loop {
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    let close = WsCloseFrame { code: CloseCode::Normal, reason: "normal_closure".into() };
                    let _ = sink.send(Message::Close(Some(close))).await;
                    return Ok(());
                }
            }
            outbound = out_rx.recv() => {
                if let Some(command) = outbound {
                    match command {
                        Outbound::Data(conn, payload) => {
                            if let Some(session) = live.get_mut(&conn) {
                                match session.secure.seal_computer_message(&payload) {
                                    Ok(encrypted) => {
                                        let frame = Frame { kind: FrameType::Data, conn_id: conn, payload: encrypted };
                                        sink.send(Message::Binary(frame.encode()?.into())).await.map_err(|_| LinkError::Request)?;
                                    }
                                    Err(_) => {
                                        send_close(&mut sink, conn, 4400, "decryption_failed").await?;
                                        live.remove(&conn);
                                    }
                                }
                            }
                        }
                        Outbound::Close(conn) => {
                            if live.remove(&conn).is_some() {
                                send_close(&mut sink, conn, 1000, "normal_closure").await?;
                            }
                        }
                    }
                }
            }
            incoming = stream.next() => {
                let Some(message) = incoming else { return Err(LinkError::Request) };
                let message = message.map_err(|_| LinkError::Request)?;
                match message {
                    Message::Text(text) if text == "ping" => {
                        sink.send(Message::Text("pong".into())).await.map_err(|_| LinkError::Request)?;
                    }
                    Message::Text(_) => {
                        close_ws(&mut sink, 1003, "unsupported_data").await?;
                        return Err(LinkError::Protocol);
                    }
                    Message::Ping(payload) => {
                        sink.send(Message::Pong(payload)).await.map_err(|_| LinkError::Request)?;
                    }
                    Message::Close(frame) => {
                        if frame.is_some_and(|frame| u16::from(frame.code) == 4003 || u16::from(frame.code) == 1008) {
                            return Err(LinkError::Unlinked);
                        }
                        return Err(LinkError::Request);
                    }
                    Message::Binary(bytes) => {
                        if bytes.len() > 5 + MAX_RELAY_PAYLOAD {
                            close_ws(&mut sink, 1009, "message_too_big").await?;
                            return Err(LinkError::Protocol);
                        }
                        let frame = match Frame::decode(&bytes) {
                            Ok(frame) => frame,
                            Err(_) => {
                                close_ws(&mut sink, 1002, "protocol_error").await?;
                                return Err(LinkError::Protocol);
                            }
                        };
                        match frame.kind {
                            FrameType::Open => {
                                if live.contains_key(&frame.conn_id) || expect_open.contains_key(&frame.conn_id) {
                                    close_ws(&mut sink, 1002, "protocol_error").await?;
                                    return Err(LinkError::Protocol);
                                }
                                let device_id = match String::from_utf8(frame.payload) {
                                    Ok(id) if !id.is_empty() => id,
                                    _ => {
                                        close_ws(&mut sink, 1002, "protocol_error").await?;
                                        return Err(LinkError::Protocol);
                                    }
                                };
                                expect_open.insert(frame.conn_id, device_id);
                            }
                            FrameType::Close => {
                                live.remove(&frame.conn_id);
                                expect_open.remove(&frame.conn_id);
                            }
                            FrameType::Data => {
                                if !live.contains_key(&frame.conn_id) {
                                    let Some(device_id) = expect_open.remove(&frame.conn_id) else {
                                        close_ws(&mut sink, 1002, "protocol_error").await?;
                                        return Err(LinkError::Protocol);
                                    };
                                    match establish(&frame.payload, &device_id, cfg, link, keys, pins, verifier).await {
                                        Ok((pending, plaintext, public_key)) => {
                                            let parsed: serde_json::Value = match serde_json::from_slice(&plaintext) {
                                                Ok(value) => value,
                                                Err(_) => {
                                                    send_close(&mut sink, frame.conn_id, 4401, "unauthorized").await?;
                                                    continue;
                                                }
                                            };
                                            let Some(pass) = parsed["access_pass"].as_str().filter(|pass| !pass.is_empty()) else {
                                                send_close(&mut sink, frame.conn_id, 4401, "unauthorized").await?;
                                                continue;
                                            };
                                            let device_hash = crate::crypto::hash_b64(&public_key);
                                            let bindings = crate::AccessPassBindings {
                                                expected_issuer: cfg.base_url.as_str().trim_end_matches('/'),
                                                expected_computer_id: &link.computer_id,
                                                expected_user_id: &link.user_id,
                                                expected_device_id: &device_id,
                                                expected_device_pub_hash: &device_hash,
                                            };
                                            if unknown_kid(pass, &jwks.keys) && jwks_refresh_at.is_none_or(|time| time.elapsed() >= Duration::from_secs(60)) {
                                                *jwks_refresh_at = Some(Instant::now());
                                                let refresh_url = cfg.endpoint(".well-known/jwks.json")?;
                                                if let Ok(response) = cfg.client.get(refresh_url).send().await
                                                    && response.status().is_success()
                                                    && let Ok(updated) = response.json::<JwksDoc>().await
                                                {
                                                    jwks = updated.clone();
                                                    *cached_jwks = Some(updated);
                                                    *jwks_fetched_at = Some(Instant::now());
                                                }
                                            }
                                            if verifier.verify(pass, &jwks.keys, &bindings, unix_now(), 0).is_err() {
                                                send_close(&mut sink, frame.conn_id, 4401, "unauthorized").await?;
                                                continue;
                                            }
                                            if pins.get(&device_id).is_some_and(|pinned| pinned != public_key) {
                                                send_close(&mut sink, frame.conn_id, 4401, "unauthorized").await?;
                                                continue;
                                            }
                                            if pins.get(&device_id).is_none() {
                                                pins.pin(&device_id, &public_key);
                                            }
                                            let secure = match pending.finish() {
                                                Ok(secure) => secure,
                                                Err(_) => {
                                                    send_close(&mut sink, frame.conn_id, 4400, "decryption_failed").await?;
                                                    continue;
                                                }
                                            };
                                            let (incoming_tx, incoming_rx) = mpsc::channel(32);
                                            let (outgoing_tx, mut outgoing_rx) = mpsc::channel::<Vec<u8>>(32);
                                            let bridge = out_tx.clone();
                                            let conn = frame.conn_id;
                                            tokio::spawn(async move {
                                                while let Some(data) = outgoing_rx.recv().await {
                                                    if bridge.send(Outbound::Data(conn, data)).await.is_err() { return; }
                                                }
                                                let _ = bridge.send(Outbound::Close(conn)).await;
                                            });
                                            let session = crate::Session { device_id: device_id.clone(), incoming: incoming_rx, outgoing: outgoing_tx };
                                            let _ = sessions_tx.send(session).await;
                                            live.insert(frame.conn_id, LiveSession { secure, incoming: incoming_tx });
                                        }
                                        Err(_) => send_close(&mut sink, frame.conn_id, 4400, "decryption_failed").await?,
                                    }
                                } else if let Some(session) = live.get_mut(&frame.conn_id) {
                                    match session.secure.open_device_message(&frame.payload) {
                                        Ok(plaintext) => {
                                            if session.incoming.send(plaintext).await.is_err() {
                                                send_close(&mut sink, frame.conn_id, 1000, "normal_closure").await?;
                                                live.remove(&frame.conn_id);
                                            }
                                        }
                                        Err(_) => {
                                            send_close(&mut sink, frame.conn_id, 4400, "decryption_failed").await?;
                                            live.remove(&frame.conn_id);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn establish(
    frame: &[u8],
    device_id: &str,
    cfg: &ConnectConfig,
    link: &ComputerLink,
    keys: &ComputerKeys,
    pins: &dyn DevicePins,
    _verifier: &AccessPassVerifier,
) -> Result<(PendingSecureChannel, Vec<u8>, Vec<u8>), LinkError> {
    let _ = (device_id, cfg, pins);
    SecureChannel::open_handshake(keys, &link.computer_id, frame)
}
async fn send_close<S>(sink: &mut S, conn: u32, code: u16, reason: &str) -> Result<(), LinkError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let frame = Frame {
        kind: FrameType::Close,
        conn_id: conn,
        payload: CloseFrame {
            code,
            reason: reason.into(),
        }
        .encode()?,
    };
    sink.send(Message::Binary(frame.encode()?.into()))
        .await
        .map_err(|_| LinkError::Request)
}
async fn close_ws<S>(sink: &mut S, code: u16, reason: &str) -> Result<(), LinkError>
where
    S: futures_util::Sink<Message> + Unpin,
{
    let code = match code {
        1000 => CloseCode::Normal,
        1002 => CloseCode::Protocol,
        1003 => CloseCode::Unsupported,
        1009 => CloseCode::Size,
        c => CloseCode::Library(c),
    };
    sink.send(Message::Close(Some(WsCloseFrame {
        code,
        reason: reason.into(),
    })))
    .await
    .map_err(|_| LinkError::Request)
}
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn unknown_kid(token: &str, keys: &[Jwk]) -> bool {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let Some(header) = token.split('.').next() else {
        return false;
    };
    let Ok(bytes) = URL_SAFE_NO_PAD.decode(header) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let Some(kid) = v["kid"].as_str() else {
        return false;
    };
    !keys.iter().any(|key| key.kid == kid)
}
