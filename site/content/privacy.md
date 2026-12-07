---
title: Privacy policy
description: What zerohead, this website and zerohead Connect keep about you, and why.
---

Effective 7 December 2026.

zerohead runs on your own computer. Your companies, agents, tasks, memory and keys stay there, and we cannot see them. This page says what reaches us and what you can do about it.

Questions or requests: [support@zerohead.app](mailto:support@zerohead.app).

## zerohead on your computer

Everything zerohead keeps is in its data folder on your computer: your companies, tasks, runs, company memory, budgets and the keys you enter. Keys and connector credentials are sealed with a key that never leaves your computer.

Once a day, zerohead checks for a new version. It asks our download server which version is the newest and sends nothing about you: no account, no ID, no usage. You can turn the check off in Settings → Updates, or with `zerohead update --mode off`.

## This website

zerohead.app is a static site hosted by Cloudflare. It sets no cookies and has no forms.

Cloudflare Web Analytics counts visits to the site. It sets no cookie and does not follow you to other sites. Cloudflare also keeps request logs, which include your IP address, as part of running the site. Downloads of zerohead come from Cloudflare's storage in the same way.

## zerohead Connect

Connect is the optional service that lets you reach your computer from another device. You only use it if you sign up or pair a device. It keeps:

- **Your account:** your name, your email address and a hash of your password. We never see the password itself.
- **Your sessions:** when you sign in, the IP address and browser you signed in from, so a session can be checked and ended.
- **Your computers and devices:** the names you give them, their public keys, and when each was last connected.
- **Pairing codes:** only as a hash. A code works for 10 minutes and its record is deleted a day later. To stop someone guessing a code, Connect counts wrong codes by a hash of the address they came from. Its logs record that a code was made, used or refused, with the computer's and device's IDs.
- **Notifications:** the address your browser gives for push notifications. The message itself is encrypted on your computer, and Connect cannot read it.

Everything that passes between your devices and your computer through Connect is encrypted end to end. Connect carries it and cannot read it.

If you turn on Composio triggers, events from your apps reach your computer through Connect. Each event is sealed to your computer's key as soon as it arrives. Connect holds it until your computer takes it, for at most 72 hours.

## Services you choose to use

zerohead can work with outside services you turn on: the AI tools your agents run on (such as Claude Code, Codex or Cursor), OpenRouter, Composio and the connectors you add. Your computer talks to them directly, with your own accounts and keys. What you send them is covered by their own privacy policies, not this one.

## What we don't do

We don't sell your data, share it for advertising or use it to train AI models. We keep what is listed here only to run zerohead and Connect.

## Deleting your data

The data on your computer is yours. Removing zerohead's data folder deletes it.

In Connect, you can remove a paired device yourself in Settings → Remote access. Running `zerohead disconnect` on a computer unlinks it and deletes its record. To delete your Connect account and everything it holds, email [support@zerohead.app](mailto:support@zerohead.app) from the address you signed up with. You can also ask us for a copy of what we hold about you, or to correct it.

## Changes

If this policy changes, this page will say so, with a new date at the top.
