import { useState } from "react";
import { Link } from "react-router";
import { MessageSquare } from "lucide-react";
import {
  useAgents,
  useCancelChatPair,
  useChatBridgeStatus,
  useCompanies,
  useConfigureChatBridge,
  useRemoveChatBridge,
  useSetChatOptions,
  useStartChatPair,
  useTestChatBridge,
  useUnpairChatBridge,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasChatBridge, hasChatVoiceNotes } from "../api/serverInfo";
import type {
  ChatBridgeConfig,
  ChatChannelStatus,
  ChatPairCode,
  ChatPlatform,
  ChatVoiceTarget,
} from "../api/types";
import { canChangeComposioKey } from "../lib/composio";
import { formatErrorMessage } from "../lib/errors";
import { formatTimestamp } from "../lib/format";
import { Button, Card, Field, InlineAlert, Input, Select } from "./ui";

const PLATFORMS: Array<{ id: ChatPlatform; label: string }> = [
  { id: "telegram", label: "Telegram" },
  { id: "slack", label: "Slack" },
  { id: "whatsapp", label: "WhatsApp" },
];

const DEFAULT_CONFIG: ChatBridgeConfig = {
  enabled: true,
  titles_only: false,
  confirm_approvals: false,
  confirm_delete_by_reply: false,
  in_review_notify: false,
  max_tasks_per_hour: 10,
  voice_mode: "off",
  voice_confirm_first: true,
  voice_target: "task",
};

function stateLabel(channel: ChatChannelStatus | undefined): string {
  if (!channel) return "Checking…";
  switch (channel.state) {
    case "connected":
      return channel.paired_label ? `Connected (${channel.paired_label})` : "Connected";
    case "awaiting_pair":
      return "Awaiting pair";
    case "error":
      return "Error";
    case "disconnected":
    default:
      return channel.token_set ? "Paused" : "Not set up";
  }
}

/**
 * Settings → Chat bridge (`plan/35`, API level 40): Telegram (primary), Slack, and WhatsApp.
 * Hidden below CHAT_BRIDGE_API_LEVEL; read-only in remote Connect sessions.
 */
