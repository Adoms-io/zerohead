//! Computer process for the local Connect interop run.
//!
//! Prints one JSON object per line on stdout and flushes every line.
//! `device_code` and the computer credential are never printed.
//! `run` links a new computer. `replace` opens a second relay connection
//! from the saved state so the first process is replaced and stops.

use serde::Deserialize;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use url::Url;
use zerohead_link::{
    ComputerKeys, ComputerLink, ConnectConfig, DevicePins, Link, LinkStatus, LoginPoll, PushKeys,
    PushOutcome, Session, Urgency, generate_computer_keys, poll_device_login, register_computer,
    send_push, start_device_login,
};

#[derive(Serialize, Deserialize)]
struct Saved {
    base_url: String,
    link: ComputerLink,
    keys: ComputerKeys,
}

struct MemoryPins {
    inner: Mutex<HashMap<String, Vec<u8>>>,
}

impl DevicePins for MemoryPins {
    fn get(&self, device_id: &str) -> Option<Vec<u8>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(device_id)
            .cloned()
    }

    fn pin(&self, device_id: &str, public_key: &[u8]) {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(device_id.to_owned(), public_key.to_vec());
    }
}

#[derive(Clone)]
struct PushReady {
    device_id: String,
    keys: PushKeys,
}

fn emit(value: serde_json::Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

fn fail(message: &str) -> ! {
    emit(serde_json::json!({"event":"error","message":message}));
    std::process::exit(1);
}

#[tokio::main]
async fn main() {
    if let Err(message) = run().await {
        fail(&message);
    }
}

async fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("run") => {
            let base_url = args.next().ok_or("usage")?;
            let state_path = args.next().ok_or("usage")?;
            if args.next().is_some() {
                return Err("usage".to_owned());
            }
            let url =
                Url::parse(&base_url).map_err(|_| "invalid Connect configuration".to_owned())?;
            let cfg = ConnectConfig::new(url).map_err(|err| err.to_string())?;
            let (link, keys) = link_new_computer(&cfg, &state_path).await?;
            serve(cfg, link, keys).await
        }
        Some("replace") => {
            let state_path = args.next().ok_or("usage")?;
            if args.next().is_some() {
                return Err("usage".to_owned());
            }
            let saved = load_state(&state_path)?;
            let url = Url::parse(&saved.base_url)
                .map_err(|_| "invalid Connect configuration".to_owned())?;
            let cfg = ConnectConfig::new(url).map_err(|err| err.to_string())?;
            serve(cfg, saved.link, saved.keys).await
        }
        _ => Err("usage".to_owned()),
    }
}

async fn link_new_computer(
    cfg: &ConnectConfig,
    state_path: &str,
) -> Result<(ComputerLink, ComputerKeys), String> {
    let login = start_device_login(cfg)
        .await
        .map_err(|err| err.to_string())?;
    emit(serde_json::json!({
        "event": "user_code",
        "user_code": login.user_code,
        "verification_uri": login.verification_uri.as_str(),
    }));
    let session = loop {
        match poll_device_login(cfg, &login)
            .await
            .map_err(|err| err.to_string())?
        {
            LoginPoll::Approved(session) => break session,
            LoginPoll::Pending | LoginPoll::SlowDown => {}
            LoginPoll::Denied => return Err("access denied".to_owned()),
            LoginPoll::Expired => return Err("expired_token".to_owned()),
        }
    };
    let keys = generate_computer_keys();
    let link = register_computer(cfg, &session, "interop", &keys)
        .await
        .map_err(|err| err.to_string())?;
    write_state(state_path, cfg, &link, &keys)?;
    emit(serde_json::json!({
        "event": "registered",
        "computer_id": link.computer_id,
        "user_id": link.user_id,
    }));
    Ok((link, keys))
}

fn write_state(
    path: &str,
    cfg: &ConnectConfig,
    link: &ComputerLink,
    keys: &ComputerKeys,
) -> Result<(), String> {
    let saved = Saved {
        base_url: cfg.base_url.as_str().trim_end_matches('/').to_owned(),
        link: link.clone(),
        keys: keys.clone(),
    };
    if let Some(parent) = PathBuf::from(path).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|err| err.to_string())?;
    serde_json::to_writer(&mut file, &saved).map_err(|err| err.to_string())?;
    file.write_all(b"\n").map_err(|err| err.to_string())?;
    Ok(())
}

fn load_state(path: &str) -> Result<Saved, String> {
    let file = std::fs::File::open(path).map_err(|err| err.to_string())?;
    serde_json::from_reader(file).map_err(|err| err.to_string())
}

