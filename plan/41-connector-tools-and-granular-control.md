# 41. Compact Connector Tools, Per-Tool Enable/Disable, and Granular Access Control

Status: planned (targets `API_LEVEL = 41`, company migration `0030_connector_tool_controls.sql`). Builds on `plan/05` (connectors & approvals), `plan/11` / `plan/26` / `plan/28` (Composio toolkits & outside call approval), and `plan/25` (`agents_use_all_connectors` and per-agent `use_all_connectors`).

---

## 1. Why

Owners connecting large toolkits (especially Composio apps with 30–150+ tools) or multiple MCP servers currently hit three friction points:

1. **Bloated single-column tool lists.** Every tool on `ConnectorDetailPage` renders as a full-width stacked row with an always-visible 280-character description, mixing read and write tools into one long list and offering no way to enable or disable individual tools (or bulk-enable/disable read or write tools).
2. **No per-tool enable/disable.** Today an owner can toggle a whole connector (`enabled`) or change per-tool **Needs my approval**, or create a per-agent `Tools(...)` grant—but cannot simply switch off dangerous or noisy tools on a connector (for all agents) without maintaining explicit per-agent allowlists.
3. **Granular access controls are front-and-center by default.** The owner wants tools on enabled connectors available to all agents by default, with a **separate toggle in Settings** to opt into granular per-agent / per-tool control. When that toggle is off, **Who may use it** should stay out of the way as a single clean line.

Owner requirements verbatim:
- *"The tools list in the connectors is unnecessarily big, make the description toggled, and maybe have multiple tools appear in the same row... Plus have a button at the top to enable/disable all tools, create separate sections for read/write tools."*
- *"Tools should be available as a default to all, with a separate toggle in settings to enable granular control."*

---

## 2. Data Model, Migration, and Protocol (`API_LEVEL = 41`)

### 2.1 Database (`crates/store/migrations/company/0030_connector_tool_controls.sql`)

Register `0030_connector_tool_controls.sql` in `MIGRATIONS` inside `crates/store/src/company/mod.rs`:

```sql
-- Per-tool disable list on each connector (empty = all tools enabled by default).
ALTER TABLE connectors
    ADD COLUMN disabled_tools_json TEXT NOT NULL DEFAULT '[]';

-- Company-wide switch for granular per-agent / per-tool connector access (off by default).
ALTER TABLE company_settings
    ADD COLUMN granular_connector_access INTEGER NOT NULL DEFAULT 0
    CHECK (granular_connector_access IN (0, 1));

-- Preserve existing granular restrictions for companies that already customized access
-- prior to API level 41 so upgrading never silently widens access.
UPDATE company_settings
SET granular_connector_access = 1
WHERE agents_use_all_connectors = 0
   OR EXISTS (SELECT 1 FROM connector_grants)
   OR EXISTS (SELECT 1 FROM agents WHERE use_all_connectors IS NOT NULL);
```

Design notes:
- New companies start with `disabled_tools_json = '[]'` on every connector and `granular_connector_access = 0` (`false`).
- Pre-existing companies that never customized `agents_use_all_connectors`, `connector_grants`, or `agents.use_all_connectors` remain `granular_connector_access = 0`. Pre-existing companies that *did* restrict access upgrade seamlessly to `granular_connector_access = 1`.

### 2.2 Core Types (`crates/core/`)

1. **`crates/core/src/connect.rs`:**
   - Bump `API_LEVEL` from `40` to `41` and document level `41` (`Connector.disabled_tools`, `ConnectorsUpdateParams.disabled_tools`, `CompanySettings.granular_connector_access`, `CompanySettingsUpdateParams.granular_connector_access`).

2. **`crates/core/src/connectors.rs`:**
   - On `Connector`:
     ```rust
     /// Outside tool names disabled by the owner. Empty by default (every tool enabled).
     #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
     #[ts(optional = nullable)]
     pub disabled_tools: BTreeSet<String>,
     ```
     Using `#[serde(default, skip_serializing_if = "BTreeSet::is_empty")]` with `#[ts(optional = nullable)]` keeps `disabled_tools?: Array<string>` optional in generated TypeScript so older servers (`< 41`) and existing mock `Connector` literals in frontend tests remain valid without boilerplate.
   - On `ConnectorsUpdateParams`:
     ```rust
     /// Replaces the connector's disabled tool names (`disabled_tools_json`).
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub disabled_tools: Option<Vec<String>>,
     ```
     Accepting the full replacement list on `connectors.update` allows **single-tool toggles AND bulk actions** (**Enable all**, **Disable all**, **Enable all read**, **Disable all read**, **Enable all write**, **Disable all write**) to execute in **one atomic `connectors.update` RPC call** and emit a single `Event::ConnectorUpdated`.
   - `ConnectorToolInfo` remains unchanged (`name`, `exposed_name`, `description`, `needs_approval`, `read_only`) so `ConnectorTestResult` and `ComposioToolkitToolsResult` fixtures stay untouched; UI components derive live enabled state from `connector.disabled_tools` (mirroring how `ConnectorDetailPage` already reads live approval state from `connector.approval` rather than the cached test snapshot).

