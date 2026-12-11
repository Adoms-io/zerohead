//! `zerohead chat`: manage chat-app bridges (Telegram, Slack, WhatsApp) from the CLI
//! (`plan/35` §6.3) so headless servers can inspect status, set up Telegram, or unpair a channel.

use std::io::{IsTerminal as _, Write as _};
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use clap::Subcommand;
use zerohead_connectors::{Secret, SecretKey, seal};
use zerohead_core::{ChatPlatform, enum_str, now_ms};
use zerohead_store::{CHAT_PAIR_CODE_LIFETIME_MS, Store, generate_chat_pair_code};

#[derive(Subcommand)]
pub enum ChatAction {
    /// Show the status of Telegram, Slack, and WhatsApp bridges.
    Status,
    /// Generate a new one-time `/pair <CODE>` for a configured channel.
    Pair {
        /// Platform: telegram, slack, or whatsapp.
        platform: String,
    },
    /// Unpair the bound chat account on a channel without removing credentials.
    Unpair {
        /// Platform: telegram, slack, or whatsapp.
        platform: String,
    },
    /// Remove saved credentials and stop a channel.
    Remove {
        /// Platform: telegram, slack, or whatsapp.
        platform: String,
    },
    /// Telegram BotFather setup for headless installs.
    Telegram {
        #[command(subcommand)]
        action: TelegramAction,
    },
}

#[derive(Subcommand)]
pub enum TelegramAction {
    /// Prompt for a BotFather token on stdin, verify it, seal under connector.key, and print a `/pair <CODE>`.
    Setup,
}

fn parse_platform(raw: &str) -> Result<ChatPlatform> {
    ChatPlatform::from_str_name(&raw.trim().to_ascii_lowercase()).ok_or_else(|| {
        anyhow::anyhow!("unknown platform `{raw}` (use telegram, slack, or whatsapp)")
    })
}

pub fn run(home: &Path, action: ChatAction) -> Result<()> {
    match action {
        ChatAction::Status => status(home),
        ChatAction::Pair { platform } => pair(home, parse_platform(&platform)?),
        ChatAction::Unpair { platform } => unpair(home, parse_platform(&platform)?),
        ChatAction::Remove { platform } => remove(home, parse_platform(&platform)?),
        ChatAction::Telegram { action } => match action {
            TelegramAction::Setup => telegram_setup(home),
        },
    }
}

fn status(home: &Path) -> Result<()> {
    let store = Store::open_read_only(home)?;
    let status = store.chat_bridge_status()?;
    for ch in status.channels {
        let state = enum_str(&ch.state);
        let peer = ch.paired_label.as_deref().unwrap_or("not paired");
        let bot = ch.bot_label.as_deref().unwrap_or("not configured");
        let privacy = if ch.config.titles_only {
            "titles only"
        } else {
            "with snippets"
        };
        println!(
            "{:<10} {:<14} bot: {:<20} peer: {:<16} ({privacy})",
            ch.platform.display_name(),
            state,
            bot,
            peer
        );
        if let Some(err) = ch.last_error {
            println!("           last error: {err}");
        }
    }
    Ok(())
}

fn pair(home: &Path, platform: ChatPlatform) -> Result<()> {
    let store = Store::open(home)?;
    let configured = store
        .get_chat_bridge(platform)?
        .and_then(|row| row.secrets_sealed)
        .is_some();
    if !configured {
        bail!(
            "Configure {} credentials first before pairing.",
            platform.display_name()
        );
    }
    let code = generate_chat_pair_code();
    let expires_at = now_ms().saturating_add(CHAT_PAIR_CODE_LIFETIME_MS);
    store.set_chat_bridge_pair_code(platform, &code, expires_at)?;
    println!(
        "Send this in a private DM to your {} bot within 10 minutes:",
        platform.display_name()
    );
    println!("  /pair {code}");
    Ok(())
}

fn unpair(home: &Path, platform: ChatPlatform) -> Result<()> {
    let store = Store::open(home)?;
    store.unpair_chat_bridge(platform)?;
    println!("Unpaired {}.", platform.display_name());
    Ok(())
}

fn remove(home: &Path, platform: ChatPlatform) -> Result<()> {
    let store = Store::open(home)?;
    store.remove_chat_bridge(platform)?;
    println!(
        "Removed {} credentials and stopped bridge.",
        platform.display_name()
    );
    Ok(())
}

fn verify_telegram_token(token: &str) -> Result<String> {
    if token.is_empty()
        || token.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '?' | '#' | '@' | '\\')
        })
    {
        bail!("Telegram bot token contains invalid characters.");
    }
    let redact = |s: String| s.replace(token, "[REDACTED]");
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let me_url = format!("https://api.telegram.org/bot{token}/getMe");
    let mut resp = agent
        .post(&me_url)
        .header("Content-Type", "application/json")
        .send(b"{}".as_slice())
        .map_err(|e| anyhow::anyhow!("{}", redact(format!("Telegram getMe failed: {e}"))))?;
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| anyhow::anyhow!("{}", redact(format!("Telegram getMe unreadable: {e}"))))?;
    let parsed: serde_json::Value = serde_json::from_str(&body).map_err(|e| {
        anyhow::anyhow!("Telegram getMe returned invalid JSON (HTTP {status}): {e}")
    })?;
    if parsed.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        let desc = parsed
            .get("description")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Unauthorized");
        bail!("Telegram rejected that token: {}", redact(desc.to_owned()));
    }
    let result = parsed.get("result");
    let label = result
        .and_then(|r| r.get("username"))
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|u| format!("@{u}"))
        .or_else(|| {
            result
                .and_then(|r| r.get("first_name"))
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "Telegram bot".to_owned());

    // Best-effort deleteWebhook so local long-polling (`getUpdates`) can receive messages.
    let del_url = format!("https://api.telegram.org/bot{token}/deleteWebhook");
    let _ = agent
        .post(&del_url)
        .header("Content-Type", "application/json")
        .send(br#"{"drop_pending_updates":false}"#.as_slice());

    Ok(label)
}

fn telegram_setup(home: &Path) -> Result<()> {
    if std::io::stdin().is_terminal() {
        print!("Paste your @BotFather bot token: ");
        let _ = std::io::stdout().flush();
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let token = line.trim().to_owned();
    if token.is_empty() {
        bail!("bot token cannot be empty");
    }
    let bot_label = verify_telegram_token(&token)?;
    let store = Store::open(home)?;
    let key = SecretKey::load_or_create(&home.join("connector.key"))?;
    let payload = serde_json::json!({ "bot_token": token }).to_string();
    let sealed = seal(
        &key,
        &["instance", "chat_bridge", "telegram", "secrets"],
        &Secret::new(&payload),
    )?;
    store.upsert_chat_bridge_credentials(
        ChatPlatform::Telegram,
        Some(&sealed),
        Some(&bot_label),
        None,
        None,
        None,
    )?;
    let code = generate_chat_pair_code();
    let expires_at = now_ms().saturating_add(CHAT_PAIR_CODE_LIFETIME_MS);
    store.set_chat_bridge_pair_code(ChatPlatform::Telegram, &code, expires_at)?;
    println!("Verified {bot_label} and sealed token under connector.key.");
    println!("Make sure `zerohead serve` is running, then DM your bot:");
    println!("  /pair {code}");
    Ok(())
}
