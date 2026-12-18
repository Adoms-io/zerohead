//! Chat-app bridge runtime (`plan/35`, API level 40): Telegram, Slack, WhatsApp, and optional
//! voice-note transcription.

pub(crate) mod router;
pub(crate) mod secrets;
pub(crate) mod slack;
pub(crate) mod telegram;
pub(crate) mod voice;
pub(crate) mod whatsapp;

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;
use zerohead_connectors::Secret;
use zerohead_core::{
    Approval, ChatBridgeConfig, ChatBridgeStatus, ChatPairCode, ChatPairStartResult, ChatPlatform,
    ChatPlatformParams, ChatSetOptionsParams, ChatTestResult, CompanyId, Event, InboxItem,
    InboxItemId, RpcError, VoiceMode, enum_str, now_ms,
};
use zerohead_store::{
    CHAT_PAIR_CODE_LIFETIME_MS, NewChatDelivery, StoredChatBridge, generate_chat_pair_code,
};

use crate::AppState;
use crate::chat::router::{
    InboundCallback, InboundText, OutboundReply, append_footer, approval_footer,
    build_voice_confirm_reply, config_allows_remote_read_only, format_inbox_outbound,
    handle_inbound_callback, handle_inbound_message, handle_reply_to_delivery,
    record_task_reply_delivery, should_mirror_inbox_item,
};
use crate::chat::secrets::{
    SlackSecrets, TelegramSecrets, WhatsappSecrets, open_json, seal_json, seal_voice_key,
    take_secret_field,
};
use crate::chat::slack::{SlackClient, SlackSocketEvent, parse_socket_envelope};
use crate::chat::telegram::{InlineButton, TelegramClient};
use crate::chat::voice::{MAX_VOICE_BYTES, VoiceError, check_voice_bounds};
use crate::chat::whatsapp::{
    WhatsappClient, WhatsappInbound, is_whatsapp_webhook, parse_whatsapp_webhook,
    verify_whatsapp_signature,
};
use crate::composio::blocking;
use crate::rpc::{self, Outcome};

#[derive(Default, Clone)]
struct BaseUrls {
    telegram: Option<String>,
    slack: Option<String>,
    whatsapp: Option<String>,
    voice_api: Option<String>,
    poll_timeout_s: Option<u64>,
}

/// Shared runtime state for the chat bridge.
pub(crate) struct ChatRuntime {
    changes: broadcast::Sender<ChatBridgeStatus>,
    wake: Arc<Notify>,
    urls: StdMutex<BaseUrls>,
}

