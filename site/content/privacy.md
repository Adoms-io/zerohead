---
title: Privacy policy
description: What zerohead, this website and zerohead Connect keep about you, and why.
---

Effective 14 December 2026.

zerohead runs on your own computer. Your companies, agents, tasks, memory and keys stay there, and we cannot see them. This page says what reaches us and what you can do about it.

Questions or requests: [support@zerohead.app](mailto:support@zerohead.app).

## zerohead on your computer

Everything zerohead keeps is in its data folder on your computer: your companies, tasks, runs, company memory, budgets and the keys you enter. Keys and connector credentials are sealed with a key that never leaves your computer.

Once a day, zerohead checks for a new version. It asks our download server which version is the newest and sends nothing about you: no account, no ID, no usage. You can turn the check off in Settings → Updates, or with `zerohead update --mode off`.

## This website

zerohead.app is a static site hosted by Cloudflare. It sets no cookies. Your browser stores your website appearance preferences locally. Change them with the design and light or dark buttons at the top of the page.

Cloudflare Web Analytics counts visits to the site. It sets no cookie and does not follow you to other sites. Cloudflare also keeps request logs, which include your IP address, as part of running the site. Downloads of zerohead come from Cloudflare's storage in the same way. When you download a release archive, our download server increments an aggregate daily counter in Cloudflare D1 grouped by release version, platform, and the country code Cloudflare attaches to the request (shown on [/stats](/stats)); no IP address, cookie, or identifier is stored in those counts.

## zerohead Connect

Connect is the optional service that lets you reach your computer from another device. You only use it if you sign up or pair a device. It keeps:

- **Your account:** your name, your email address and a hash of your password. We never see the password itself.
- **Your sessions:** when you sign in, the IP address and browser you signed in from, so a session can be checked and ended.
- **Your computers and devices:** their names, their public keys, and when each was last connected. A computer is first named by its system's host name when you link it; you can rename it in the list of your computers.
- **Pairing codes:** only as a hash. A code works for 10 minutes and its record is deleted a day later. To stop someone guessing a code, Connect counts wrong codes by a hash of the address they came from. Its logs record that a code was made, used or refused, with the computer's and device's IDs.
- **Notifications:** the address your browser gives for push notifications. The message itself is encrypted on your computer, and Connect cannot read it. That includes a live notification, which names the agents and what they are doing and is replaced in place until they are quiet. It goes straight from your computer to the push service, or encrypted through Connect. Connect keeps the address, not the message.
- **News by email:** whether you asked for news about zerohead by email, and the date you last changed that. See "Email from us" below.

Everything that passes between your devices and your computer through Connect is encrypted end to end. Connect carries it and cannot read it.

If you turn on Composio triggers, events from your apps reach your computer through Connect. Each event is sealed to your computer's key as soon as it arrives. Connect holds it until your computer takes it, for at most 72 hours.

If you turn on the **Chat bridge** for Telegram, Slack, or WhatsApp, your computer connects to those services using your own bot or app credentials (sealed locally on your computer). Unlike Connect, messages carried by Telegram Bot API, Slack, or WhatsApp Cloud API are **not end-to-end encrypted** with zerohead and are readable by those platforms' servers under their own privacy policies. By default zerohead sends company names, agent names, Inbox titles, and short body snippets (plus any replies or commands you send back); turning on **Titles only** limits outbound messages to 120-character headlines without body snippets. For WhatsApp, Meta's webhook deliveries pass through Connect sealed to your computer's key (the same 72-hour queue as triggers) and are verified locally against your Meta App Secret. If you opt in to API-based voice-note transcription instead of a local whisper binary, voice audio is sent directly from your computer to your chosen transcription provider using your own key.

## Email from us

We email you only if you asked. When you create a Connect account, the box **Email me news about zerohead** is unticked, and an account made before the box existed is not opted in. We send no other email: not to check your address, and not about your account.

If you tick the box, at sign-up or later in Settings at connect.zerohead.app:

1. Connect sends one email to your address asking you to confirm. Its link works once, for 48 hours, and Connect keeps it only as a hash. Until you press the link and confirm, you are not on any list.
2. When you confirm, we give your name and your email address to [Resend](https://resend.com), the service that sends our email, so it can send you news about zerohead. Resend gets nothing else from us.

The confirmation email is also sent through Resend, so Resend sees your address when you ask for it. Resend keeps its own record of the email it sends, under [its privacy policy](https://resend.com/legal/privacy-policy).

So that the box cannot be used to send email to someone else, Connect counts confirmation emails for a day: by account, and by a hash of the network address the request came from.

To stop, untick the box in Settings at connect.zerohead.app, or use the unsubscribe link in any email we send. Either way you are opted out at once, the box becomes unticked, and we delete your contact at Resend.

## Services you choose to use

zerohead can work with outside services you turn on: the AI tools your agents run on (such as Claude Code, Codex, Cursor or Antigravity), OpenRouter, Composio and the connectors you add. Your computer talks to them directly, with your own accounts and keys. When you connect an AI tool, run **Check**, refresh its models or once a day while zerohead runs, your computer asks that tool locally for the models and effort levels your account can use, without sending a prompt or spending tokens; zerohead keeps only the plan label if the tool reports one (such as "Claude Max" or "ChatGPT Free"), never your email address or account ID. When you use OpenRouter, zerohead fetches OpenRouter's public model list from `https://openrouter.ai/api/v1/models` without sending your key. With a Composio key saved, your computer reads the list of accounts connected in your Composio project when zerohead starts, once an hour, and when you press **Import from Composio**, so they appear as connectors. You can instead sign in through Composio's CLI on your computer. zerohead runs that program locally, signed in to your Composio account, and does not keep the CLI's key. Nothing from that sign-in goes through zerohead's services. Their IDs and states are kept in your company's database on your computer, and nowhere else. What you send outside services is covered by their own privacy policies, not this one.

## What we don't do

We don't sell your data, share it for advertising or use it to train AI models. We keep what is listed here only to run zerohead and Connect and, if you asked for it, to email you news about zerohead.

## Deleting your data

The data on your computer is yours. Removing zerohead's data folder deletes it.

In Connect, you can remove a paired device yourself in Settings → Remote access. Running `zerohead disconnect` on a computer unlinks it and deletes its record. To delete your Connect account and everything it holds, email [support@zerohead.app](mailto:support@zerohead.app) from the address you signed up with. If you were getting news by email, that also deletes your contact at Resend. You can also ask us for a copy of what we hold about you, or to correct it.

## Changes

If this policy changes, this page will say so, with a new date at the top.
