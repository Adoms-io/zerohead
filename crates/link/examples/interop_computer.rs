//! The computer in the local Connect end-to-end run (`pnpm --dir connect interop`).
//!
//! Usage: `interop_computer <connect-url>`. It links itself through the
//! device-code flow, then serves sessions until told to stop.
//!
//! It reports one JSON object per line on stdout and takes one JSON command per
//! line on stdin. The account token, the computer credential and the private
//! key are never printed.
//!
//! Events: `user_code`, `registered`, `link_failed`, `status`, `session`,
//! `push_keys`, `push`.
//! Commands: `say` (send a message nobody asked for to every session), `flood` (send `count`
//! messages to every session as fast as the link takes them, then report `flooded`), `push`,
//! `second_link` (open a second relay connection as the same computer),
//! `shutdown`.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use url::Url;
use zerohead_link::{
    ComputerKeys, ComputerLink, ConnectConfig, DevicePins, Link, LinkStatus, LoginPoll, PushKeys,
    PushOutcome, Session, Urgency, generate_computer_keys, poll_device_login, register_computer,
    send_push, start_device_login,
};

#[derive(Default)]
struct MemoryPins(Mutex<HashMap<String, Vec<u8>>>);

impl DevicePins for MemoryPins {
    fn get(&self, device_id: &str) -> Option<Vec<u8>> {
        self.0.lock().ok()?.get(device_id).cloned()
    }

    fn pin(&self, device_id: &str, public_key: &[u8]) {
        if let Ok(mut pins) = self.0.lock() {
            pins.insert(device_id.to_owned(), public_key.to_vec());
        }
    }

    fn is_refused(&self, _: &str) -> bool {
        false
    }
}

/// What every session shares: who to tell when the computer speaks on its own,
/// and where to push.
#[derive(Default)]
struct Shared {
    speakers: Mutex<Vec<mpsc::Sender<Vec<u8>>>>,
    push: Mutex<Option<(String, PushKeys)>>,
}

fn emit(value: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn status_name(status: &LinkStatus) -> &'static str {
    match status {
        LinkStatus::Connecting => "connecting",
        LinkStatus::Online => "online",
        LinkStatus::Offline { .. } => "offline",
        LinkStatus::Unlinked => "unlinked",
        LinkStatus::Replaced => "replaced",
    }
}

#[tokio::main]
async fn main() {
    let Some(base_url) = std::env::args().nth(1) else {
        eprintln!("usage: interop_computer <connect-url>");
        std::process::exit(2);
    };
    if let Err(error) = run(&base_url).await {
        emit(json!({"event": "error", "error": error}));
        std::process::exit(1);
    }
}

