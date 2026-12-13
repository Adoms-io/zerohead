---
title: Phone and Telegram approvals
description: Watch running agents, approve risky actions, pick decision options, and create quick tasks from your phone using zerohead Connect or a single-owner Chat bridge.
seo:
  title: Approve AI agent actions from your phone or Telegram · zerohead
---

Local-first should not mean chained to your desk. When an agent pauses to ask for approval before sending an email, opening a pull request, or choosing between two options, you should be able to review the details and unblock it from your phone without exposing your computer on the public internet.

zerohead gives you two ways to steer your local server from a phone — both require **zero inbound ports** on your computer and let you choose the exact privacy tradeoff you want.

## Option 1: zerohead Connect (end-to-end encrypted web app)

**[zerohead Connect](/docs/using-zerohead/remote-access)** (`connect.zerohead.app`) is the full zerohead web app on your phone, connected to your computer through an outbound relay that cannot read your traffic:

- **End-to-end encrypted:** Everything between your phone browser and your computer — tasks, diffs, company memory, approval details, and [media attachments](/docs/using-zerohead/media-attachments) (delivered in encrypted chunks) — is encrypted end to end. The relay carries ciphertext only.
- **No inbound ports:** Your local `zerohead serve` process holds a single outbound connection to the relay.
- **Fast pairing without an account on the phone:** Open **Settings → Remote access → Pair a device** on your computer to generate a one-time 10-minute code, type it at `connect.zerohead.app`, and add it to your iPhone or Android home screen. Your computer lists every paired device and can **Refuse** or **Remove** any device at any time.
- **Push alerts and live status:** Turn on **[Notifications](/docs/using-zerohead/notifications)** per device for approvals, blocked questions, budget warnings, failed runs, and routine results, plus a single live status notification that updates in place while agents work and clears automatically when everything is quiet. Notifications never wake an agent.

*(The hosted Connect service's free plan allows one computer and one other device.)*

## Option 2: Chat bridge (Telegram, Slack, or WhatsApp)

If you prefer answering from a chat app you already check all day, turn on the optional **[Chat bridge](/docs/using-zerohead/chat-bridge)** for **Telegram**, **Slack**, or **WhatsApp**:

| Platform | How it connects | Inbound port or Connect needed? |
|---|---|---|
| **Telegram** | Local outbound HTTPS long-polling (`getUpdates`) straight from `zerohead serve` | Neither (outbound HTTPS only) |
| **Slack** | Outbound Slack Socket Mode (WebSocket + HTTPS) | Neither (outbound WSS + HTTPS only) |
| **WhatsApp** | Meta Cloud API webhook sealed through Connect's queue and verified locally against your Meta App Secret | Connect link required (no open port on your computer) |

### Single-owner allowlist and safety controls

- **Strict single-owner pairing:** You generate a 10-minute pairing code on your local computer and DM `/pair <CODE>` to your bot from one private chat. Group chats, channels, and every other user are silently dropped with no reply.
- **One-tap approvals and decisions:** Standard approvals (`external_action`, `hire_agent`) show **Approve** and **Reject** buttons (or typed `APPROVE <code>` / `REJECT <code>` when **Require typed confirmation for approvals** is on). Decision items show one button per option, and swiping to reply on a question answers the task directly.
- **High-risk guardrails stay local:** Deleting an agent (`delete_agent`) **never** gets a one-tap approve button in chat — you must confirm it in the web app or terminal UI. Saving bot tokens, pairing, resuming a paused channel, and changing options are computer-local only, while pausing or disconnecting a channel works remotely so you can cut access from anywhere.
- **In-place sync:** When you decide an approval in the web app, terminal UI, or chat, zerohead edits the original chat message to remove stale buttons and record the outcome.
- **Quick tasks and commands:** Send `/status`, `/inbox`, `/companies`, `/use <name>`, `/pause <agent>`, `/resume <agent>`, or plain text (`@Agent ...`, `@Team ...`, or routed to your default intake agent, rate-limited to 10 tasks/hour by default).
- **Optional Telegram voice notes:** Off by default. When enabled, zerohead transcribes Telegram voice notes locally (`whisper-cli`) or through an opt-in OpenAI-compatible transcription API, and asks for **Create task / Cancel** confirmation before starting work.

## Privacy boundary: Connect vs. Chat bridge

Be explicit about what leaves your computer:

- **zerohead Connect** is **end-to-end encrypted** between your device and your computer; the Connect relay cannot read your content.
- **Chat bridge (Telegram, Slack, WhatsApp)** sends messages through those third-party chat servers **without end-to-end encryption** with zerohead, so those platforms can read the messages under their own privacy policies.
- If you want chat alerts without sending task bodies through a chat provider, enable **Titles only (no body snippets)** in **Settings → Chat bridge** (or press `t` in the terminal UI). zerohead will send only the company name, agent name, item kind, and a 120-character headline — then tap over to zerohead Connect when you want to read the full details.

## Next steps

- [Remote access documentation](/docs/using-zerohead/remote-access)
- [Chat bridge documentation](/docs/using-zerohead/chat-bridge)
- [Notifications](/docs/using-zerohead/notifications)
- [Inbox and reporting up](/docs/using-zerohead/inbox)