impl ChatRuntime {
    pub(crate) fn new() -> Self {
        Self {
            changes: broadcast::channel(32).0,
            wake: Arc::new(Notify::new()),
            urls: StdMutex::new(BaseUrls::default()),
        }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<ChatBridgeStatus> {
        self.changes.subscribe()
    }

    pub(crate) fn notify(&self, status: ChatBridgeStatus) {
        let _ = self.changes.send(status);
    }

    pub(crate) fn wake_workers(&self) {
        self.wake.notify_waiters();
    }

    fn urls(&self) -> BaseUrls {
        self.urls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    #[cfg(feature = "test-chat")]
    pub(crate) fn point_telegram_at(&self, base_url: String, poll_timeout_s: u64) {
        let mut guard = self.urls.lock().unwrap_or_else(|e| e.into_inner());
        guard.telegram = Some(base_url);
        guard.poll_timeout_s = Some(poll_timeout_s);
        drop(guard);
        self.wake_workers();
    }

    #[cfg(feature = "test-chat")]
    pub(crate) fn point_slack_at(&self, base_url: String) {
        let mut guard = self.urls.lock().unwrap_or_else(|e| e.into_inner());
        guard.slack = Some(base_url);
        drop(guard);
        self.wake_workers();
    }

    #[cfg(feature = "test-chat")]
    pub(crate) fn point_whatsapp_at(&self, base_url: String) {
        let mut guard = self.urls.lock().unwrap_or_else(|e| e.into_inner());
        guard.whatsapp = Some(base_url);
        drop(guard);
        self.wake_workers();
    }

    #[cfg(feature = "test-chat")]
    pub(crate) fn point_voice_api_at(&self, base_url: String) {
        let mut guard = self.urls.lock().unwrap_or_else(|e| e.into_inner());
        guard.voice_api = Some(base_url);
    }
}

/// Dispatches a `chat.*` RPC method.
pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    mut raw: Value,
    remote: bool,
    _cancel: &CancellationToken,
) -> Outcome<Value> {
    match method {
        "chat.status" => {
            let store = state.store.clone();
            let status = blocking(move || Ok(store.chat_bridge_status()?)).await?;
            rpc::result(status)
        }
        // Saving credentials and pairing are strictly computer-local (`plan/35` §5.1(3) & §6.2).
        // Emergency revoke/disconnect (`chat.unpair`, `chat.remove`) and emergency pause
        // (`chat.set_options` with ONLY `enabled: false`) remain allowed remotely.
        "chat.configure" | "chat.pair_start" | "chat.pair_cancel" if remote => {
            Err(RpcError::conflict(config_allows_remote_read_only()).into())
        }
        "chat.configure" => rpc::result(configure(state, &mut raw).await?),
        "chat.remove" => {
            let p: ChatPlatformParams = rpc::params(raw)?;
            if p.platform == ChatPlatform::Whatsapp && state.connect.is_linked() {
                let _ = state.connect.delete_whatsapp_hook().await;
            }
            let store = state.store.clone();
            let status = blocking(move || {
                store.remove_chat_bridge(p.platform)?;
                Ok(store.chat_bridge_status()?)
            })
            .await?;
            state.chat.notify(status.clone());
            state.chat.wake_workers();
            rpc::result(status)
        }
        "chat.pair_start" => {
            let p: ChatPlatformParams = rpc::params(raw)?;
            let store = state.store.clone();
            let res = blocking(move || {
                let row = store.get_chat_bridge(p.platform)?.ok_or_else(|| {
                    RpcError::conflict(format!(
                        "Configure {} credentials first.",
                        p.platform.display_name()
                    ))
                })?;
                if row.secrets_sealed.is_none() {
                    return Err(RpcError::conflict(format!(
                        "Configure {} credentials first.",
                        p.platform.display_name()
                    ))
                    .into());
                }
                let code = generate_chat_pair_code();
                let expires_at = now_ms().saturating_add(CHAT_PAIR_CODE_LIFETIME_MS);
                store.set_chat_bridge_pair_code(p.platform, &code, expires_at)?;
                let status = store.chat_bridge_status()?;
                Ok(ChatPairStartResult {
                    pair: ChatPairCode {
                        platform: p.platform,
                        code,
                        expires_at,
                    },
                    status,
                })
            })
            .await?;
            state.chat.notify(res.status.clone());
            state.chat.wake_workers();
            rpc::result(res)
        }
        "chat.pair_cancel" => {
            let p: ChatPlatformParams = rpc::params(raw)?;
            let store = state.store.clone();
            let status = blocking(move || {
                store.cancel_chat_bridge_pair_code(p.platform)?;
                Ok(store.chat_bridge_status()?)
            })
            .await?;
            state.chat.notify(status.clone());
            rpc::result(status)
        }
        "chat.unpair" => {
            let p: ChatPlatformParams = rpc::params(raw)?;
            let store = state.store.clone();
            let status = blocking(move || {
                store.unpair_chat_bridge(p.platform)?;
                Ok(store.chat_bridge_status()?)
            })
            .await?;
            state.chat.notify(status.clone());
            rpc::result(status)
        }
        "chat.set_options" => {
            let has_voice_target = raw
                .get("config")
                .and_then(Value::as_object)
                .is_some_and(|obj| obj.contains_key("voice_target"));
            let mut p: ChatSetOptionsParams = rpc::params(raw)?;
            let store = state.store.clone();
            let status = blocking(move || {
                let existing = store.get_chat_bridge(p.platform)?;
                // Preserve `voice_target` when older (< 54) clients omit it so they neither reset
                // a non-default target nor fail remote emergency pause with `Conflict`.
                if !has_voice_target && let Some(ref row) = existing {
                    p.config.voice_target = row.config.voice_target;
                }
                if remote {
                    let Some(existing) = existing else {
                        return Err(RpcError::conflict(config_allows_remote_read_only()).into());
                    };
                    let mut expected = existing.config.clone();
                    expected.enabled = false;
                    expected.clamp();
                    let mut submitted = p.config.clone();
                    submitted.clamp();
                    if submitted.enabled || submitted != expected {
                        return Err(RpcError::conflict(config_allows_remote_read_only()).into());
                    }
                }
                store.set_chat_bridge_options(p.platform, p.config)?;
                Ok(store.chat_bridge_status()?)
            })
            .await?;
            state.chat.notify(status.clone());
            state.chat.wake_workers();
            rpc::result(status)
        }
        "chat.test" => {
            let p: ChatPlatformParams = rpc::params(raw)?;
            let res = send_test_message(state, p.platform).await?;
            rpc::result(res)
        }
        _ => Err(RpcError::invalid(format!("unknown method `{method}`")).into()),
    }
}

async fn configure(state: &AppState, raw: &mut Value) -> Outcome<ChatBridgeStatus> {
    // Strip all secret fields BEFORE normal deserialization so they never hit logs or errors.
    let bot_token = take_secret_field(raw, "bot_token")?;
    let app_token = take_secret_field(raw, "app_token")?;
    let access_token = take_secret_field(raw, "access_token")?;
    let app_secret = take_secret_field(raw, "app_secret")?;
    let verify_token = take_secret_field(raw, "verify_token")?;
    let voice_api_key = take_secret_field(raw, "voice_api_key")?;

    let platform_val = raw
        .get("platform")
        .cloned()
        .ok_or_else(|| RpcError::invalid("missing `platform`"))?;
    let platform: ChatPlatform = serde_json::from_value(platform_val)
        .map_err(|_| RpcError::invalid("invalid `platform`"))?;
    let phone_number_id = raw
        .get("phone_number_id")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let config: Option<ChatBridgeConfig> = match raw.get("config") {
        Some(v) if !v.is_null() => Some(
            serde_json::from_value(v.clone())
                .map_err(|e| RpcError::invalid(format!("bad config: {e}")))?,
        ),
        _ => None,
    };

    let urls = state.chat.urls();
    let (sealed_bundle, bot_label, hook_url): (Option<String>, Option<String>, Option<String>) =
        match platform {
            ChatPlatform::Telegram => {
                if let Some(token) = bot_token {
                    let client = TelegramClient::new(urls.telegram.as_deref(), (*token).clone());
                    let label = blocking(move || {
                        let me = client.get_me().map_err(|e| {
                            RpcError::invalid(format!("Telegram rejected that token: {e}"))
                        })?;
                        let _ = client.delete_webhook();
                        Ok(me)
                    })
                    .await?;
                    let connectors = state.connectors.clone();
                    let sealed = blocking(move || {
                        let key = connectors.key()?;
                        seal_json(
                            &key,
                            ChatPlatform::Telegram,
                            &TelegramSecrets {
                                bot_token: (*token).clone(),
                            },
                        )
                        .map_err(|_| RpcError::internal("could not seal Telegram token").into())
                    })
                    .await?;
                    (Some(sealed), Some(label), None)
                } else {
                    (None, None, None)
                }
            }
            ChatPlatform::Slack => match (app_token, bot_token) {
                (Some(app_tok), Some(bot_tok)) => {
                    if !app_tok.starts_with("xapp-") {
                        return Err(RpcError::invalid(
                            "Slack app-level token must start with `xapp-`.",
                        )
                        .into());
                    }
                    if !bot_tok.starts_with("xoxb-") {
                        return Err(
                            RpcError::invalid("Slack bot token must start with `xoxb-`.").into(),
                        );
                    }
                    let client = SlackClient::new(
                        urls.slack.as_deref(),
                        (*app_tok).clone(),
                        (*bot_tok).clone(),
                    );
                    let label = blocking(move || {
                        let me = client.auth_test().map_err(|e| {
                            RpcError::invalid(format!("Slack rejected that bot token: {e}"))
                        })?;
                        let _ = client.open_socket_url().map_err(|e| {
                            RpcError::invalid(format!("Slack rejected that app-level token: {e}"))
                        })?;
                        Ok(me)
                    })
                    .await?;
                    let connectors = state.connectors.clone();
                    let sealed = blocking(move || {
                        let key = connectors.key()?;
                        seal_json(
                            &key,
                            ChatPlatform::Slack,
                            &SlackSecrets {
                                app_token: (*app_tok).clone(),
                                bot_token: (*bot_tok).clone(),
                            },
                        )
                        .map_err(|_| RpcError::internal("could not seal Slack tokens").into())
                    })
                    .await?;
                    (Some(sealed), Some(label), None)
                }
                (None, None) => (None, None, None),
                _ => {
                    return Err(RpcError::invalid(
                        "Slack requires both `app_token` (`xapp-...`) and `bot_token` (`xoxb-...`).",
                    )
                    .into());
                }
            },
            ChatPlatform::Whatsapp => {
                let any_wa_field = access_token.is_some()
                    || phone_number_id.is_some()
                    || app_secret.is_some()
                    || verify_token.is_some();
                if let Some(access) = access_token {
                    let phone_id = phone_number_id
                        .ok_or_else(|| RpcError::invalid("WhatsApp requires `phone_number_id`."))?;
                    let app_sec = app_secret.ok_or_else(|| {
                        RpcError::invalid(
                            "WhatsApp requires `app_secret` for webhook verification.",
                        )
                    })?;
                    let verify = verify_token
                        .ok_or_else(|| RpcError::invalid("WhatsApp requires `verify_token`."))?;
                    let label = format!("Phone {phone_id}");
                    let verify_for_hook = (*verify).clone();
                    let connectors = state.connectors.clone();
                    let sealed = blocking(move || {
                        let key = connectors.key()?;
                        seal_json(
                            &key,
                            ChatPlatform::Whatsapp,
                            &WhatsappSecrets {
                                access_token: (*access).clone(),
                                phone_number_id: phone_id,
                                app_secret: (*app_sec).clone(),
                                verify_token: (*verify).clone(),
                            },
                        )
                        .map_err(|_| {
                            RpcError::internal("could not seal WhatsApp credentials").into()
                        })
                    })
                    .await?;
                    let hook = if state.connect.is_linked() {
                        state
                            .connect
                            .create_whatsapp_hook(&verify_for_hook)
                            .await
                            .ok()
                    } else {
                        None
                    };
                    (Some(sealed), Some(label), hook)
                } else if any_wa_field {
                    return Err(RpcError::invalid(
                        "WhatsApp requires `access_token`, `phone_number_id`, `app_secret`, and `verify_token`.",
                    )
                    .into());
                } else {
                    (None, None, None)
                }
            }
        };

    let voice_sealed = if let Some(vk) = voice_api_key {
        let connectors = state.connectors.clone();
        Some(
            blocking(move || {
                let key = connectors.key()?;
                seal_voice_key(&key, &Secret::new(vk.as_str()))
                    .map_err(|_| RpcError::internal("could not seal voice API key").into())
            })
            .await?,
        )
    } else {
        None
    };

    let store = state.store.clone();
    let status = blocking(move || {
        store.upsert_chat_bridge_credentials(
            platform,
            sealed_bundle.as_deref(),
            bot_label.as_deref(),
            hook_url.as_deref(),
            voice_sealed.as_deref(),
            config.as_ref(),
        )?;
        Ok(store.chat_bridge_status()?)
    })
    .await?;
    state.chat.notify(status.clone());
    state.chat.wake_workers();
    Ok(status)
}

async fn send_test_message(state: &AppState, platform: ChatPlatform) -> Outcome<ChatTestResult> {
    let store = state.store.clone();
    let bridge = blocking(move || Ok(store.get_chat_bridge(platform)?))
        .await?
        .ok_or_else(|| RpcError::conflict("Chat bridge is not configured."))?;
    let chat_id = bridge.paired_chat_id.clone().ok_or_else(|| {
        RpcError::conflict("Pair your chat account before sending a test message.")
    })?;
    let sent = send_platform_message(
        state,
        &bridge,
        &chat_id,
        "zerohead is connected.",
        &[],
        None,
    )
    .await
    .map_err(RpcError::invalid)?;
    Ok(ChatTestResult {
        ok: !sent.is_empty(),
        message: "Test message sent.".into(),
    })
}

/// Sends a message over `bridge.platform` and returns the external message ID.
pub(crate) async fn send_platform_message(
    state: &AppState,
    bridge: &StoredChatBridge,
    chat_id: &str,
    text: &str,
    buttons: &[InlineButton],
    reply_to: Option<&str>,
) -> Result<String, String> {
    let sealed = bridge
        .secrets_sealed
        .clone()
        .ok_or_else(|| "no credentials sealed".to_owned())?;
    let urls = state.chat.urls();
    let connectors = state.connectors.clone();
    let platform = bridge.platform;
    let chat_id = chat_id.to_owned();
    let text = text.to_owned();
    let buttons = buttons.to_vec();
    let reply_to = reply_to.map(ToOwned::to_owned);

    tokio::task::spawn_blocking(move || {
        let key = connectors.key().map_err(|e| e.message)?;
        match platform {
            ChatPlatform::Telegram => {
                let sec: TelegramSecrets =
                    open_json(&key, ChatPlatform::Telegram, &sealed).map_err(|e| e.to_string())?;
                let client = TelegramClient::new(urls.telegram.as_deref(), sec.bot_token);
                client.send_message(&chat_id, &text, &buttons, reply_to.as_deref())
            }
            ChatPlatform::Slack => {
                let sec: SlackSecrets =
                    open_json(&key, ChatPlatform::Slack, &sealed).map_err(|e| e.to_string())?;
                let client = SlackClient::new(urls.slack.as_deref(), sec.app_token, sec.bot_token);
                client.post_message(&chat_id, &text, &buttons, reply_to.as_deref())
            }
            ChatPlatform::Whatsapp => {
                let sec: WhatsappSecrets =
                    open_json(&key, ChatPlatform::Whatsapp, &sealed).map_err(|e| e.to_string())?;
                let client = WhatsappClient::new(
                    urls.whatsapp.as_deref(),
                    sec.access_token,
                    sec.phone_number_id,
                );
                client.send_message(&chat_id, &text, &buttons, reply_to.as_deref())
            }
        }
    })
    .await
    .map_err(|e| format!("bridge task failed: {e}"))?
}

/// Edits an existing bridged message in place to remove buttons and append a resolution footer.
pub(crate) async fn edit_platform_message(
    state: &AppState,
    bridge: &StoredChatBridge,
    chat_id: &str,
    message_id: &str,
    text: &str,
) -> Result<(), String> {
    let Some(sealed) = bridge.secrets_sealed.clone() else {
        return Ok(());
    };
    let urls = state.chat.urls();
    let connectors = state.connectors.clone();
    let platform = bridge.platform;
    let chat_id = chat_id.to_owned();
    let message_id = message_id.to_owned();
    let text = text.to_owned();

    tokio::task::spawn_blocking(move || {
        let key = connectors.key().map_err(|e| e.message)?;
        match platform {
            ChatPlatform::Telegram => {
                let sec: TelegramSecrets =
                    open_json(&key, ChatPlatform::Telegram, &sealed).map_err(|e| e.to_string())?;
                let client = TelegramClient::new(urls.telegram.as_deref(), sec.bot_token);
                client.edit_message(&chat_id, &message_id, &text)
            }
            ChatPlatform::Slack => {
                let sec: SlackSecrets =
                    open_json(&key, ChatPlatform::Slack, &sealed).map_err(|e| e.to_string())?;
                let client = SlackClient::new(urls.slack.as_deref(), sec.app_token, sec.bot_token);
                client.update_message(&chat_id, &message_id, &text)
            }
            ChatPlatform::Whatsapp => {
                // WhatsApp Cloud API does not support editing sent interactive messages.
                Ok(())
            }
        }
    })
    .await
    .map_err(|e| format!("bridge edit task failed: {e}"))?
}

/// Maximum age for Connect-relayed WhatsApp webhooks (7 days, matching `PROTOCOL.md` §12.5).
const MAX_WHATSAPP_HOOK_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Maximum allowed clock skew in the future for `received_at_ms` (5 minutes).
const MAX_WHATSAPP_HOOK_FUTURE_MS: i64 = 5 * 60 * 1000;

/// Entry point for Connect-relayed WhatsApp webhook payloads (`connect/PROTOCOL.md` §12.6).
/// Returns `true` if the payload was a WhatsApp webhook (and handled/verified), `false` if it
/// should be passed to another hook consumer (e.g. Composio).
pub(crate) async fn maybe_handle_whatsapp_hook(
    state: &AppState,
    received_at_ms: i64,
    raw_body: &[u8],
    signature_header: Option<&str>,
) -> bool {
    if !is_whatsapp_webhook(raw_body) {
        return false;
    }
    let now = now_ms();
    if now.saturating_sub(received_at_ms) > MAX_WHATSAPP_HOOK_AGE_MS
        || received_at_ms > now.saturating_add(MAX_WHATSAPP_HOOK_FUTURE_MS)
    {
        tracing::warn!(
            received_at_ms,
            "WhatsApp webhook rejected: stale or out-of-range received_at_ms"
        );
        return true;
    }
    let Some(sig) = signature_header else {
        tracing::warn!("WhatsApp webhook missing X-Hub-Signature-256 header");
        return true;
    };
    let Some(bridge) = state
        .store
        .get_chat_bridge(ChatPlatform::Whatsapp)
        .ok()
        .flatten()
    else {
        return true;
    };
    if !bridge.enabled || !bridge.config.enabled {
        return true;
    }
    let Some(sealed) = bridge.secrets_sealed.as_deref() else {
        return true;
    };
    let Ok(key) = state.connectors.key() else {
        return true;
    };
    let Ok(sec) = open_json::<WhatsappSecrets>(&key, ChatPlatform::Whatsapp, sealed) else {
        return true;
    };
    if !verify_whatsapp_signature(&sec.app_secret, raw_body, sig) {
        tracing::warn!("WhatsApp webhook rejected: invalid X-Hub-Signature-256");
        return true;
    }

    for inbound in parse_whatsapp_webhook(raw_body) {
        match inbound {
            WhatsappInbound::Text {
                message_id,
                wa_id,
                text,
                reply_to_id,
            } => {
                let st = state.clone();
                let wa = wa_id.clone();
                let msg = InboundText {
                    external_event_id: format!("wa:{message_id}"),
                    chat_id: wa_id.clone(),
                    user_id: wa_id.clone(),
                    user_label: format!("+{wa_id}"),
                    text,
                    message_id,
                    reply_to_message_id: reply_to_id,
                };
                if let Ok(Ok(Some(reply))) = tokio::task::spawn_blocking(move || {
                    handle_inbound_message(&st, ChatPlatform::Whatsapp, msg)
                })
                .await
                {
                    deliver_reply(state, ChatPlatform::Whatsapp, &wa, reply).await;
                }
            }
            WhatsappInbound::ButtonReply {
                message_id,
                wa_id,
                callback_token,
                reply_to_id,
            } => {
                let st = state.clone();
                let wa = wa_id.clone();
                let cb = InboundCallback {
                    external_event_id: format!("wa:{message_id}"),
                    chat_id: wa_id.clone(),
                    user_id: wa_id,
                    callback_token,
                    message_id: reply_to_id,
                };
                if let Ok(Ok(Some(outcome))) = tokio::task::spawn_blocking(move || {
                    handle_inbound_callback(&st, ChatPlatform::Whatsapp, cb)
                })
                .await
                {
                    let reply_text = outcome.follow_up.unwrap_or(outcome.toast);
                    if let Ok(Some(b)) = state.store.get_chat_bridge(ChatPlatform::Whatsapp)
                        && let Ok(sent_id) =
                            send_platform_message(state, &b, &wa, &reply_text, &[], None).await
                        && let Some((company_id, task_id)) = outcome.follow_up_link_task
                    {
                        record_task_reply_delivery(
                            state,
                            ChatPlatform::Whatsapp,
                            company_id,
                            task_id,
                            &wa,
                            &sent_id,
                            &reply_text,
                        );
                    }
                }
            }
        }
    }
    true
}

async fn deliver_reply(
    state: &AppState,
    platform: ChatPlatform,
    chat_id: &str,
    reply: OutboundReply,
) {
    let Ok(Some(bridge)) = state.store.get_chat_bridge(platform) else {
        return;
    };
    if let Ok(sent_id) = send_platform_message(
        state,
        &bridge,
        chat_id,
        &reply.text,
        &reply.buttons,
        reply.reply_to_message_id.as_deref(),
    )
    .await
    {
        if let Some((company_id, task_id)) = reply.link_task {
            record_task_reply_delivery(
                state,
                platform,
                company_id.clone(),
                task_id.clone(),
                chat_id,
                &sent_id,
                &reply.text,
            );
            // Slack thread replies carry `thread_ts = <root user message ts>`, not the bot's
            // reply `ts`. Also link the thread root so follow-up replies in that thread comment
            // on the created task instead of creating a duplicate task.
            if platform == ChatPlatform::Slack
                && let Some(root_ts) = reply.reply_to_message_id.as_deref()
                && root_ts != sent_id
            {
                record_task_reply_delivery(
                    state,
                    platform,
                    company_id,
                    task_id,
                    chat_id,
                    root_ts,
                    &reply.text,
                );
            }
        } else if let Some((company_id, kind)) = reply.record_delivery_for {
            let _ = state.store.record_chat_delivery(NewChatDelivery {
                platform,
                company_id,
                inbox_item_id: None,
                task_id: None,
                approval_id: None,
                kind,
                external_chat_id: chat_id.to_owned(),
                external_message_id: sent_id,
                text_snapshot: reply.text,
            });
        }
    }
}

/// Spawns the background chat bridge supervisor (event mirroring + Telegram long-poller +
/// Slack Socket Mode + periodic pruning).
pub(crate) fn spawn(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mirror = tokio::spawn(run_event_mirror(state.clone()));
        let tg = tokio::spawn(run_telegram_poller(state.clone()));
        let slack = tokio::spawn(run_slack_socket(state.clone()));
        let prune = tokio::spawn(run_pruner(state.clone()));

        state.shutdown.cancelled().await;
        mirror.abort();
        tg.abort();
        slack.abort();
        prune.abort();
    })
}