async fn run(base_url: &str) -> Result<(), String> {
    let url = Url::parse(base_url).map_err(|err| err.to_string())?;
    let cfg = ConnectConfig::new(url).map_err(|err| err.to_string())?;

    let login = start_device_login(&cfg)
        .await
        .map_err(|err| err.to_string())?;
    emit(json!({
        "event": "user_code",
        "user_code": login.user_code,
        "verification_uri": login.verification_uri.as_str(),
    }));
    let account = loop {
        match poll_device_login(&cfg, &login)
            .await
            .map_err(|err| err.to_string())?
        {
            LoginPoll::Approved(account) => break account,
            LoginPoll::Pending | LoginPoll::SlowDown => {}
            LoginPoll::Denied => return Err("the sign-in was denied".to_owned()),
            LoginPoll::Expired => return Err("the sign-in expired".to_owned()),
        }
    };
    let keys = generate_computer_keys();
    let computer = match register_computer(&cfg, &account, "interop computer", &keys).await {
        Ok(computer) => computer,
        Err(err) => {
            // Reported as an event so the run can assert the exact refusal.
            emit(json!({"event": "link_failed", "error": err.to_string()}));
            return Ok(());
        }
    };
    drop(account);
    emit(json!({
        "event": "registered",
        "computer_id": computer.computer_id,
        "user_id": computer.user_id,
        "public_key": hex(&keys.public_key),
    }));

    serve(cfg, computer, keys).await
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn serve(
    cfg: ConnectConfig,
    computer: ComputerLink,
    keys: ComputerKeys,
) -> Result<(), String> {
    let pins: Arc<dyn DevicePins> = Arc::new(MemoryPins::default());
    let shared = Arc::new(Shared::default());
    let (session_tx, mut sessions) = mpsc::channel::<(usize, Session)>(16);

    let start = |number: usize| {
        let (link, mut accepted) =
            Link::start(cfg.clone(), computer.clone(), keys.clone(), pins.clone());
        let forward = session_tx.clone();
        tokio::spawn(async move {
            while let Some(session) = accepted.recv().await {
                if forward.send((number, session)).await.is_err() {
                    return;
                }
            }
        });
        link
    };
    let mut links = vec![(start(1), "")];

    let (command_tx, mut commands) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if command_tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut ticker = tokio::time::interval(Duration::from_millis(50));
    let mut session_count = 0u32;
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                for (index, (link, last)) in links.iter_mut().enumerate() {
                    let now = status_name(&link.status());
                    if now != *last {
                        *last = now;
                        emit(json!({"event": "status", "link": index + 1, "status": now}));
                    }
                }
            }
            Some((link, session)) = sessions.recv() => {
                session_count += 1;
                emit(json!({
                    "event": "session",
                    "session": session_count,
                    "link": link,
                    "device_id": session.device_id,
                }));
                tokio::spawn(serve_session(session, shared.clone()));
            }
            command = commands.recv() => {
                let Some(line) = command else { break };
                let command: Value = serde_json::from_str(&line).map_err(|err| err.to_string())?;
                let text = command["text"].as_str().unwrap_or_default();
                match command["cmd"].as_str() {
                    Some("say") => {
                        let message = json!({"kind": "notice", "text": text}).to_string();
                        let speakers = shared.speakers.lock().map_err(|err| err.to_string())?.clone();
                        for speaker in speakers {
                            let _ = speaker.send(message.clone().into_bytes()).await;
                        }
                    }
                    Some("flood") => {
                        let count = command["count"].as_u64().unwrap_or(0);
                        let speakers = shared.speakers.lock().map_err(|err| err.to_string())?.clone();
                        tokio::spawn(async move {
                            for n in 0..count {
                                let message = json!({"kind": "flood", "n": n}).to_string();
                                for speaker in &speakers {
                                    let _ = speaker.send(message.clone().into_bytes()).await;
                                }
                            }
                            emit(json!({"event": "flooded", "count": count}));
                        });
                    }
                    Some("push") => push(&cfg, &computer, &shared, text).await,
                    Some("second_link") => links.push((start(links.len() + 1), "")),
                    Some("shutdown") => break,
                    _ => return Err(format!("unknown command: {line}")),
                }
            }
        }
    }
    for (link, _) in links {
        link.shutdown().await;
    }
    Ok(())
}

async fn push(cfg: &ConnectConfig, computer: &ComputerLink, shared: &Shared, text: &str) {
    let target = shared.push.lock().ok().and_then(|slot| slot.clone());
    let Some((device_id, keys)) = target else {
        emit(json!({"event": "push", "outcome": "no_push_keys"}));
        return;
    };
    let outcome = send_push(
        cfg,
        computer,
        &device_id,
        &keys,
        text.as_bytes(),
        60,
        Urgency::High,
    )
    .await;
    emit(match outcome {
        Ok(PushOutcome::Sent { status }) => {
            json!({"event": "push", "outcome": "sent", "status": status})
        }
        Ok(PushOutcome::SubscriptionGone) => json!({"event": "push", "outcome": "gone"}),
        Ok(PushOutcome::Rejected) => json!({"event": "push", "outcome": "rejected"}),
        Err(err) => json!({"event": "push", "outcome": "error", "error": err.to_string()}),
    });
}

/// Answers each request, and remembers the push keys a device sends.
async fn serve_session(mut session: Session, shared: Arc<Shared>) {
    if let Ok(mut speakers) = shared.speakers.lock() {
        speakers.retain(|speaker| !speaker.is_closed());
        speakers.push(session.outgoing.clone());
    }
    while let Some(bytes) = session.incoming.recv().await {
        let Ok(message) = serde_json::from_slice::<Value>(&bytes) else {
            // Not JSON: send the same bytes back, so a run can try the largest message.
            if session.outgoing.send(bytes).await.is_err() {
                return;
            }
            continue;
        };
        let field = |name: &str| message[name].as_str().unwrap_or_default().to_owned();
        match message["kind"].as_str() {
            Some("request") => {
                let answer = json!({
                    "kind": "answer",
                    "id": field("id"),
                    "text": format!("answer:{}", field("text")),
                });
                if session
                    .outgoing
                    .send(answer.to_string().into_bytes())
                    .await
                    .is_err()
                {
                    return;
                }
            }
            Some("push_keys") => {
                let Ok(endpoint) = Url::parse(&field("endpoint")) else {
                    continue;
                };
                let keys = PushKeys {
                    endpoint,
                    p256dh: field("p256dh"),
                    auth: field("auth"),
                };
                if let Ok(mut slot) = shared.push.lock() {
                    *slot = Some((session.device_id.clone(), keys));
                }
                emit(json!({"event": "push_keys", "device_id": session.device_id}));
            }
            _ => {}
        }
    }
}