export function ChatBridgeCard() {
  const { connection, hosted, isRemote, activeCompanyId } = useApi();
  const statusQuery = useChatBridgeStatus();
  const companiesQuery = useCompanies();
  const configure = useConfigureChatBridge();
  const remove = useRemoveChatBridge();
  const startPair = useStartChatPair();
  const cancelPair = useCancelChatPair();
  const unpair = useUnpairChatBridge();
  const setOptions = useSetChatOptions();
  const testBridge = useTestChatBridge();

  const [tab, setTab] = useState<ChatPlatform>("telegram");
  const [telegramBotToken, setTelegramBotToken] = useState("");
  const [slackBotToken, setSlackBotToken] = useState("");
  const [appToken, setAppToken] = useState("");
  const [accessToken, setAccessToken] = useState("");
  const [phoneNumberId, setPhoneNumberId] = useState("");
  const [appSecret, setAppSecret] = useState("");
  const [verifyToken, setVerifyToken] = useState("");
  const [activePair, setActivePair] = useState<ChatPairCode | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const shown = hasChatBridge(connection.server);
  const voiceNotesEnabled = hasChatVoiceNotes(connection.server);
  const channel = statusQuery.data?.channels.find((c) => c.platform === tab);
  const config: ChatBridgeConfig = channel?.config ?? DEFAULT_CONFIG;
  const companies = companiesQuery.data ?? [];
  const selectedCompanyId = config.default_company_id ?? companies[0]?.id ?? activeCompanyId ?? null;
  const agentsQuery = useAgents(selectedCompanyId);

  if (!shown) return null;

  const mayChange = canChangeComposioKey({ hosted, isRemote });
  const busy =
    configure.isPending ||
    remove.isPending ||
    startPair.isPending ||
    cancelPair.isPending ||
    unpair.isPending ||
    setOptions.isPending ||
    testBridge.isPending;

  const agents = (agentsQuery.data ?? []).filter((a) => !a.archived_at);

  async function handleSaveCredentials(event: React.FormEvent) {
    event.preventDefault();
    setProblem(null);
    setNotice(null);
    try {
      if (tab === "telegram") {
        const trimmed = telegramBotToken.trim();
        if (!trimmed) return;
        await configure.mutateAsync({ platform: "telegram", bot_token: trimmed });
        setTelegramBotToken("");
      } else if (tab === "slack") {
        const app = appToken.trim();
        const bot = slackBotToken.trim();
        if (!app || !bot) return;
        await configure.mutateAsync({
          platform: "slack",
          app_token: app,
          bot_token: bot,
        });
        setAppToken("");
        setSlackBotToken("");
      } else {
        await configure.mutateAsync({
          platform: "whatsapp",
          access_token: accessToken.trim(),
          phone_number_id: phoneNumberId.trim(),
          app_secret: appSecret.trim(),
          verify_token: verifyToken.trim(),
        });
        setAccessToken("");
        setAppSecret("");
        setVerifyToken("");
      }
      setNotice("Credentials verified and sealed on this computer.");
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not save chat bridge credentials."));
    }
  }

  async function handleStartPair() {
    setProblem(null);
    setNotice(null);
    try {
      const res = await startPair.mutateAsync({ platform: tab });
      setActivePair(res.pair);
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not start pairing."));
    }
  }

  async function handleCancelPair() {
    setProblem(null);
    setNotice(null);
    try {
      await cancelPair.mutateAsync({ platform: tab });
      setActivePair(null);
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not cancel pairing."));
    }
  }

  async function handleUnpair() {
    setProblem(null);
    setNotice(null);
    try {
      await unpair.mutateAsync({ platform: tab });
      setActivePair(null);
      setNotice("Unpaired chat account.");
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not unpair."));
    }
  }

  async function handleRemove() {
    setProblem(null);
    setNotice(null);
    try {
      await remove.mutateAsync({ platform: tab });
      setActivePair(null);
      setNotice("Removed credentials and stopped bridge.");
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not remove chat bridge."));
    }
  }

  async function handleTest() {
    setProblem(null);
    setNotice(null);
    try {
      const res = await testBridge.mutateAsync({ platform: tab });
      setNotice(res.message);
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not send test message."));
    }
  }

  async function updateConfig(patch: Partial<ChatBridgeConfig>) {
    setProblem(null);
    setNotice(null);
    try {
      await setOptions.mutateAsync({
        platform: tab,
        config: { ...config, ...patch },
      });
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not update chat bridge options."));
    }
  }

  const pairForTab = activePair?.platform === tab ? activePair : null;

  return (
    <Card className="space-y-4 p-4 scroll-mt-4" data-testid="chat-bridge-card" id="chat-bridge">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <MessageSquare className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          Chat bridge
        </h2>
        <span data-testid="chat-bridge-state" className="text-xs text-[var(--text-secondary)]">
          {stateLabel(channel)}
        </span>
      </div>

      {/* Non-E2EE third-party privacy disclosure */}
      <div
        data-testid="chat-bridge-privacy-notice"
        className="rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] px-3 py-2.5 text-xs leading-relaxed text-[var(--text-secondary)]"
      >
        Unlike zerohead Connect, messages sent over Telegram, Slack, or WhatsApp are not end-to-end
        encrypted with zerohead and transit those platforms&apos; servers. When enabled, company
        names, agent names, Inbox titles, and (unless <strong>Titles only</strong> is on) short
        snippets leave this computer.
      </div>

      {/* Platform tabs */}
      <div className="flex flex-wrap gap-1.5" role="tablist" aria-label="Chat bridge platforms">
        {PLATFORMS.map((p) => {
          const active = tab === p.id;
          return (
            <button
              key={p.id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => {
                setTab(p.id);
                setProblem(null);
                setNotice(null);
              }}
              className={`rounded-md border px-3 py-1.5 text-xs font-medium transition-colors ${
                active
                  ? "border-[var(--border)] bg-[var(--accent-soft)] text-[var(--accent-text)]"
                  : "border-[var(--border)] bg-[var(--surface)] text-[var(--text-secondary)] hover:text-[var(--text)]"
              }`}
            >
              {p.label}
            </button>
          );
        })}
      </div>

      {problem ? <InlineAlert>{problem}</InlineAlert> : null}
      {notice ? (
        <p className="text-xs text-[var(--text-secondary)]" data-testid="chat-bridge-notice">
          {notice}
        </p>
      ) : null}
      {channel?.last_error ? <InlineAlert>{channel.last_error}</InlineAlert> : null}

      {!mayChange ? (
        <p className="text-xs text-[var(--text-muted)]" data-testid="chat-bridge-remote-readonly">
          Chat bridge credentials, pairing, and options can only be changed on the computer itself.
          You can still pause, unpair, or disconnect a channel from here.
        </p>
      ) : null}

      {/* Credential setup form */}
      {mayChange && !channel?.token_set ? (
        <form onSubmit={(e) => void handleSaveCredentials(e)} className="space-y-3">
          {tab === "telegram" ? (
            <Field
              label="Telegram bot token"
              htmlFor="chat-tg-token"
              hint="Create a bot with @BotFather and paste the token here. zerohead uses local long-polling with no open ports."
            >
              <Input
                id="chat-tg-token"
                type="password"
                autoComplete="off"
                placeholder="123456:ABC-DEF…"
                value={telegramBotToken}
                onChange={(e) => setTelegramBotToken(e.target.value)}
                disabled={busy}
              />
            </Field>
          ) : tab === "slack" ? (
            <>
              <Field
                label="Slack app-level token (Socket Mode)"
                htmlFor="chat-slack-app"
                hint="Starts with xapp-. Uses outbound Socket Mode WebSocket with no public webhook."
              >
                <Input
                  id="chat-slack-app"
                  type="password"
                  autoComplete="off"
                  placeholder="xapp-1-…"
                  value={appToken}
                  onChange={(e) => setAppToken(e.target.value)}
                  disabled={busy}
                />
              </Field>
              <Field label="Slack bot token" htmlFor="chat-slack-bot" hint="Starts with xoxb-.">
                <Input
                  id="chat-slack-bot"
                  type="password"
                  autoComplete="off"
                  placeholder="xoxb-…"
                  value={slackBotToken}
                  onChange={(e) => setSlackBotToken(e.target.value)}
                  disabled={busy}
                />
              </Field>
            </>
          ) : (
            <>
              <Field
                label="Meta Cloud API access token"
                htmlFor="chat-wa-access"
                hint="Inbound WhatsApp events require zerohead Connect to relay signed webhooks."
              >
                <Input
                  id="chat-wa-access"
                  type="password"
                  autoComplete="off"
                  value={accessToken}
                  onChange={(e) => setAccessToken(e.target.value)}
                  disabled={busy}
                />
              </Field>
              <Field label="Phone Number ID" htmlFor="chat-wa-phone">
                <Input
                  id="chat-wa-phone"
                  autoComplete="off"
                  value={phoneNumberId}
                  onChange={(e) => setPhoneNumberId(e.target.value)}
                  disabled={busy}
                />
              </Field>
              <Field label="Meta App Secret" htmlFor="chat-wa-secret">
                <Input
                  id="chat-wa-secret"
                  type="password"
                  autoComplete="off"
                  value={appSecret}
                  onChange={(e) => setAppSecret(e.target.value)}
                  disabled={busy}
                />
              </Field>
              <Field label="Webhook Verify Token" htmlFor="chat-wa-verify">
                <Input
                  id="chat-wa-verify"
                  type="password"
                  autoComplete="off"
                  value={verifyToken}
                  onChange={(e) => setVerifyToken(e.target.value)}
                  disabled={busy}
                />
              </Field>
            </>
          )}
          <Button type="submit" size="sm" disabled={busy}>
            Save &amp; verify credentials
          </Button>
        </form>
      ) : null}

      {/* Configured state: bot label, pairing, options */}
      {channel?.token_set ? (
        <div className="space-y-3 border-t border-[var(--border)] pt-3">
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-[var(--text-secondary)]">
            <span>
              Bot: <strong className="text-[var(--text)]">{channel.bot_label ?? "Configured"}</strong>
              {channel.paired_label ? (
                <>
                  {" "}· Paired with{" "}
                  <strong className="text-[var(--text)]">{channel.paired_label}</strong>
                </>
              ) : null}
            </span>
            {channel.last_connected_at ? (
              <span className="text-[var(--text-muted)] tabular-nums">
                Last seen {formatTimestamp(channel.last_connected_at)}
              </span>
            ) : null}
          </div>

          {channel.hook_url ? (
            <p className="text-xs text-[var(--text-muted)] break-all">
              Webhook URL: <code className="font-mono text-[var(--text)]">{channel.hook_url}</code>
            </p>
          ) : null}

          {/* Pairing controls */}
          {!channel.paired && mayChange ? (
            <div className="space-y-2 rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3">
              {pairForTab ? (
                <>
                  <p className="text-xs text-[var(--text-secondary)]">
                    Open a private DM with your bot and send this code within 10 minutes:
                  </p>
                  <p
                    data-testid="chat-pair-code"
                    className="font-mono text-sm font-semibold text-[var(--text)]"
                  >
                    /pair {pairForTab.code}
                  </p>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => void handleCancelPair()}
                  >
                    Cancel code
                  </Button>
                </>
              ) : (
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-xs text-[var(--text-secondary)]">
                    Generate a one-time code to bind your private chat.
                  </span>
                  <Button size="sm" disabled={busy} onClick={() => void handleStartPair()}>
                    Generate pairing code
                  </Button>
                </div>
              )}
            </div>
          ) : null}

          {/* Options */}
          <div className="space-y-2.5">
            <label className="flex items-start gap-2.5 text-xs text-[var(--text)]">
              <input
                type="checkbox"
                checked={config.titles_only}
                disabled={!mayChange || busy}
                onChange={(e) => void updateConfig({ titles_only: e.target.checked })}
                className="mt-0.5"
              />
              <span>
                <strong>Titles only</strong> — omit body snippets and send only the 120-character
                headline.
              </span>
            </label>

            <label className="flex items-start gap-2.5 text-xs text-[var(--text)]">
              <input
                type="checkbox"
                checked={config.confirm_approvals}
                disabled={!mayChange || busy}
                onChange={(e) => void updateConfig({ confirm_approvals: e.target.checked })}
                className="mt-0.5"
              />
              <span>
                <strong>Require typed confirmation for approvals</strong> — reply with a short code
                instead of one-tap Approve. Agent deletion always requires the app.
              </span>
            </label>

            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
              <Field label="Default company" htmlFor="chat-default-company">
                <Select
                  id="chat-default-company"
                  value={config.default_company_id ?? ""}
                  disabled={!mayChange || busy}
                  onChange={(e) =>
                    void updateConfig({
                      default_company_id: e.target.value || undefined,
                      default_agent_id: undefined,
                    })
                  }
                >
                  <option value="">First company</option>
                  {companies.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.name}
                    </option>
                  ))}
                </Select>
              </Field>

              <Field label="Default intake agent" htmlFor="chat-default-agent">
                <Select
                  id="chat-default-agent"
                  value={config.default_agent_id ?? ""}
                  disabled={!mayChange || busy}
                  onChange={(e) =>
                    void updateConfig({
                      default_agent_id: e.target.value || undefined,
                    })
                  }
                >
                  <option value="">Require @Agent (or sole top agent)</option>
                  {agents.map((a) => (
                    <option key={a.id} value={a.id}>
                      {a.name}
                    </option>
                  ))}
                </Select>
              </Field>
            </div>

            {voiceNotesEnabled ? (
              <div className="space-y-2.5">
                <label className="flex items-start gap-2.5 text-xs text-[var(--text)]">
                  <input
                    type="checkbox"
                    checked={config.voice_confirm_first}
                    disabled={!mayChange || busy}
                    onChange={(e) => void updateConfig({ voice_confirm_first: e.target.checked })}
                    className="mt-0.5"
                  />
                  <span>
                    <strong>Confirm voice notes before acting</strong> — show Save note, Create
                    task, and Cancel buttons first. Voice notes target applies when confirmation is
                    turned off.
                  </span>
                </label>

                <Field label="Voice notes target" htmlFor="chat-voice-target">
                  <Select
                    id="chat-voice-target"
                    value={config.voice_target ?? "task"}
                    disabled={!mayChange || busy}
                    onChange={(e) =>
                      void updateConfig({ voice_target: e.target.value as ChatVoiceTarget })
                    }
                  >
                    <option value="task">Task</option>
                    <option value="note">Note</option>
                    <option value="note_and_task">Note + task</option>
                  </Select>
                </Field>
                <p className="text-xs text-[var(--text-muted)]">
                  Voice transcription mode and API key are configured in{" "}
                  <Link to="/settings/tools#voice" className="text-[var(--text)] underline">
                    Settings → Tools &amp; integrations → Voice
                  </Link>
                  .
                </p>
              </div>
            ) : null}
          </div>

          {/* Actions */}
          <div className="flex flex-wrap gap-2 pt-1">
            {channel.paired ? (
              <Button size="sm" variant="secondary" disabled={busy} onClick={() => void handleTest()}>
                Send test message
              </Button>
            ) : null}
            {config.enabled ? (
              <Button
                size="sm"
                variant="secondary"
                disabled={busy}
                onClick={() => void updateConfig({ enabled: false })}
              >
                Pause
              </Button>
            ) : mayChange ? (
              <Button
                size="sm"
                variant="secondary"
                disabled={busy}
                onClick={() => void updateConfig({ enabled: true })}
              >
                Resume
              </Button>
            ) : null}
            {channel.paired ? (
              <Button size="sm" variant="secondary" disabled={busy} onClick={() => void handleUnpair()}>
                Unpair
              </Button>
            ) : null}
            <Button size="sm" variant="danger" disabled={busy} onClick={() => void handleRemove()}>
              Disconnect
            </Button>
          </div>
        </div>
      ) : null}
    </Card>
  );
}