async fn run_pruner(state: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            _ = tick.tick() => {
                let store = state.store.clone();
                let _ = tokio::task::spawn_blocking(move || store.prune_chat_bridge_state(now_ms())).await;
            }
        }
    }
}

async fn run_event_mirror(state: AppState) {
    let mut events = state.engine.subscribe();
    loop {
        let published = tokio::select! {
            () = state.shutdown.cancelled() => return,
            ev = events.recv() => match ev {
                Ok(p) => p,
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if let Ok(companies) = state.store.list_companies() {
                        for company in companies {
                            sync_company_inbox(&state, &company.id).await;
                        }
                    }
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => return,
            }
        };
        match published.event {
            Event::RunEvent { .. } => continue,
            Event::InboxUpdated { item } => {
                handle_inbox_event(&state, &published.company_id, &item).await;
            }
            Event::ApprovalDecided { approval } => {
                handle_approval_decided(&state, &published.company_id, &approval).await;
                sync_company_inbox(&state, &published.company_id).await;
            }
            _ => {
                sync_company_inbox(&state, &published.company_id).await;
            }
        }
    }
}

/// Reloads a company's live Inbox from SQLite (matching `live.rs`) so system-generated items
/// (approvals, routine results, blocked-task questions, team tasks, failed runs, paused routines,
/// expired accounts, `in_review`) mirror outbound and any resolutions (`InboxBulkRead`, task
/// comments, app answers, approvals) edit mirrored chat messages in place.
async fn sync_company_inbox(state: &AppState, company_id: &CompanyId) {
    let Ok(db) = state.store.company(company_id) else {
        return;
    };
    let Ok(list) = db.list_inbox_items(false, now_ms()) else {
        return;
    };
    let open_ids: std::collections::HashSet<InboxItemId> = list
        .items
        .iter()
        .filter(|item| item.done_at.is_none())
        .map(|item| item.id.clone())
        .collect();

    for platform in ChatPlatform::ALL {
        let Ok(Some(bridge)) = state.store.get_chat_bridge(platform) else {
            continue;
        };
        let Some(chat_id) = bridge.paired_chat_id.clone() else {
            continue;
        };

        // 1. Resolve any open mirrored deliveries whose Inbox item is no longer open.
        if let Ok(open_deliveries) = state
            .store
            .list_open_chat_deliveries_for_company(platform, company_id)
        {
            for delivery in open_deliveries {
                let Some(item_id) = &delivery.inbox_item_id else {
                    continue;
                };
                if open_ids.contains(item_id) {
                    continue;
                }
                let footer = if let Some(ap_id) = &delivery.approval_id
                    && let Ok(ap) = db.get_approval(ap_id)
                {
                    approval_footer(&ap)
                } else if matches!(
                    delivery.kind.as_str(),
                    "question" | "action_needed" | "decision" | "team_task"
                ) {
                    "✓ Answered"
                } else {
                    "✓ Read"
                };
                let edited = append_footer(&delivery.text_snapshot, footer);
                let _ = edit_platform_message(
                    state,
                    &bridge,
                    &delivery.external_chat_id,
                    &delivery.external_message_id,
                    &edited,
                )
                .await;
                let _ = state
                    .store
                    .mark_chat_delivery_resolved(&delivery.id, now_ms());
            }
        }

        // 2. Mirror any newly-created open Inbox items that have not been delivered yet.
        for item in &list.items {
            if item.done_at.is_some() {
                continue;
            }
            mirror_open_inbox_item(state, &bridge, &chat_id, company_id, item).await;
        }
    }
}