3. **`crates/core/src/model.rs` & `crates/core/src/rpc.rs`:**
   - On `CompanySettings` (`crates/core/src/model.rs`):
     ```rust
     /// When on, per-agent connector overrides (`agents_use_all_connectors`,
     /// `Agent.use_all_connectors`) and explicit `connector_grants` govern access.
     /// When off (default), every live agent can use every enabled connector and all its
     /// enabled tools (`plan/41`, API level 41).
     #[serde(default)]
     pub granular_connector_access: bool,
     ```
     (`CompanySettings::default()` initializes `granular_connector_access: false`.)
   - On `CompanySettingsUpdateParams` (`crates/core/src/rpc.rs`):
     ```rust
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub granular_connector_access: Option<bool>,
     ```
   - Keep `agents_use_all_connectors` on both `CompanySettings` and `CompanySettingsUpdateParams` (and `Agent.use_all_connectors`) intact for backwards compatibility and for when `granular_connector_access` is turned ON.

4. **Company Templates (`crates/engine/src/templates.rs`):**
   - Add `#[serde(default)] granular_connector_access: bool` to `ManifestSettings`, populate it in `export_bundle`, and pass it in `apply_import_in_staging`. Embedded templates in `templates/` already set `agents_use_all_connectors = true` and omit `granular_connector_access` (defaulting cleanly to `false`).

---

## 3. Store, Gateway, and Server Enforcement

### 3.1 `crates/store/src/company/connectors.rs` & `mod.rs`

1. **`ConnectorPatch` & `stored_from_row`:**
   - Add `pub disabled_tools: Option<BTreeSet<String>>` to `ConnectorPatch`.
   - `stored_from_row` reads `disabled_tools_json` via `json_column(row, "disabled_tools_json")?`.
   - `update_connector` applies `patch.disabled_tools` into `connector.disabled_tools` and persists `serde_json::to_string(&connector.disabled_tools)` in the `UPDATE connectors` statement.
   - `create_connector` and `create_composio_connector` inherit the `DEFAULT '[]'` column (`BTreeSet::new()`).