async fn serve(
    cfg: ConnectConfig,
    computer: ComputerLink,
    keys: ComputerKeys,
) -> Result<(), String> {
    let pins = Arc::new(MemoryPins {
        inner: Mutex::new(HashMap::new()),
    });
    let push: Arc<Mutex<Option<PushReady>>> = Arc::new(Mutex::new(None));
    let (link, mut sessions) = Link::start(cfg.clone(), computer.clone(), keys, pins);
    let (cmd_tx, mut cmds) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in std::io::BufRead::lines(stdin.lock()) {
            let Ok(line) = line else { break };
            if cmd_tx.send(line).is_err() {
                break;
            }
        }
    });

    let mut announced_online = false;
    let outcome = loop {
        tokio::select! {
            cmd = cmds.recv() => {
                let Some(line) = cmd else { break "stopped"; };
                if handle_command(&cfg, &computer, &push, &line).await? {
                    break "stopped";
                }
            }
            session = sessions.recv() => {
                let Some(session) = session else { break "stopped"; };
                let push_slot = Arc::clone(&push);
                tokio::spawn(async move {
                    if let Err(message) = handle_session(session, push_slot).await {
                        emit(serde_json::json!({"event":"error","message":message}));
                    }
                });
            }
            () = tokio::time::sleep(std::time::Duration::from_millis(200)) => {
                match link.status() {
                    LinkStatus::Online if !announced_online => {
                        announced_online = true;
                        emit(serde_json::json!({"event":"online"}));
                    }
                    LinkStatus::Online => {}
                    LinkStatus::Replaced => {
                        emit(serde_json::json!({"event":"replaced"}));
                        break "replaced";
                    }
                    LinkStatus::Unlinked => {
                        emit(serde_json::json!({"event":"unlinked"}));
                        break "unlinked";
                    }
                    LinkStatus::Connecting | LinkStatus::Offline { .. } => {
                        if announced_online {
                            announced_online = false;
                            emit(serde_json::json!({"event":"offline"}));
                        }
                    }
                }
            }
        }
    };
    link.shutdown().await;
    if outcome == "unlinked" {
        return Err("link was unlinked".to_owned());
    }
    Ok(())
}

async fn handle_command(
    cfg: &ConnectConfig,
    computer: &ComputerLink,
    push: &Mutex<Option<PushReady>>,
    line: &str,
) -> Result<bool, String> {
    #[derive(Deserialize)]
    struct Cmd {
        cmd: String,
        text: Option<String>,
    }
    let cmd: Cmd = serde_json::from_str(line).map_err(|_| "invalid Connect response".to_owned())?;
    match cmd.cmd.as_str() {
        "shutdown" => Ok(true),
        "push" => {
            let text = cmd.text.ok_or("invalid Connect response")?;
            let ready = push
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            let Some(ready) = ready else {
                return Err("push delivery failed".to_owned());
            };
            match send_push(
                cfg,
                computer,
                &ready.device_id,
                &ready.keys,
                text.as_bytes(),
                60,
                Urgency::Normal,
            )
            .await
            {
                Ok(PushOutcome::Sent { status }) => {
                    emit(serde_json::json!({"event":"push","outcome":"sent","status":status}));
                    Ok(false)
                }
                Ok(PushOutcome::SubscriptionGone) => Err("push subscription gone".to_owned()),
                Ok(PushOutcome::Rejected) => Err("Connect rejected the request".to_owned()),
                Err(err) => Err(err.to_string()),
            }
        }
        _ => Err("invalid Connect response".to_owned()),
    }
}

async fn handle_session(
    mut session: Session,
    push: Arc<Mutex<Option<PushReady>>>,
) -> Result<(), String> {
    emit(serde_json::json!({"event":"session","device_id":session.device_id}));
    let notice = serde_json::to_vec(&serde_json::json!({"kind":"notice","body":"ready"}))
        .map_err(|err| err.to_string())?;
    session
        .outgoing
        .send(notice)
        .await
        .map_err(|_| "protocol violation".to_owned())?;
    while let Some(bytes) = session.incoming.recv().await {
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        let kind = value
            .get("kind")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        if kind == "request" {
            let id = value.get("id").and_then(|item| item.as_str()).unwrap_or("");
            let body = value
                .get("body")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let reply = serde_json::to_vec(&serde_json::json!({
                "kind": "response",
                "id": id,
                "body": format!("answer:{body}"),
            }))
            .map_err(|err| err.to_string())?;
            session
                .outgoing
                .send(reply)
                .await
                .map_err(|_| "protocol violation".to_owned())?;
        } else if kind == "push_keys" {
            let endpoint = value
                .get("endpoint")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let p256dh = value
                .get("p256dh")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let auth = value
                .get("auth")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let endpoint =
                Url::parse(endpoint).map_err(|_| "invalid Connect response".to_owned())?;
            let keys = PushKeys {
                endpoint,
                p256dh: p256dh.to_owned(),
                auth: auth.to_owned(),
            };
            *push.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(PushReady {
                device_id: session.device_id.clone(),
                keys,
            });
            emit(serde_json::json!({"event":"push_keys","device_id":session.device_id}));
        }
    }
    Ok(())
}