async fn mirror_open_inbox_item(
    state: &AppState,
    bridge: &StoredChatBridge,
    chat_id: &str,
    company_id: &CompanyId,
    item: &InboxItem,
) {
    if !should_mirror_inbox_item(state, bridge, company_id, item) {
        return;
    }
    // Deduplicate: one message per (platform, company_id, inbox_item_id).
    if state
        .store
        .find_chat_delivery_by_inbox(bridge.platform, company_id, &item.id)
        .ok()
        .flatten()
        .is_some()
    {
        return;
    }

    let (text, buttons) = format_inbox_outbound(state, bridge, company_id, item);
    match send_platform_message(state, bridge, chat_id, &text, &buttons, None).await {
        Ok(msg_id) => {
            let _ = state.store.record_chat_delivery(NewChatDelivery {
                platform: bridge.platform,
                company_id: company_id.clone(),
                inbox_item_id: Some(item.id.clone()),
                task_id: item.task_id.clone(),
                approval_id: item.approval_id.clone(),
                kind: enum_str(&item.kind),
                external_chat_id: chat_id.to_owned(),
                external_message_id: msg_id,
                text_snapshot: text,
            });
        }
        Err(err) => {
            tracing::warn!(
                platform = bridge.platform.as_str(),
                error = %err,
                "chat bridge outbound mirror failed"
            );
        }
    }
}