2. **`CompanyDb::company_settings` & `update_company_settings_ext` (`crates/store/src/company/mod.rs`):**
   - Read and update `granular_connector_access` (keep `update_company_settings` delegating with `None` for backwards compatibility with callers that don't set it, or add `granular_connector_access: Option<bool>` to `update_company_settings_ext`).
   - Include `"granular_connector_access": settings.granular_connector_access` in the `company.settings_updated` activity details JSON.

3. **Exact Precedence in `CompanyDb::effective_connector_grants` (`crates/store/src/company/connectors.rs`):**
   - **Rule when `granular_connector_access == false` (the default):**
     - Every **live** agent (`archived_at IS NULL AND deleted_at IS NULL`) receives `ConnectorGrantScope::Connector` for every **enabled** connector (`enabled = 1`).
     - Archived and deleted agents still receive **nothing**.
     - Stored `connector_grants` rows, `agents_use_all_connectors`, and `agents.use_all_connectors` are **preserved untouched in SQLite** (not deleted!) so toggling granular control OFF and back ON is completely non-destructive, and turning granular control OFF never leaves behind invisible grants or opt-outs blocking an agent.
   - **Rule when `granular_connector_access == true`:**
     - Preserves the exact `plan/25` precedence:
       1. Live agent (`archived_at IS NULL AND deleted_at IS NULL`) only.
       2. Explicit grants in `connector_grants` for enabled connectors apply (and an explicit `Tools(...)` grant narrows scope even when `use_all_connectors` is effectively `true`).
       3. If `agent.use_all_connectors.unwrap_or(settings.agents_use_all_connectors)` is `true`, every enabled connector with no explicit grant gets a synthetic `ConnectorGrantScope::Connector`.
       4. Otherwise, only explicit grants apply.
   - `connectors.grants` RPC continues returning raw explicit `connector_grants` rows.
   - **Backwards compatibility with older clients (`< API_LEVEL 41`):**
     - When `companies.update_settings` receives `agents_use_all_connectors: Some(false)` with `granular_connector_access: None` while `settings.granular_connector_access == false` (which only an older client `< 41` or legacy script would send, since the level-41 UI hides `agents_use_all_connectors` while granular control is off), optionally treat `agents_use_all_connectors: Some(false)` as also enabling `granular_connector_access = true`—OR keep `granular_connector_access` strictly explicit and update the legacy `agents_use_all_connectors: false` / `use_all_connectors: false` tests in `crates/server/tests/connectors.rs` and `crates/server/tests/composio.rs` to enable `granular_connector_access: true`.
     - **Recommended:** Keep `granular_connector_access` strictly explicit in `companies.update_settings` (no hidden side-effects between settings fields) and update the existing granular-restriction test cases in `crates/server/tests/connectors.rs` and `crates/server/tests/composio.rs` to opt into `granular_connector_access: true`, plus add dedicated tests for `granular_connector_access = false` (default) vs `true`! (Document this choice clearly in §8.)

### 3.2 Fail-Closed Enforcement (`crates/connectors/` & `crates/server/src/connectors.rs`)

1. **`crates/connectors/src/config.rs`:**
   - Add `#[serde(default)] pub disabled_tools: BTreeSet<String>` to `zc::ConnectorConfig`.
   - Add `pub fn is_tool_enabled(&self, tool: &str) -> bool { !self.disabled_tools.contains(tool) }`.
   - Update `Access::allows(&self, agent_id: &str, connector_id: &str, tool: &str) -> bool` (or check alongside `config.enabled` in `Gateway::tools_for` and `Gateway::check`):
     - Verify the connector exists, `config.enabled` is `true`, `config.is_tool_enabled(tool)` is `true`, AND a grant covers `tool`.
   - In `Access::reaches`: if an agent's only grant on a connector is `GrantScope::Tools(tools)` where every tool in `tools` is disabled (`tools.iter().all(|t| !config.is_tool_enabled(t))`), `reaches` returns `false` so zerohead does not even contact that upstream server during `tools/list`.
   - In `Access::granted_tool_names`: filter out `config.disabled_tools` when building the `tool_slugs` filter for Composio.

2. **`crates/connectors/src/gateway.rs`:**
   - In `Gateway::tools_for`: skip any `CatalogTool` where `!config.is_tool_enabled(&tool.name)` (omitted from agent MCP `tools/list` and `zerohead agent` tool listings).
   - Add `Denial::ToolDisabled` (mapping in `CallOutcome::for_agent()` to `"That is not a tool you can use."` so agents never learn whether a disabled tool exists, while `connector_calls.detail` logs `"this tool is disabled on the connector"` for owner visibility).
   - In `Gateway::check` (shared by BOTH `Gateway::call` and `Gateway::call_approved`): immediately after `if !config.enabled`, reject if `!config.is_tool_enabled(call.tool)` with `Denial::ToolDisabled`.

3. **`crates/server/src/connectors.rs`:**
   - **`crate_config(connector: &Connector) -> zc::ConnectorConfig`:** pass `disabled_tools: connector.disabled_tools.clone()`.
   - **`update()`:**
     - Validate every name in `p.disabled_tools` using `check_tool_name(tool)?` and normalize into a `BTreeSet<String>`.
     - Wire `disabled_tools` into **both** the `ConnectorKind::Composio` early-return branch (`ConnectorPatch`) AND the MCP branch (`ConnectorPatch`).
     - Log `"disabled_tools_count"` in `connector.updated` activity details when `p.disabled_tools.is_some()`.
     - Publish `Event::ConnectorUpdated { connector }`.
   - **Approvals and `approval_run` (`check_approval`):**
     - Add `const TOOL_DISABLED: &str = "That tool is disabled on its connector. Nothing was called.";`
     - In `check_approval`, right after `if !connector.config().enabled`, check `if !connector.config().is_tool_enabled(&request.tool) { return Ok(Err(TOOL_DISABLED)); }`.
     - Just like switching `connector.enabled = false`, disabling a tool does **not** permanently burn (`retire_approvals`) an approval in case the owner temporarily disables and re-enables the tool within 24h; instead, `check_approval` + `Gateway::check` fail closed before `claim_external_approval` if the tool is disabled when `approval_run` or a direct call runs. (If desired, `Approvals` UI can additionally note when a pending external approval's tool is currently disabled.)

---

## 4. Web UI Design (`web/`)

### 4.1 API Level Gating (`web/src/api/serverInfo.ts`)

```ts
export const CONNECTOR_TOOL_CONTROLS_API_LEVEL = 41;

export function hasConnectorToolControls(server: ServerInfo | null): boolean {
  return (server?.apiLevel ?? 0) >= CONNECTOR_TOOL_CONTROLS_API_LEVEL;
}
```

### 4.2 Settings (`web/src/components/ConnectorsForAgentsCard.tsx`)

- **Below `API_LEVEL 41` (`!hasConnectorToolControls(connection.server)`):**
  - Keep existing `Every agent can use every connector` switch intact at levels `26..40` so `AllConnectors.test.tsx` (`LEVEL = 26`) continues passing without modification.
- **At `API_LEVEL >= 41` (`hasConnectorToolControls(connection.server)`):**
  - Primary switch: **Granular connector control** (`id="granular-connector-access-switch"`, `aria-label="Granular connector control"`), bound to `settings.data?.granular_connector_access ?? false`.
    - Sends `{ company_id: activeCompanyId, granular_connector_access: next }` via `companies.update_settings`.
    - Hint text:
      - When OFF: `"Off (default): all agents can use every enabled connector and all its enabled tools (per-call approvals still ask)."`
      - When ON: `"On: choose per-connector or per-agent access below and on each connector's page."`
  - **Revealed only when `granular_connector_access === true`:**
    - Render the **Every agent can use every connector** (`agents_use_all_connectors`) switch nested beneath a subtle top border inside the same card!
    - When `granular_connector_access === false`, `Every agent can use every connector` is hidden so Settings stays uncluttered.

### 4.3 Compact Multi-Column Tools UI (`web/src/pages/ConnectorDetailPage.tsx`)

Extract a shared presentational/interactive component (e.g. `ConnectorToolsList` in `web/src/components/connectors/ConnectorToolsList.tsx` or inside `ConnectorDetailPage.tsx`) used by **both** `ComposioToolsCard` and `ToolsCard` so MCP and Composio connectors get the exact same compact layout and controls.

1. **Multi-column grid & responsive breakpoints:**
   - **Tools grid:** `grid grid-cols-1 gap-2 sm:grid-cols-2 xl:grid-cols-3`
   - **Breakpoint justification (from `360px` mobile to `1280px` desktop, matching `.page-wrap` `max-w-[64rem]` & `web/e2e/helpers.ts::assertScreenLayout`):**
     - `360px` phone (`grid-cols-1`): inside `.page-wrap` (`px-4` / `p-4`) + `<Card className="p-4">`, inner width is `~296px`. One column prevents long monospace tool names (e.g. `GMAIL_FETCH_EMAILS_BY_THREAD_ID`) from colliding with the enable switch, approval toggle, and info button, and guarantees every interactive control satisfies `assertScreenLayout`'s `min-h-11` (44 px) tap-target check with zero horizontal scroll.
     - `640px–1279px` (`sm:grid-cols-2`): `~270–350px` per tile fits two compact tiles per row cleanly.
     - `>= 1280px` (`xl:grid-cols-3`): with the `232px` desktop sidebar and `1024px` `.page-wrap`, inner card width is `~968px` (`~314px` per tile), comfortably fitting 3 tiles per row without wrapping controls awkwardly (whereas `lg:` at `1024px` would leave only `~229px` per tile).
   - **Grant picker checkbox grid (`AccessCard`):** `grid grid-cols-1 gap-1.5 sm:grid-cols-2 lg:grid-cols-3` (since each picker tile only holds `[checkbox] [tool name]`, 3 columns fit comfortably from `1024px` up).

2. **Top Bulk Bar (above the Read/Write sections):**
   - Header row:
     - `Tools` heading + summary count: e.g. `{enabledCount} of {total} enabled` (at level `>= 41`) + `{readCount} read · {writeCount} write` (when `readCount > 0`).
     - Refresh / Test button (`Refresh tools` on Composio, `Test connection` on MCP).
   - Toolbar row (`flex flex-wrap items-center gap-2`):
     - Filter `Input` (`min-h-11`, `text-base` to satisfy iOS 16px zoom check on phone!): `Filter tools by name or description`.
     - **Show descriptions / Hide descriptions** button (`aria-pressed={showAllDescriptions}`, `size="sm"`, `variant="secondary"`).
     - At `API_LEVEL >= 41`:
       - **Enable all tools** button (sends `connectors.update` with `disabled_tools: []`; disabled when `disabledToolsInCatalog.length === 0` or `update.isPending`).
       - **Disable all tools** button (sends `connectors.update` with `disabled_tools: allToolNames`; disabled when all tools are already disabled or `update.isPending`).
     - Existing **Require approval for every tool** button (shown when `connector.approval.type !== "always"`, sends `approval: { type: "always" }`).

3. **Separate Read & Write Sections:**
   - Partition `filtered` tools into:
     - **Read tools**: `filtered.filter((t) => t.read_only === true)`
     - **Write tools**: `filtered.filter((t) => t.read_only !== true)`
   - Each non-empty section renders a header bar:
     - Section title (**Read tools** or **Write tools**) + count badge (e.g. `12`, or `10 / 12 enabled` at level `>= 41`).
     - At `API_LEVEL >= 41`: section-level **Enable all** (`Enable all read` / `Enable all write` accessible label or `within(section)` button `"Enable all"`) and **Disable all** (`Disable all read` / `Disable all write` accessible label or `"Disable all"`) buttons!
       - Clicking a section's **Enable all** removes only that section's tool names (across the full unfiltered section list, not just the preview slice) from `connector.disabled_tools`, preserving the other section's disabled tools, in **one** `connectors.update` call.
       - Clicking a section's **Disable all** unions all tool names of that section into `connector.disabled_tools` in **one** `connectors.update` call.
   - Note on MCP connectors: `crates/connectors/src/catalog.rs` currently sets `read_only: false` for all MCP tools (untrusted MCP `annotations.readOnlyHint` are stripped). When `allTools` has 0 read-only tools, omit the empty **Read tools** section so the UI doesn't render an empty `Read tools (0)` header, and render **Write tools** (or **Tools** when no read-only metadata is present—Wait: keeping the section heading **Write tools** when `readTools.length > 0` and **Tools** or **Write tools** when `readTools.length === 0`? Using **Read tools** / **Write tools** whenever `readTools.length > 0`, and **Write tools** whenever `writeTools.length > 0` keeps labels completely consistent across MCP and Composio!).
   - **Per-section preview collapse (`TOOLS_PREVIEW_LIMIT = 12` per section):**
     - Raise `TOOLS_PREVIEW_LIMIT` from `6` to `12` per section (4 rows on `xl:grid-cols-3`, 6 rows on `sm:grid-cols-2`).
     - Each section tracks its own `showAllRead` / `showAllWrite` toggle (`"Show all N read tools"` / `"Show fewer"` and `"Show all N write tools"` / `"Show fewer"`). Filtering via the search box expands matches immediately across both sections.

4. **Per-Tool Compact Tile (`data-testid="connector-tool"`):**
   - Each tile in `<ul aria-label="Tools of this connector">` (or per-section `<ul aria-label="Read tools">` / `<ul aria-label="Write tools">` inside the tools region):
     - **Row 1:**
       - Tool name (`font-mono text-xs font-medium break-all`) + subtle `Disabled` pill when disabled (tile container gets `opacity-70 bg-[var(--surface-subtle)]` when disabled).
       - Info toggle button (`Info` Lucide icon, `aria-expanded={showAllDescriptions || expandedTools.has(tool.name)}`, `aria-label={`Description for ${tool.name}`}`, `min-h-11 min-w-11 sm:min-h-8 sm:min-w-8` for phone tap-target compliance).
       - At `API_LEVEL >= 41`: **Enable** switch (`role="switch"`, `aria-label={`Enable ${tool.name}`}`, `checked={isEnabled}`, label `min-h-11 sm:min-h-8`) calling `connectors.update` with updated `disabled_tools`.
     - **Row 2:**
       - **Needs my approval** switch (`role="switch"`, `aria-label={`Needs my approval: ${tool.name}`}`, `checked={outsideCallsOff ? false : needs}`, disabled when `outsideCallsOff` or `setApproval.isPending`).
       - Distinct visible copy (`"Needs approval"` vs `"Enable"` above) so enabling a tool vs requiring owner approval can never be confused! When `outsideCallsOff` is true, preserve the `"Off for every tool while Ask me before outside tool calls is off"` note (matching `ComposioDirect.test.tsx`).
     - **Row 3 (collapsed by default):**
       - Rendered ONLY when `showAllDescriptions` is true OR `expandedTools.has(tool.name)` is true:
         `<p className="text-xs break-words text-[var(--text-muted)]">{capOutsideText(tool.description) || "No description."}</p>` (plain text only, never HTML/links).

### 4.4 Granular Access Card (`AccessCard` on `ConnectorDetailPage.tsx`) & Related Screens

1. **`ConnectorDetailPage.tsx` (`AccessCard`):**
   - **Below `API_LEVEL 41`:** Preserve existing level `1..40` behavior (shows **Who may use it**, or collapses behind **Customize per agent** when `agents_use_all_connectors` is on at levels `26..40`).
   - **At `API_LEVEL >= 41` (`hasConnectorToolControls(connection.server)`):**
     - **When `granular_connector_access` is OFF (`!settingsQuery.data?.granular_connector_access`):**
       - Hide the entire **Who may use it** grants list, **Customize per agent** button, and grant form/checkbox matrix.
       - Render a single clean 1-line note inside `<Card className="p-4">` (`data-testid="connector-access-default-note"`):
         ```tsx
         <p className="text-xs text-[var(--text-secondary)]">
           All agents can use enabled tools ·{" "}
           <Link
             to="/settings"
             className="font-medium text-[var(--accent-text)] underline underline-offset-2"
           >
             Enable granular control in Settings
           </Link>
         </p>
         ```
     - **When `granular_connector_access` is ON:**
       - Render the full **Who may use it** card:
         - Summary line (respecting `agents_use_all_connectors` + `use_all_connectors` exceptions, same as level 26+).
         - Existing explicit grants list + **Revoke** buttons.
         - **Give an agent access** form using the **same compact Read/Write multi-column tool picker** (`grid-cols-1 sm:grid-cols-2 lg:grid-cols-3`, Read tools and Write tools sections when `read_only` tools exist, **Select read-only**, **Select all**, **Clear**, search filter, and marking tools in `connector.disabled_tools` as `(disabled)`).

2. **`ConnectorsPage.tsx`:**
   - At `API_LEVEL >= 41` when `granular_connector_access === false`: show `"all agents"` (when `connector.enabled`) or `"switched off"` (when `!connector.enabled`) instead of counting inactive explicit grants/opt-ins. Also show `"N tools disabled"` badge/note if `(connector.disabled_tools?.length ?? 0) > 0`.

3. **`AgentDetailPage.tsx` & `AgentLines.tsx`:**
   - At `API_LEVEL >= 41`: only pass `useAllConnectors` (which draws the **Uses every connector** line) when `companySettings.data?.granular_connector_access === true`! When `granular_connector_access` is OFF, hide that line because per-agent connector overrides are inactive.

4. **`AgentConnectorsCard.tsx`:**
   - At `API_LEVEL >= 41` when `granular_connector_access === false`:
     - If archived (`agent === undefined`), keep `"This agent may use no connector."`
     - Otherwise show `"All enabled connectors and enabled tools are available to this agent. Enable granular control in Settings to restrict access."` (keeping `"Its calls"` below).

---

## 5. Compatibility Analysis with Existing Tests

| Test file | Server API level in test | Impact & plan |
|---|---|---|
| `web/src/pages/AllConnectors.test.tsx` | `LEVEL = 26` | **Unchanged & passes.** Gated behind `hasConnectorToolControls` (`>= 41`). Add new `LEVEL = 41` tests (in `AllConnectors.test.tsx` or `ConnectorToolControls.test.tsx`) for `Granular connector control`, revealing `Every agent can use every connector`, hiding `Who may use it` when off, and hiding `Uses every connector` on `AgentDetailPage` when off. |
| `web/src/pages/AgentArchive.test.tsx` | `ARCHIVE_API_LEVEL = 9` | **Unchanged & passes.** Below 41, `AccessCard` still shows Cy's archived grant. Also add a level 41 test confirming archived grants appear when `granular_connector_access: true` and archived agents still get nothing on `AgentConnectorsCard` when `false`. |
| `web/src/pages/ComposioDirect.test.tsx` | `LEVEL = 27` | **Unchanged & passes.** `OutsideToolsCard` is unaffected; the `Off for every tool while Ask me before outside tool calls is off` text on `Needs my approval` switches is preserved in the compact tile. |
| `web/src/pages/Connectors.test.tsx` | Default (`7`) | **Small test update for compact UI.** In `"tests the connection and lists the tools as plain text, with a switch for approval"`, descriptions are now hidden by default: click `Show descriptions` (or per-tool info button) before asserting XSS-escaped description text and truncation (`…`). Grant tests at level `7` still see `Who may use it`. |
| `web/src/pages/ComposioConnectors.test.tsx` | `COMPOSIO_API_LEVEL` (`11`) | **Small test update for compact UI & preview limit.** `GMAIL_FETCH_EMAILS` (Read tools) still renders before `GMAIL_SEND_EMAIL` (Write tools). Update the `"collapses large Composio tool lists behind Show all"` test to test > 12 tools in a section (e.g. 15 tools -> shows 12 + `"Show all 15 write tools"`). Grant picker test at level `11` still works. |
| `web/e2e/connectors.spec.ts` | Live server (`41`) | **Update for level 41 flow.** After testing connection, assert descriptions are hidden until toggled (`Show descriptions` / per-tool info button) and test enabling/disabling a tool; then turn on **Granular connector control** in Settings (or via `rpc`) before clicking into **Who may use it** to grant Ada `echo`. Also verify 360 px mobile layout (`assertScreenLayout`) passes with the new grid and buttons. |
| `web/e2e/composio.spec.ts` | Live server (`41`) | **Update for level 41 flow.** Assert **Read tools** and **Write tools** sections on Gmail, test bulk/single tool enable/disable, and enable **Granular connector control** in Settings before opening **Who may use it** to pick `GMAIL_SEND_EMAIL`. |
| `crates/server/tests/connectors.rs` & `composio.rs` | Live server (`41`) | **Update existing granular-access tests + add level-41 tests.** Tests that rely on `agents_use_all_connectors: false`, `use_all_connectors: false`, or narrowing via `connectors.grant` set `granular_connector_access: true` first. Add new tests for `disabled_tools` (`tools/list`, direct `call`, `approval_run` rejection, Composio + MCP) and `granular_connector_access = false` default access + non-destructive toggle OFF -> ON. |

---

## 6. Terminal UI (`crates/tui`) & Documentation

### 6.1 Terminal UI (`crates/tui`)

- **`crates/tui/src/state.rs` & `client.rs`:**
  - Add `pub granular_connector_access_company: Option<bool>` to `CompanyData`, loaded from `companies.settings` and updated on `Event::CompanySettingsUpdated`.
- **`crates/tui/src/connectors.rs`, `connectors_ui.rs`, `composio_app.rs`, `composio_ui.rs`:**
  - Define `pub const CONNECTOR_TOOL_CONTROLS_API_LEVEL: u32 = 41;`.
  - Group tools in detail view under **Read tools** (`read_only`) and **Write tools** (`!read_only`), keeping `detail_rows()` order aligned with rendered rows so `j`/`k` cursor navigation never drifts.
  - Hide tool descriptions by default in both `connectors_ui.rs` and `composio_ui.rs`; add `v` to toggle showing descriptions inline.
  - At `api_level >= 41`:
    - Show each tool's enabled/disabled state (`disabled` tag when in `connector.disabled_tools`).
    - Bind `e` on a selected `DetailRow::Tool` (when not on a trigger) to toggle that tool's presence in `disabled_tools` via `connectors.update`.
    - Bind `E` to enable all tools (`disabled_tools: []`) and `X` to disable all tools via `connectors.update` (with confirmation on `X` so a slip cannot disable every tool silently).
    - On the Connectors list screen, display `Granular control: off (all agents)` / `on` and bind `G` to toggle `granular_connector_access` via `companies.update_settings` (with `U` to toggle `agents_use_all_connectors` when granular control is on).
    - In `grant_lines`, when `api_level >= 41` and `granular_connector_access_company != Some(true)`, show `"All agents can use enabled tools · Press G on Connectors to enable granular control"` and guard `g`/`x` with that notice.
- **`crates/tui/src/team.rs` & `team_ui.rs`:**
  - At `api_level >= 41`, hide the `Uses every connector` agent detail line unless `granular_connector_access_company == Some(true)`.

### 6.2 Documentation (`site/` & `AGENTS.md`)

- Update `site/content/docs/2.using-zerohead/5.connectors.md`:
  - Document Read/Write tool sections, description toggle, per-tool and bulk enable/disable, and the **Settings → Connectors for agents → Granular connector control** switch (off by default: all agents can use enabled tools; when on, reveals **Every agent can use every connector** and **Who may use it** per-agent/per-tool grants).
- Update `site/content/docs/2.using-zerohead/9.composio.md`:
  - Update **Grant tools and approve calls** to match the compact Read/Write multi-column Tools grid (12 per section preview, descriptions toggled, Enable/Disable switches and bulk buttons) and the **Granular connector control** default.
- Update `AGENTS.md`:
  - Add a status line for `plan/41` (`API_LEVEL = 41`, company migration `0030_connector_tool_controls.sql`).

---

## 7. Milestones

| | What | Checked by |
|---|---|---|
| M1 | **Core, migration & store (`API_LEVEL = 41`):** `0030_connector_tool_controls.sql`, `Connector.disabled_tools`, `ConnectorsUpdateParams.disabled_tools`, `CompanySettings.granular_connector_access`, `CompanySettingsUpdateParams.granular_connector_access`, `effective_connector_grants` precedence, `templates.rs` manifest support. | `cargo test -p zerohead-core` (regenerating `web/src/api/generated/`), `cargo test -p zerohead-store`, `cargo test -p zerohead-engine`. |
| M2 | **Gateway & server enforcement:** `ConnectorConfig.disabled_tools`, `Access::allows` / `reaches` / `granted_tool_names`, `Denial::ToolDisabled`, `Gateway::tools_for` & `Gateway::check`, `crates/server/src/connectors.rs` (`update` for both MCP & Composio, `check_approval` `TOOL_DISABLED`), updated + new tests in `crates/server/tests/connectors.rs` & `composio.rs`. | `cargo test -p zerohead-connectors`, `cargo test -p zerohead-server --test connectors --test composio`. |
| M3 | **Web UI:** `CONNECTOR_TOOL_CONTROLS_API_LEVEL = 41` in `serverInfo.ts`, `ConnectorsForAgentsCard.tsx`, shared compact Read/Write multi-column `ConnectorToolsList` + `AccessCard` in `ConnectorDetailPage.tsx`, `ConnectorsPage.tsx`, `AgentDetailPage.tsx`, `AgentConnectorsCard.tsx`, Vitest unit/component tests + Playwright E2E (`connectors.spec.ts`, `composio.spec.ts`) at 360 px and 1280 px in both themes. | `pnpm --dir web typecheck`, `pnpm --dir web test`, `pnpm --dir web build`, `pnpm --dir web build:hosted`, `pnpm --dir web e2e`. |
| M4 | **TUI & Docs:** `crates/tui` state/connectors/composio/team updates + TUI unit/snapshot tests; `site/content/docs/2.using-zerohead/{5.connectors,9.composio}.md` & `AGENTS.md`. | `cargo test -p zerohead-tui`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`, `pnpm --dir site typecheck && pnpm --dir site generate && pnpm --dir site links`. |

---

## 8. Decisions Recorded

1. **`granular_connector_access` defaults to `false` and supersedes `agents_use_all_connectors` / `connector_grants` while `false` (without deleting them).**
   - *Why:* Toggling granular control OFF must immediately make all enabled connectors/tools available to all live agents—otherwise hidden prior grants or agent opt-outs would silently block agents with no UI visible to fix them. Preserving the underlying rows/flags in SQLite makes toggling OFF → ON non-destructive, and migration `0030` sets `granular_connector_access = 1` automatically for any existing company that already customized access.
2. **Disabling a tool does NOT permanently retire (`retire_approvals`) existing approvals.**
   - *Why:* Mirrors `connector.enabled = false`. `check_approval` and `Gateway::check` both fail closed (`TOOL_DISABLED` / `Denial::ToolDisabled`) before `claim_external_approval` if the tool is disabled at call time, while allowing an accidental disable → re-enable toggle to remain reversible within the 24-hour approval TTL.
3. **Keep `disabled_tools` as a full replacement `Option<Vec<String>>` on `connectors.update` rather than adding a separate `connectors.set_tool_enabled` RPC.**
   - *Why:* One RPC handles single-tool toggles AND all bulk actions (Enable/Disable all, Enable/Disable all read, Enable/Disable all write) atomically with one `Event::ConnectorUpdated`, zero partial states, and one activity row.
4. **Compact Read/Write multi-column UI applies cleanly to both MCP (`ToolsCard`) and Composio (`ComposioToolsCard`) via a shared component, with empty Read/Write sections omitted.**
   - *Why:* Eliminates duplicated tool-list markup in `ConnectorDetailPage.tsx` and handles MCP servers (where `catalog()` strips untrusted `readOnlyHint`, leaving `read_only = false`) without showing an empty `Read tools (0)` header.

---

## 9. Verification Checklist

Before opening the implementation PR:
- [ ] `cargo test -p zerohead-core` (and confirm `git status` shows updated `web/src/api/generated/` committed cleanly)
- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `ZEROHEAD_EMBED_WEB_DIR=crates/server/tests/web-fixture cargo clippy -p zerohead --features embedded-web --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] `pnpm --dir web typecheck && pnpm --dir web test && pnpm --dir web build && pnpm --dir web build:hosted`
- [ ] `pnpm --dir web e2e` (`connectors.spec.ts` and `composio.spec.ts` on both `360x740` phone and `1280x800` desktop, light and dark themes)
- [ ] `pnpm --dir site typecheck && pnpm --dir site generate && pnpm --dir site links`
