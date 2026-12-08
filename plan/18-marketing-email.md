# 18: Email about zerohead, only for those who ask

A Connect account can ask for news about zerohead by email. Nobody is emailed who did not ask, and asking needs a confirmation from the address itself.

> **Status: Decided by the owner 2026-12-08 and built the same day** (milestones 1–8; §10 has what was decided while building). API level 15 (`marketing_opt_in` on `connect.account`); Connect migration `0006_marketing.sql`; `connect/PROTOCOL.md` §13 (revision 4). It is dormant until the owner sets the four Resend settings (`connect/README.md`, "Turning it on"). Only a stand-in has answered as Resend.

## 1. What the owner decided (2026-12-08)

The owner asked whether zerohead stores user emails and whether that allows marketing email. Only Connect accounts give an email (D1's `user` table); `emailVerified` is never set and Connect sent no email; the privacy policy said "only to run zerohead and Connect". The owner then decided:

1. **Sign-up gets an unticked box**, "Email me news about zerohead", on all three sign-up paths: the hosted app's Create account, the local app's Settings → Pair a device, and the terminal UI's Pair a device. The choice is stored with its date.
2. **The privacy policy and its date change in the same pull request.**
3. **The email service is Resend.**
4. **Existing accounts are never emailed unless they opt in**: a checkbox in Settings, which also becomes unticked when someone unsubscribes from an email.
5. **Double opt-in** ("Add the things you've suggested"). Ticking the box, at sign-up or in Settings, stores **pending** and sends one confirmation email. Only pressing its link opts the person in and adds them to Resend. Opting out never needs confirming.
6. **The checkbox lives in Settings on connect.zerohead.app.** The computer's own app says where to change it.

## 2. Resend's API, as read on 2026-12-08

From `https://resend.com/docs` (the pages named below, fetched as Markdown) and Svix's `https://docs.svix.com/receiving/verifying-payloads/how-manual`:

- **Every call:** `https://api.resend.com`, `Authorization: Bearer <key>`, and a `User-Agent` header, without which the API answers 403 (`api-reference/introduction`). 10 requests a second per team; a 429 carries `retry-after` (`api-reference/rate-limit`).
- **Contacts are global** since November 2025: one contact per email address, in zero or more **segments**. The Audiences API is deprecated (`dashboard/contacts/migrating-from-audiences-to-segments`). A contact must be in a segment to get a broadcast (`dashboard/contacts/introduction`).
- **Create:** `POST /contacts` with `email`, `first_name`, `unsubscribed`, `segments: [{id}]` (`api-reference/contacts/create-contact`). **Update:** `PATCH /contacts/<email>` (`update-contact`). **Add to a segment:** `POST /contacts/<email>/segments/<segment id>` (`add-contact-to-segment`). **Delete:** `DELETE /contacts/<email>` (`delete-contact`). What `POST /contacts` answers for an address that is already a contact is not written anywhere in the docs.
- **Send:** `POST /emails` with `from`, `to`, `subject`, `text`, `html`; an `Idempotency-Key` header makes a repeat within 24 hours send nothing (`api-reference/emails/send-email`, `dashboard/emails/idempotency-keys`). `from` must be on a domain verified in Resend.
- **Unsubscribing** from a broadcast is Resend's own link and page. It sets the contact's `unsubscribed`, or opts it out of a topic (`dashboard/contacts/managing-unsubscribe-list`). Resend's docs advise deleting contacts who unsubscribed.
- **Webhooks:** `contact.updated` (with `data.email` and `data.unsubscribed`), `contact.deleted`, `contact.topics.updated` (`data.email`, `data.topics[].subscription`) (`webhooks/contacts/*`). Each call is signed by Svix: headers `svix-id`, `svix-timestamp` (seconds) and `svix-signature` (a space-separated list of `v1,<base64>`); the signature is HMAC-SHA256 of `<id>.<timestamp>.<raw body>` with the base64 part of the `whsec_` secret. A message that is sent again keeps its `svix-id`. A call that is not answered 2xx is tried again for about 28 hours, and an endpoint that keeps failing is switched off (`webhooks/retries-and-replays`).

## 3. The record (D1, `0006_marketing.sql`)

- **`marketing_choices`** (`user_id` primary key, `status`, `changed_at`): the account's choice, `off`, `pending` or `on`, and when it last changed. **No row means off**, so accounts made before this need nothing, and a write that fails leaves nobody opted in.
- **`marketing_confirmations`** (`token_hash` primary key, `user_id`, `created_at`, `expires_at`, `used_at`): the links sent. Only the SHA-256 of a token is kept.
- **`marketing_outbox`** (`email` primary key, `seq`, `attempts`, `next_attempt_at`, `locked_until`, `last_error`, `created_at`): the addresses whose Resend contact is not yet known to match the record.
- **`marketing_webhook_ids`** (`id` primary key, `seen_at`): the webhook messages already acted on.
- **A trigger on `user`**: deleting an account whose choice is `on` puts its address in the outbox, so its contact is removed.

**Sign-up.** The sign-up request may carry `marketing_opt_in: true`. The Worker takes that field out of the body before Better Auth reads it and gives the request's Better Auth instance a `databaseHooks.user.create.after` hook, which writes the choice for the user id Better Auth has just made: `pending` when the field was `true`, `off` for anything else. So the choice is written inside the request that makes the account, only for that account, and a sign-up can only ever produce `off` or `pending`. It is not a Better Auth additional field: that would be a column a session could set through `/api/auth/update-user`, past the confirmation.

## 4. Double opt-in

- **Ticking** (sign-up or Settings) sets `pending` and sends one email with a link. Nothing goes to Resend's contacts.
- **The link** is `<service>/confirm-email#t=<token>`. The token is 32 random bytes; only its hash is stored; it works once and for **48 hours** (long enough to open the email the next evening, short for a link that changes something). A new link, or an opt-out, deletes the account's older links.
- **The link does not confirm when it is opened**, because mail scanners open links. It opens a small screen of the hosted app (no session needed, under the app's Content-Security-Policy) with one button, **Yes, email me news**, which posts the token (`POST /v1/marketing/confirm`). The token is in the fragment, so the service's logs never see it, and the screen takes it out of the address at once.
- **Confirming** is one transaction: the unused, unexpired link is marked used, the choice goes from `pending` to `on` with the date, and the address is put in the outbox. Pressed again, the link says "already confirmed" and changes nothing. An expired link, a link that was replaced, and a link of someone who has since opted out say so in plain words and change nothing.
- **The email is sent once per press and is never retried by itself**: a token kept only as a hash cannot be sent again, and an email that arrives days late is worse than none. Settings shows "Check your email to confirm" with **Send it again**, which makes a new link.
- **Limits**, so the box cannot be used to send email to a stranger: for one account (one email address, which cannot be changed) at most 1 confirmation email in 5 minutes and 3 in 24 hours; for one network address (the pairing code's rule: a keyed hash of `CF-Connecting-IP`, an IPv6 /64 as one) at most 5 in 24 hours, sign-ups included. Over a limit, the choice is still stored as `pending` and no email goes. An email Resend did not accept does not count.
- **Opting out** is immediate from any state: the choice becomes `off`, the links are deleted, and, when the choice was `on`, the address goes to the outbox.

## 5. Resend

- **Settings** (all four, or the feature is dormant): `RESEND_API_KEY` (a key with full access: a sending-only key cannot manage contacts, `api-reference/api-keys/create-api-key`), `RESEND_WEBHOOK_SECRET`, `RESEND_FROM` (the sender, such as `zerohead <news@zerohead.app>`, on a domain verified in Resend) and `RESEND_SEGMENT_ID` (the segment broadcasts are sent to). All four are set with `wrangler secret put`: secrets are kept across deploys, while a plain variable set in the dashboard is dropped by the next one. All or nothing, so email can never go out while unsubscribes cannot come back.
- **Dormant:** choices are stored, a tick stays `pending`, no email is sent, the outbox waits, the webhook route answers 404, and Settings says the email can't be sent yet. When the four are set, the waiting outbox is sent by the next cron run.
- **The outbox is the wanted state, not a log.** A row says only "this address needs syncing". When it runs, it reads the record: an account with that address whose choice is `on` → the contact is created (`POST /contacts` with the first name and the segment); when Resend refuses that (the address is already a contact), it is updated (`PATCH`, `unsubscribed: false`) and added to the segment; a create refused for the key, the rate or by a failure is not followed by an update (§10). Anything else, a deleted account included → `DELETE /contacts/<email>`, where 404 is success. So a retry of an old opt-in can never undo a later opt-out.
- **Opt-out removes the contact** instead of marking it unsubscribed: Resend then holds nothing about someone who said no, which is what the privacy policy promises and what Resend's own docs advise. The record in D1 decides who is added, so nobody comes back without a new confirmation.
- **Every change reaches Resend.** A row is tried at once (`waitUntil`) and by a Cron Trigger every 5 minutes, with a wait that doubles from 1 minute to 6 hours. It is deleted only when Resend accepted the call and the row did not change meanwhile (`seq`); a row being tried is leased for a minute, so two tries never race. A row is never dropped.
- **The webhook** is `POST /webhooks/resend`. The body is read raw (at most 256 KB) and the Svix signature is checked with WebCrypto before anything is parsed; a timestamp more than 5 minutes off is refused. It can only turn a choice **off**: `contact.updated` with `unsubscribed: true`, `contact.deleted`, and `contact.topics.updated` with any `opt_out`, for an account whose choice is `on` and was not changed after the event was made. Everything else is answered and ignored, so the echoes of Connect's own calls do nothing. The message id is recorded in the same transaction as the change; a message seen before is answered 2xx and changes nothing, since a refusal would make Resend try again and, in the end, switch the endpoint off.
- **Account deletion:** Connect has no route that deletes an account (the privacy policy says to email support; the owner deletes the `user` row by hand). The trigger of §3 queues the removal, so the by-hand step needs nothing more.
- **Tests** inject a `fetch` that stands in for Resend, with secrets made up when they run. For a local run only, `RESEND_API_URL` may name a loopback `http` address in place of `https://api.resend.com`; any other value is ignored.

## 6. The protocol and the computer

- `POST /api/auth/sign-up/email` takes `marketing_opt_in` (optional, a boolean). `GET /v1/me/marketing`, `PUT /v1/me/marketing` (`{opt_in}`) and `POST /v1/me/marketing/resend` are for the session's own account; a paired device's credential gets `401`, as on every account route. `POST /v1/marketing/confirm` takes a link's token. `connect/PROTOCOL.md` §13.
- `ConnectAccountParams` gains `marketing_opt_in` (optional). The server passes it to `sign_up_with_password`, which sends the field only when it is `true`. An older computer sends nothing, which is "not opted in". **API level 15**: the app and the terminal UI show the box and send the field only at level 15.
- The password rules are unchanged.

## 7. The screens

- **The box**, on all three sign-up forms: "Email me news about zerohead", unticked, never required. Under it: "Resend sends the email. We ask you to confirm by email first, and you can unsubscribe at any time."
- **Hosted Settings → News by email**, only when signed in with an account (a device paired by code sees no card). The box is ticked for `pending` and `on`. `pending` says "Check your email to confirm", with **Send it again**; dormant, it says "The confirmation email can't be sent yet. Your choice is kept." One press is one call.
- **The local app's Pair a device**, once linked, says: "News by email is set in Settings at connect.zerohead.app."
- **The terminal UI**: the sign-up form's last field, "Email me news about zerohead", No or Yes, No first.
- The hosted sign-in screen said "No email is sent"; it now says the address is not checked and that email is sent only to those who ask.

## 8. Left out

- **Settings on the computer itself.** The local server keeps no account session (it signs in for one call and signs out), so the box would need the computer's own credential to speak for the account, a new kind of permission. Not built.
- **An account with no computer linked** has no Settings screen in the hosted app, so it changes its choice from the link in an email, or after linking.
- **Spam complaints and bounces** (`email.complained`, `email.bounced`) do not untick the box; Resend suppresses those addresses itself.

## 9. Milestones

1. Connect: the migration, the record, the routes. 2. Resend, the outbox, the confirmation email, the webhook. 3. `crates/core`, `crates/link`. 4. The server. 5. The hosted app. 6. The local app. 7. The terminal UI. 8. The docs and the privacy policy.

## 10. Decided while building

- **A replayed webhook message is answered `200` with `duplicate: true`**, not refused. Resend tries a message that is not answered 2xx again for about 28 hours and switches an endpoint that keeps failing off, so a refusal would cost the endpoint. The message still does nothing the second time.
- **The webhook queues the removal it causes.** When an unsubscribe at Resend turns a choice off, the address goes to the outbox like any other opt-out, so the contact is deleted there too. It cannot loop: the deletion's own `contact.deleted` finds a choice that is already `off` and does nothing.
- **An event older than the choice is ignored** (its `created_at` against `changed_at`), so a late unsubscribe cannot undo a confirmation made after it. An event with no readable time counts as new, since it can only turn a choice off.
- **Ticking twice sends one email.** A tick on a choice that is already `pending` or `on` changes nothing and sends nothing; **Send it again** is the only way to ask for another.
- **A link is made only for a choice that is `pending`**, checked by the statement that makes it (`createLink`: one `INSERT … SELECT … WHERE EXISTS`). A sign-up's email goes after the answer, so an opt-out can come first; then no link is made, no email is sent and the limits count nothing. `PUT` answers `confirmation: null` for it and **Send it again** its `409 not_pending`. An opt-out that comes while the email is on its way to Resend cannot be held back by the database; it deletes the link, so that email's link does nothing.
- **The confirmation email's idempotency key** is taken from the link's hash, so the same link is never sent twice whatever is tried again below.
- **What `POST /contacts` answers for an existing contact is not in Resend's docs**, so a refusal is followed by an update and an add to the segment, and those decide. Not every refusal: a redirect, a refused key (`401`, `403`), the rate limit (`429`) and a failure (`500` and up) are never about the contact, so the row waits after that one call and no second call is spent against Resend's rate. The list names what is left out, not what is let through, because a wrong guess at the status of an existing contact would leave an opt-in waiting for good.
- **`/webhooks/*` other than Resend's route is `404`** from the service, never the app's page.
- **The box is one component** (`web/src/components/NewsByEmailBox.tsx`) on both web sign-up forms and in Settings, with the same words. The Settings card and the confirmation screen (`web/src/hosted/marketing.tsx`) are part of the hosted build only.
- **The confirmation screen is drawn before anything about a session is asked**: `/confirm-email` renders by itself, reads `#t=` and takes it out of the address. Reading changes nothing and the address is cleared in an effect, once the screen holds the token, so a render that React makes twice (`<StrictMode>`) or throws away and makes again still has the token.
- **The local line names the service the computer is linked to**, not always `connect.zerohead.app`: "News by email is set in Settings at <address>."
- **The terminal UI's field says the box's words in its hint** ("for a new account · Resend sends the email · you confirm by email first · unsubscribe at any time", two rows of an 80-column terminal); Yes on a sign-in is not sent.
- **The terminal form keeps the service's answer on screen.** With the fifth field the account form fills an 80×24 terminal, and a refusal ("That email or password is not right.") was drawn below the last row. A form that has an answer now gives up its top rows for it (`render_form` in `crates/tui/src/settings_ui.rs`).
- **A call to Resend never follows a redirect** (`redirect: "manual"`, as the push relay does): a redirect answer is a failed call.
- **The counts of confirmation emails are deleted once their day is over**, by the Cron Trigger's run, so the privacy policy's "for a day" holds.
- **The whole flow runs in the email stage of `pnpm --dir connect interop`** (`connect/scripts/interop-email.ts`): the service in the local Workers runtime with its migrations applied by wrangler, the real `zerohead serve`, two browsers, and a stand-in for Resend on loopback (`RESEND_API_URL`).
- **The box's label starts with "Email"**, so a browser test that looks for the address field by its label asks for it exactly (`getByLabel("Email", { exact: true })`); the interop stages do.
- **The box in Settings shows what the service holds**: it changes when the service has answered, not at the press.
- **Not built:** nothing shows the date of the choice on screen (it is stored and returned as `changed_at`); nothing emails on a bounce or a complaint; no account-deletion route was added.