async fn handle_inbox_event(state: &AppState, company_id: &CompanyId, item: &InboxItem) {
    for platform in ChatPlatform::ALL {
        let Ok(Some(bridge)) = state.store.get_chat_bridge(platform) else {
            continue;
        };
        let Some(chat_id) = bridge.paired_chat_id.clone() else {
            continue;
        };
        if item.done_at.is_some() {
            // In-place resolution sync when resolved from Web/TUI/chat.
            if let Ok(Some(delivery)) = state
                .store
                .find_chat_delivery_by_inbox(platform, company_id, &item.id)
                && delivery.resolved_at.is_none()
            {
                let footer = if item.kind.needs_answer() {
                    "✓ Answered"
                } else {
                    "✓ Read"
                };
                let edited = append_footer(&delivery.text_snapshot, footer);
                let _ = edit_platform_message(
                    state,
                    &bridge,
                    &delivery.external_chat_id,
                    &delivery.external_message_id,
                    &edited,
                )
                .await;
                let _ = state
                    .store
                    .mark_chat_delivery_resolved(&delivery.id, now_ms());
            }
            continue;
        }

        mirror_open_inbox_item(state, &bridge, &chat_id, company_id, item).await;
    }
}

async fn handle_approval_decided(state: &AppState, company_id: &CompanyId, approval: &Approval) {
    let footer = approval_footer(approval);
    for platform in ChatPlatform::ALL {
        let Ok(Some(bridge)) = state.store.get_chat_bridge(platform) else {
            continue;
        };
        if let Ok(Some(delivery)) =
            state
                .store
                .find_chat_delivery_by_approval(platform, company_id, &approval.id)
            && delivery.resolved_at.is_none()
        {
            let edited = append_footer(&delivery.text_snapshot, footer);
            let _ = edit_platform_message(
                state,
                &bridge,
                &delivery.external_chat_id,
                &delivery.external_message_id,
                &edited,
            )
            .await;
            let _ = state
                .store
                .mark_chat_delivery_resolved(&delivery.id, now_ms());
        }
    }
}

