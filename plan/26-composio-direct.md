# 26. Composio accounts read directly, every app and tool, and outside calls without approval

Approved and built 2026-12-10 (Build 119, API level 27, company migration `0023_composio_direct.sql`).

## 1. Why

Owners who already connected apps in their own Composio project were asked to sign in to each app a second time under `zh-<company id>`, could only see the first 50 apps or 128 tools per app, and always went through an approval inbox even when they trusted their agents to run outside tools right away.

## 2. Composio accounts read directly (`Import from Composio`)

1. **Discovery and storage**:
   - `ComposioClient::list_all_connected_accounts` pages `GET /api/v3/connected_accounts` across all `user_id` values (no `user_ids` filter) using `next_cursor` (falling back to `cursor` only when `next_cursor` is absent; an explicit `"next_cursor": null` or a repeated cursor stops paging).
   - Company migration `0023_composio_direct.sql` adds `composio_user_id TEXT` and `composio_imported INTEGER NOT NULL DEFAULT 0` to `connectors`, drops `connectors_composio_toolkit`, and replaces it with `CREATE UNIQUE INDEX connectors_composio_account ON connectors (composio_account_id) WHERE kind = 'composio' AND composio_account_id IS NOT NULL;`.
   - Each active connected account that does not yet have a connector in the company gets one with `composio_account_id = account.id`, `composio_user_id = Some(account.user_id)`, `composio_imported = true`, and `composio_version` pinned to the toolkit's current latest version (`get_toolkit`). Non-active accounts (`INITIATED`, `EXPIRED`, `FAILED`, `REVOKED`, `INACTIVE`, etc.) are not newly imported.
   - Multiple accounts for the same toolkit are separate connectors. When an account is the first connector for that toolkit in the company and only one new account of that toolkit arrives, its name is `<Toolkit>` (e.g. `Gmail`); when two or more exist (or arrive together), names include an account identifier `<Toolkit> (<label or id tail>)`, preferring any label/email returned by Composio and otherwise the trailing characters of the connected account ID.
   - Execution (`POST /api/v3.1/tools/execute/{slug}`) sends that connector's own `composio_user_id` (falling back to `zh-<company id>` for accounts created directly inside zerohead) and `composio_account_id`.
2. **Sync cadence and expiry**:
   - Runs manually via RPC `composio.import` (**Import from Composio** on Connectors and in Settings → Composio) and automatically at server startup and once an hour while a Composio project key is set.
   - Only records connectors (`ConnectorCreated` / `ConnectorUpdated` events); never starts, retries, or wakes an agent run.
   - When the full account list succeeds without error, any existing Composio connector whose account is now `EXPIRED`/`REVOKED`/`FAILED`/`INACTIVE` or vanished from the project is marked `expired` — preserving the connector, its grants, and its call history (`connector_calls`), never deleting them.
   - Accounts connected through zerohead's own sign-in (`zh-<company id>`) stay `imported: false`, keep working as before, and are unaffected except for normal status/expiry tracking.
   - On a computer with multiple companies, an account whose `user_id` is `zh-<other>` where `<other>` is a different company on the same computer is left to that company.
3. **Relied-upon Composio response shapes**:
   - Listed at the top of `crates/connectors/src/composio.rs` and checked against `docs.composio.dev`.

## 3. Every app

- `ComposioClient::list_toolkits` pages `GET /api/v3/toolkits` via cursor until exhausted (bounded only by a runaway safety page ceiling) using `limit=100` (or when `search` is present, passing `search` as before), keeping the existing per-request `list_timeout`.
- `composio.toolkits` returns featured toolkits first, then the rest alphabetically.
- In both the web Add connector picker (`AddConnectorForm.tsx`) and terminal UI (`crates/tui/src/composio.rs`), all returned toolkits are displayed (featured first, then the rest), with search filtering across the full catalog.

## 4. Every tool (safety ceiling: 5,000)

- The 128-tool cap per app (`Limits::max_tools = 128`) and the 16-page cap (`Limits::max_list_pages = 16`) and early `max_tools + 64` break in `list_tools_raw` are removed.
- `ComposioClient::list_tools_raw` pages `GET /api/v3/tools` via `next_cursor` / `cursor` until `next_cursor` is absent, subject only to a sane runaway safety ceiling of **5,000 tools** per connector (`Limits::max_tools = 5_000`, `Limits::max_tools_per_agent = 5_000`, `Limits::max_list_pages = 100`).

## 5. Outside calls without approval

- Company setting `outside_calls_need_approval: bool`, **default `true`** (today's behaviour), stored in `company_settings.outside_calls_need_approval` (`0023_composio_direct.sql`), exposed on `CompanySettings` and `companies.update_settings`, and surfaced in `CompanySettingsUpdated` events.
- When `false`:
  - Connector tools whose per-connector rule says `needs_approval` run immediately without creating or waiting on an `external_action` approval (and tool descriptions exposed to agents omit the "needs the owner's approval" note).
  - The call is still logged in `connector_calls` with `agent_id`, summary, argument/output redaction, and the connector's time limit unchanged.
  - Existing pending `external_action` approvals created while the setting was `true` remain pending and can still be approved or rejected by the owner.
- Web UI (gated at API level 27):
  - Settings → **Outside tools** card with switch **Ask me before outside tool calls** and explanatory line on what off means.
  - On each connector's detail page, when off, each tool's approval switch shows `"Off for every tool while Ask me before outside tool calls is off"` and cannot give a misleading impression that it will stop the agent.
- Terminal UI (gated at API level 27):
  - Home and connector detail pages show a one-line notice when `outside_calls_need_approval` is off.

## 6. Decided while building

- `composio.import` accepts optional `company_id`: when omitted (such as from Settings → Composio when no specific company context is forced, or background sync), it imports into every company on the computer and returns the list of imported connectors for the active/requested company; the web UI passes `activeCompanyId` when available so the caller sees what landed in the active company immediately.
- `ComposioAccountInfo` extracts an optional display label (`label`, `email`, `account_label`, or nested `state.val.email` / `params.email`) when Composio includes one, falling back to the `connected_account_id` (stripping `ca_` and keeping up to 12 characters, or the last 8 characters when longer) when disambiguating multiple accounts of the same toolkit (`"Gmail (1234abcd)"`).
- Disappearing vs transient error during sync: if `GET /api/v3/connected_accounts` fails on any page, import returns/logs the error and does **not** mark any connector `expired` so transient network faults never revoke connectors.
- `CompanySettings.outside_calls_need_approval` defaults to `true` via serde (`default = "default_true"`) so responses from older servers without the field decode cleanly to the safe default.
- Manual `composio.connect` accepts an optional `connector_id` to reconnect a specific connector (refusing when the stored connector belongs to a different toolkit); when omitted from Add connector, it matches an existing non-imported connector for that toolkit (`!composio.imported`) rather than colliding with an imported connector.
- Review fixes (2026-12-10): `ComposioImportResult` includes `skipped: i64` counting active remote accounts skipped during import (missing `user_id`, toolkit lookup/version issues, or insert conflicts such as a concurrent `composio.connect`), remote accounts are deduplicated by `id`, imported connectors without a `user_id` never fall back to `zh-<company id>`, `list_tools_raw` reports `FailureKind::TooLarge` when `max_tools` is reached with more pages remaining, and `Server::shutdown` joins the background `composio::sync_accounts` task.