async fn run_telegram_poller(state: AppState) {
    loop {
        if state.shutdown.is_cancelled() {
            return;
        }
        let bridge = state
            .store
            .get_chat_bridge(ChatPlatform::Telegram)
            .ok()
            .flatten();
        let Some(bridge) =
            bridge.filter(|b| b.secrets_sealed.is_some() && b.enabled && b.config.enabled)
        else {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                () = state.chat.wake.notified() => continue,
                () = tokio::time::sleep(Duration::from_secs(5)) => continue,
            }
        };
        let Some(sealed) = bridge.secrets_sealed.clone() else {
            continue;
        };
        let Ok(key) = state.connectors.key() else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        let Ok(sec) = open_json::<TelegramSecrets>(&key, ChatPlatform::Telegram, &sealed) else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };

        let urls = state.chat.urls();
        let timeout_s = urls.poll_timeout_s.unwrap_or(30);
        let client = TelegramClient::new(urls.telegram.as_deref(), sec.bot_token);
        let offset = bridge.cursor.as_deref().and_then(|c| c.parse::<i64>().ok());

        let poll_client = client.clone();
        let poll_result = tokio::select! {
            () = state.shutdown.cancelled() => return,
            res = tokio::task::spawn_blocking(move || poll_client.get_updates(offset, timeout_s)) => {
                match res {
                    Ok(r) => r,
                    Err(e) => Err(e.to_string()),
                }
            }
        };

        match poll_result {
            Ok(updates) => {
                let _ = state.store.set_chat_bridge_health(
                    ChatPlatform::Telegram,
                    Some(now_ms()),
                    None,
                );
                for upd in updates {
                    let next_offset = upd.update_id.saturating_add(1);
                    handle_telegram_update(&state, &client, upd).await;
                    let _ = state
                        .store
                        .set_chat_bridge_cursor(ChatPlatform::Telegram, &next_offset.to_string());
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "Telegram getUpdates failed");
                let _ =
                    state
                        .store
                        .set_chat_bridge_health(ChatPlatform::Telegram, None, Some(&err));
                tokio::select! {
                    () = state.shutdown.cancelled() => return,
                    () = state.chat.wake.notified() => {}
                    () = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
            }
        }
    }
}

async fn handle_telegram_update(
    state: &AppState,
    client: &TelegramClient,
    upd: telegram::TelegramUpdate,
) {
    if let Some(msg) = upd.message {
        // Unconditionally reject groups, supergroups, and channels (private DM only!).
        if msg.chat.kind != "private" {
            return;
        }
        let Some(from) = msg.from else {
            return;
        };
        let chat_id = msg.chat.id.to_string();
        let user_id = from.id.to_string();
        let user_label = from
            .username
            .map(|u| format!("@{u}"))
            .or(from.first_name)
            .unwrap_or_else(|| user_id.clone());

        if let Some(text) = msg.text {
            let st = state.clone();
            let inbound = InboundText {
                external_event_id: format!("tg:{}", upd.update_id),
                chat_id: chat_id.clone(),
                user_id,
                user_label,
                text,
                message_id: msg.message_id.to_string(),
                reply_to_message_id: msg.reply_to_message.map(|r| r.message_id.to_string()),
            };
            if let Ok(Ok(Some(reply))) = tokio::task::spawn_blocking(move || {
                handle_inbound_message(&st, ChatPlatform::Telegram, inbound)
            })
            .await
            {
                deliver_reply(state, ChatPlatform::Telegram, &chat_id, reply).await;
            }
        } else if let Some(voice_note) = msg.voice.or(msg.audio) {
            let reply_to = msg.reply_to_message.map(|r| r.message_id.to_string());
            handle_telegram_voice(
                state,
                client,
                upd.update_id,
                &chat_id,
                &user_id,
                msg.message_id,
                reply_to,
                voice_note,
            )
            .await;
        }
    } else if let Some(cbq) = upd.callback_query {
        let Some(msg) = cbq.message else {
            return;
        };
        if msg.chat.kind != "private" {
            return;
        }
        let Some(data) = cbq.data else {
            return;
        };
        let chat_id = msg.chat.id.to_string();
        let msg_id = msg.message_id.to_string();
        let cb = InboundCallback {
            external_event_id: format!("tg:{}", upd.update_id),
            chat_id: chat_id.clone(),
            user_id: cbq.from.id.to_string(),
            callback_token: data,
            message_id: Some(msg_id.clone()),
        };
        let st = state.clone();
        if let Ok(Ok(Some(outcome))) = tokio::task::spawn_blocking(move || {
            handle_inbound_callback(&st, ChatPlatform::Telegram, cb)
        })
        .await
        {
            let c1 = client.clone();
            let cb_id = cbq.id.clone();
            let toast = outcome.toast.clone();
            let _ =
                tokio::task::spawn_blocking(move || c1.answer_callback_query(&cb_id, &toast)).await;
            if let Some(edit) = outcome.edit_text {
                let c2 = client.clone();
                let cid = chat_id.clone();
                let mid = msg_id.clone();
                let _ =
                    tokio::task::spawn_blocking(move || c2.edit_message(&cid, &mid, &edit)).await;
            }
            if let Some(follow) = outcome.follow_up {
                let c3 = client.clone();
                let cid = chat_id.clone();
                let follow_copy = follow.clone();
                if let Ok(Ok(sent_id)) = tokio::task::spawn_blocking(move || {
                    c3.send_message(&cid, &follow_copy, &[], None)
                })
                .await
                    && let Some((company_id, task_id)) = outcome.follow_up_link_task
                {
                    record_task_reply_delivery(
                        state,
                        ChatPlatform::Telegram,
                        company_id,
                        task_id,
                        &chat_id,
                        &sent_id,
                        &follow,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_telegram_voice(
    state: &AppState,
    client: &TelegramClient,
    update_id: i64,
    chat_id: &str,
    user_id: &str,
    message_id: i64,
    reply_to_message_id: Option<String>,
    voice_note: telegram::TelegramVoice,
) {
    let Ok(Some(bridge)) = state.store.get_chat_bridge(ChatPlatform::Telegram) else {
        return;
    };
    if bridge.paired_chat_id.as_deref() != Some(chat_id)
        || bridge.paired_user_id.as_deref() != Some(user_id)
    {
        return;
    }
    if !bridge.enabled || !bridge.config.enabled {
        return;
    }
    if !state
        .store
        .mark_chat_inbound_seen(ChatPlatform::Telegram, &format!("tg:{update_id}"), now_ms())
        .unwrap_or(false)
    {
        return;
    }
    // Use the explicit install-level `voice_config` row when present; otherwise fall back ONLY to
    // the originating Telegram bridge row (never another platform's credentials or endpoint).
    // Check mode + declared bounds BEFORE downloading up to 10 MiB from Telegram.
    let Ok(explicit_voice) = state.store.get_explicit_voice_config() else {
        return;
    };
    let voice_cfg = explicit_voice.unwrap_or_else(|| zerohead_store::StoredVoiceConfig {
        mode: bridge.config.voice_mode.into(),
        provider: zerohead_core::DEFAULT_VOICE_PROVIDER.to_owned(),
        whisper_path: bridge.config.whisper_path.clone(),
        api_url: bridge.config.voice_api_url.clone(),
        api_key_sealed: bridge.voice_api_key_sealed.clone(),
        updated_at: bridge.updated_at,
    });
    if voice_cfg.mode == VoiceMode::Off {
        let _ = send_platform_message(
            state,
            &bridge,
            chat_id,
            &VoiceError::Disabled.to_string(),
            &[],
            None,
        )
        .await;
        return;
    }
    if let Err(err) = check_voice_bounds(voice_note.file_size, voice_note.duration) {
        let _ = send_platform_message(state, &bridge, chat_id, &err.to_string(), &[], None).await;
        return;
    }
    let dl_client = client.clone();
    let file_id = voice_note.file_id.clone();
    let bytes = match tokio::task::spawn_blocking(move || {
        dl_client.download_file(&file_id, MAX_VOICE_BYTES)
    })
    .await
    {
        Ok(Ok(b)) => b,
        Ok(Err(e)) => {
            let _ = send_platform_message(state, &bridge, chat_id, &e, &[], None).await;
            return;
        }
        Err(_) => return,
    };

    let data_dir = state.store.root().to_path_buf();
    let urls = state.chat.urls();
    let api_url = state
        .voice
        .api_url_override()
        .or(urls.voice_api)
        .or(voice_cfg.api_url);
    let api_key = voice_cfg.api_key_sealed.as_deref().and_then(|sealed| {
        state
            .connectors
            .key()
            .ok()
            .and_then(|k| crate::voice::open_voice_key(&k, sealed).ok())
    });
    let mode = voice_cfg.mode;
    let whisper_path = voice_cfg.whisper_path;
    let cancel = state.shutdown.clone();
    let transcript = match tokio::task::spawn_blocking(move || {
        crate::voice::transcribe_audio_with_settings(
            &data_dir,
            mode,
            whisper_path.as_deref(),
            api_url.as_deref(),
            &bytes,
            api_key.as_ref(),
            &cancel,
        )
    })
    .await
    {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => {
            let _ = send_platform_message(state, &bridge, chat_id, &e.to_string(), &[], None).await;
            return;
        }
        Err(_) => return,
    };

    let st = state.clone();
    let b2 = bridge.clone();
    let msg_id_str = message_id.to_string();
    let cid_owned = chat_id.to_owned();
    let duration_s = voice_note.duration;
    match tokio::task::spawn_blocking(move || {
        if let Some(reply_id) = reply_to_message_id.as_deref()
            && let Some(delivery) = st
                .store
                .find_chat_delivery_by_message(ChatPlatform::Telegram, &cid_owned, reply_id)
                .map_err(|e| e.to_string())?
        {
            return handle_reply_to_delivery(&st, &b2, &delivery, &transcript, &msg_id_str, true);
        }
        build_voice_confirm_reply(&st, &b2, &transcript, &msg_id_str, duration_s)
    })
    .await
    {
        Ok(Ok(reply)) => {
            deliver_reply(state, ChatPlatform::Telegram, chat_id, reply).await;
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, "Telegram voice reply handling failed");
            let msg_id = message_id.to_string();
            let _ = send_platform_message(
                state,
                &bridge,
                chat_id,
                "Could not process voice note right now.",
                &[],
                Some(&msg_id),
            )
            .await;
        }
        Err(_) => {}
    }
}

async fn run_slack_socket(state: AppState) {
    loop {
        if state.shutdown.is_cancelled() {
            return;
        }
        let bridge = state
            .store
            .get_chat_bridge(ChatPlatform::Slack)
            .ok()
            .flatten();
        let Some(bridge) =
            bridge.filter(|b| b.secrets_sealed.is_some() && b.enabled && b.config.enabled)
        else {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                () = state.chat.wake.notified() => continue,
                () = tokio::time::sleep(Duration::from_secs(5)) => continue,
            }
        };
        let Some(sealed) = bridge.secrets_sealed.clone() else {
            continue;
        };
        let Ok(key) = state.connectors.key() else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        let Ok(sec) = open_json::<SlackSecrets>(&key, ChatPlatform::Slack, &sealed) else {
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        let urls = state.chat.urls();
        let client = SlackClient::new(urls.slack.as_deref(), sec.app_token, sec.bot_token);
        let open_client = client.clone();
        let ws_url = match tokio::task::spawn_blocking(move || open_client.open_socket_url()).await
        {
            Ok(Ok(u)) => u,
            Ok(Err(err)) => {
                let _ = state
                    .store
                    .set_chat_bridge_health(ChatPlatform::Slack, None, Some(&err));
                tokio::select! {
                    () = state.shutdown.cancelled() => return,
                    () = state.chat.wake.notified() => {}
                    () = tokio::time::sleep(Duration::from_secs(3)) => {}
                }
                continue;
            }
            Err(_) => return,
        };

        let Ok((mut ws, _)) = tokio_tungstenite::connect_async(&ws_url).await else {
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                () = state.chat.wake.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(3)) => {}
            }
            continue;
        };
        let _ = state
            .store
            .set_chat_bridge_health(ChatPlatform::Slack, Some(now_ms()), None);

        loop {
            let next = tokio::select! {
                () = state.shutdown.cancelled() => return,
                () = state.chat.wake.notified() => break,
                msg = ws.next() => msg,
            };
            let text = match next {
                Some(Ok(WsMessage::Text(text))) => text,
                Some(Ok(WsMessage::Ping(payload))) => {
                    let _ = ws.send(WsMessage::Pong(payload)).await;
                    continue;
                }
                Some(Ok(WsMessage::Pong(_)))
                | Some(Ok(WsMessage::Binary(_)))
                | Some(Ok(WsMessage::Frame(_))) => continue,
                Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
            };
            let Some(event) = parse_socket_envelope(text.as_str()) else {
                continue;
            };
            match event {
                SlackSocketEvent::Ignore { envelope_id } => {
                    if let Some(id) = envelope_id {
                        let _ = ws
                            .send(WsMessage::Text(
                                json!({ "envelope_id": id }).to_string().into(),
                            ))
                            .await;
                    }
                }
                SlackSocketEvent::DirectMessage {
                    envelope_id,
                    channel_id,
                    user_id,
                    text,
                    ts,
                    thread_ts,
                } => {
                    // Acknowledge immediately before local store writes.
                    let _ = ws
                        .send(WsMessage::Text(
                            json!({ "envelope_id": envelope_id }).to_string().into(),
                        ))
                        .await;
                    let st = state.clone();
                    let chan = channel_id.clone();
                    let inbound = InboundText {
                        external_event_id: format!("slack:{envelope_id}"),
                        chat_id: channel_id,
                        user_id: user_id.clone(),
                        user_label: user_id,
                        text,
                        message_id: ts,
                        reply_to_message_id: thread_ts,
                    };
                    if let Ok(Ok(Some(reply))) = tokio::task::spawn_blocking(move || {
                        handle_inbound_message(&st, ChatPlatform::Slack, inbound)
                    })
                    .await
                    {
                        deliver_reply(&state, ChatPlatform::Slack, &chan, reply).await;
                    }
                }
                SlackSocketEvent::BlockAction {
                    envelope_id,
                    channel_id,
                    user_id,
                    message_ts,
                    callback_token,
                } => {
                    let _ = ws
                        .send(WsMessage::Text(
                            json!({ "envelope_id": envelope_id }).to_string().into(),
                        ))
                        .await;
                    let st = state.clone();
                    let chan = channel_id.clone();
                    let ts = message_ts.clone();
                    let cb = InboundCallback {
                        external_event_id: format!("slack:{envelope_id}"),
                        chat_id: channel_id,
                        user_id,
                        callback_token,
                        message_id: (!message_ts.is_empty()).then_some(message_ts),
                    };
                    if let Ok(Ok(Some(outcome))) = tokio::task::spawn_blocking(move || {
                        handle_inbound_callback(&st, ChatPlatform::Slack, cb)
                    })
                    .await
                    {
                        if let Some(edit) = outcome.edit_text
                            && !ts.is_empty()
                        {
                            let c = client.clone();
                            let ch = chan.clone();
                            let _ = tokio::task::spawn_blocking(move || {
                                c.update_message(&ch, &ts, &edit)
                            })
                            .await;
                        }
                        if let Some(follow) = outcome.follow_up {
                            let c = client.clone();
                            let ch = chan.clone();
                            let follow_copy = follow.clone();
                            if let Ok(Ok(sent_id)) = tokio::task::spawn_blocking(move || {
                                c.post_message(&ch, &follow_copy, &[], None)
                            })
                            .await
                                && let Some((company_id, task_id)) = outcome.follow_up_link_task
                            {
                                record_task_reply_delivery(
                                    &state,
                                    ChatPlatform::Slack,
                                    company_id,
                                    task_id,
                                    &chan,
                                    &sent_id,
                                    &follow,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
