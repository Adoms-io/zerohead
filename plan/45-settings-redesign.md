# 45. Settings Redesign — Distinct URL-Addressable Sections

> **Status:** Approved & implementing (web + TUI overview parity, zero backend/protocol changes, `API_LEVEL` unchanged).

---

## 1. Why

`web/src/pages/SettingsPage.tsx` accumulated **22 distinct cards** stacked in a single vertical column, interleaving four different scopes:

- Browser & app preferences (`Appearance`, `Updates`, hosted `News by email`)
- Active-company policies & defaults (8 cards)
- Install-wide harnesses & external integrations (`Agent tools`, `OpenRouter`, `Composio`)
- Outbound notifications & chat bridge (`Notifications on this device`, `Chat bridge`)
- Session, pairing, Connect relay & other computers (`Connection`, `This device`, `Pair a device`, `Remote access`, `Other computers`, `Paired devices`)

As a result:
1. Finding a single setting requires scrolling past unrelated scopes (and switching companies silently changes the middle 8 cards with no scope boundary).
2. Deep links across the app (`AddConnectorForm`, `AgentConnectorsCard`, `TriggersCard`, `ConnectorDetailPage`, `ApprovalsPage`, `agentsState`) mostly land at the top of `/settings` instead of the card the user asked for.
3. Zero-company mode (`plan/42`) exposes Settings in `MoreMenu`, yet `App.tsx`'s `zeroCompanyShellRoute` only allows `/settings/agent-tools`, bouncing `/settings` back to `FirstCompanyPage`.
4. `SettingsPage` was never migrated into `AppShell`'s `drawn` screen set (`plan/07`), locking it inside the single `760px` `.page-wrap` column.

---

## 2. Information Architecture (5 Sections, All 22 Cards Mapped)

| Section ID | Route | Nav Label | Scope | Cards & Anchors |
|---|---|---|---|---|
| `general` | `/settings` *(default)* & `/settings/general` | **General** | App & install | `ThemeCard` (`#appearance`), `UpdatesCard` (`#updates`), `NewsByEmailCard` *(hosted account only, `#news-by-email`)* |
| `company` | `/settings/company` | **Company** | Active company | **Autonomy and approvals:** `OwnInstructionsCard` (`#instructions`), `HiringCard` (`#hiring`), `CompanySkillsApprovalCard` (`#company-skills`), `OutsideToolsCard` (`#outside-tools`), `ConnectorsForAgentsCard` (`#connectors`)<br>**Workspaces, models and export:** `WorkspaceSettingsCard` (`#worktrees`), `DefaultFallbackCard` (`#fallback-models`), `ExportCompanyCard` (`#company-bundle`) |
| `tools` | `/settings/tools` *(sub-route `/settings/agent-tools` preserved)* | **Tools & integrations** | Install + company sync | `AgentToolsSummaryCard` (`#agent-tools` → `/settings/agent-tools`), `OpenRouterCard` (`#openrouter`), `ComposioCard` (`#composio`) |
| `notifications` | `/settings/notifications` | **Notifications & bridge** | Device + install | `NotificationsCard` (`#notifications`), `ChatBridgeCard` (`#chat-bridge`) |
| `devices` | `/settings/devices` | **Devices & remote** | Session & hosts | `ConnectionCard` (`#connection`), `ThisDeviceCard` (`#this-device`), `PairDeviceCard` *(local only, `#pair-device`)*, `RemoteAccessCard` (`#remote-access`), `OtherComputersCard` (`#other-computers`), `PairedDevicesCard` (`#paired-devices`) |

### Structural Choices

- **Why `Connection` & `This device` sit in `Devices & remote`:** All connectivity, session actions (reconnect, sign out, switch computer, forget device), local pairing, Connect relay status, remembered computers, and paired-device revocation live in one cohesive section. `PairedDevicesCard`'s cross-reference (*"Only Allow, in Remote access above, lets it in again"*) remains true and adjacent.
- **Why `/settings/agent-tools` stays its own route:** Deep links, CLI/docs (`Settings → Agent tools`), E2E tests, and Standalone Chat's empty-harness CTA all point directly to `/settings/agent-tools`. Its breadcrumb/back link updates from `/settings` to `/settings/tools`.
- **Zero-company mode:** `zeroCompanyShellRoute` in `web/src/App.tsx` permits `/settings` and `/settings/*`. In zero-company mode, the **Company** section is hidden from the nav rail; direct navigation to `/settings/company` renders a calm plain-English empty notice explaining that company policies apply once a company is created, with a link back to `/settings/general`.
- **Active company visibility:** When an active company exists, the **Company** nav item and section subtitle name the active company so the owner always knows which company's policies are on screen.

---

## 3. URL Routing, Legacy Hash Redirects, and Deep-Link Updates

### Routes (`web/src/App.tsx`)

- `settings` → `<SettingsPage />` (renders `general` when no hash, or redirects legacy `/settings#<hash>` to `/settings/<section>#<hash>` via `replace`)
- `settings/agent-tools` → `<AgentToolsPage />` (explicit static route, matches before `:section`)
- `settings/:section` → `<SettingsPage />` (renders matching section; unknown `:section` redirects to `/settings/general` via `replace`)

### Legacy Hash Compatibility (`web/src/lib/settings.ts`)

Any old link or bookmark to `/settings#<id>` transparently redirects to the card's section while preserving the `#<id>` fragment and scrolling the card into view:

- `#appearance`, `#updates`, `#news-by-email` → `/settings/general#<id>`
- `#instructions`, `#hiring`, `#company-skills`, `#outside-tools`, `#connectors`, `#worktrees`, `#fallback-models`, `#company-bundle` → `/settings/company#<id>`
- `#agent-tools`, `#openrouter`, `#composio` → `/settings/tools#<id>`
- `#notifications`, `#chat-bridge` → `/settings/notifications#<id>`
- `#connection`, `#this-device`, `#pair-device`, `#remote-access`, `#other-computers`, `#paired-devices` → `/settings/devices#<id>`

### Updated App Callers

- `web/src/lib/openrouter.ts`: `OPENROUTER_SETTINGS_PATH = "/settings/tools#openrouter"`
- `web/src/components/ComputerSwitcher.tsx`: `navigate("/settings/devices#other-computers")`
- `web/src/components/connectors/AddConnectorForm.tsx`: `to="/settings/tools#composio"`
- `web/src/components/TriggersCard.tsx`: `to="/settings/tools#composio"` (and link Remote access note to `/settings/devices#remote-access`)
- `web/src/components/connectors/AgentConnectorsCard.tsx`: `to="/settings/company#connectors"`
- `web/src/pages/ConnectorDetailPage.tsx`: `to="/settings/company#connectors"`
- `web/src/pages/ApprovalsPage.tsx`: `to="/settings/notifications"`
- `web/src/lib/agentsState.ts`: notifications setup step `to: "/settings/notifications"`
- `web/src/pages/AgentToolsPage.tsx`: back link `to="/settings/tools"`

---

## 4. Layout & Visual Design (`DESIGN.md` Compliant)

- Add `/settings` and `/settings/*` to `AppShell.tsx`'s `drawn` check so Settings renders its own calm full-area layout (`web/src/styles/settings.css`, imported in `web/src/styles/app.css`).
- **Tokens only:** every color, radius, font, and spacing value uses `@zerohead/design/tokens.css` variables (`--page`, `--raised`, `--hover`, `--current`, `--line`, `--text`, `--text-secondary`, `--text-muted`, `--font-title`, `--rounded-control`, `--column-width`). Zero hardcoded hex colors, zero shadows, zero gradients, zero amber on non-attention UI.
- **Screen header:** single Newsreader serif title `<h1 className="say">Settings</h1>` + one-line section summary `<p className="sub">`.
- **Desktop (`>= 960px`):** centered `.settings-shell` (`max-width: 1020px`, `padding: 26px 44px 48px`) containing a two-column grid:
  - Left column (`208px`, `position: sticky; top: 24px`): vertical `<nav aria-label="Settings sections">` using flat nav rows (`min-height: 36px`, `--rounded-control`, `--hover`, `--current` active state with `aria-current="page"`, 16px Lucide icons with 1.75 stroke).
  - Right column (`minmax(0, var(--column-width))`): stacked section cards (`gap: 18px`), with quiet 13px muted sub-group labels inside **Company** (`Autonomy and approvals`, `Workspaces, models and export`).
- **Tablet & Mobile (`< 960px`):** single-column layout; `.settings-nav` turns into a horizontal scrollable strip divided from the content by a 1px `--line` hairline, with `min-height: 44px` tap targets on `< 600px` (WCAG 2.2 AA).
- **Accessibility:** keyboard-navigable `<NavLink>` elements with visible `:focus-visible` outlines, `aria-current="page"`, proper landmark `<nav aria-label="Settings sections">`, no horizontal overflow on 390px viewports.

---

## 5. Module Decomposition (`web/`)

- `web/src/lib/settings.ts` — section registry, path constants, `parseSettingsSection`, `sectionForSettingsHash`, and `SETTINGS_CARD_ANCHORS`.
- `web/src/pages/settings/ConnectionCards.tsx` — `ConnectionCard`, `ThisDeviceCard`, `PairedDevicesCard` extracted cleanly from `SettingsPage.tsx`.
- `web/src/pages/settings/AgentToolsSummaryCard.tsx` — `AgentToolsSummaryCard` extracted cleanly from `SettingsPage.tsx`.
- `web/src/pages/SettingsPage.tsx` — section shell, navigation rail/strip, legacy hash redirect, hash scroll effect, and section content switcher (also accepts optional `section?: SettingsSection` prop for focused component testing).
- `web/src/styles/settings.css` — dedicated token-only layout CSS.

---

## 6. TUI Parity (`crates/tui`)

`crates/tui/src/settings.rs` already uses a hub-and-spoke Overview screen drilling into 10 sub-screens (`Device`, `Access`, `Pair`, `Computers`, `Tools`, `Updates`, `OpenRouter`, `Composio`, `Export`, `ChatBridge`). To keep the exact same 5-section mental model across Web and TUI:

- Add `SettingsGroup` (`General`, `Company`, `Tools`, `Notifications`, `Devices`) with `Section::group(self)` and `SettingsGroup::title(self)` in `crates/tui/src/settings.rs`.
- Order `overview_rows` cleanly by those 5 groups while keeping every single keyboard shortcut (`u`, `b`, `t`, `e`, `i`, `g`, `d`, `a`, `p`, `o`) and `j`/`k`/`Enter` navigation unchanged.
- Render quiet muted group headers between groups in `crates/tui/src/settings_ui.rs` (`overview`), preserving accurate `selected_line` scroll tracking.

---

## 7. Verification Plan

1. **Design checks:** `pnpm --dir design check`.
2. **Web checks:** `pnpm --dir web typecheck`, `pnpm --dir web test`, `pnpm --dir web build`, `pnpm --dir web build:hosted`.
   - New `web/src/pages/SettingsPage.test.tsx` covering: section navigation across all 5 routes, all 22 cards present in their expected sections, legacy `/settings#<hash>` redirects (`#openrouter`, `#other-computers`, `#chat-bridge`, `#composio`, `#connectors`), unknown section redirect to `/settings/general`, zero-company mode hiding Company nav and showing empty notice on `/settings/company`, and active company name display.
   - Update existing unit tests (`Worktrees`, `Hiring`, `AllConnectors`, `ConnectorToolControls`, `Templates`, `ComposioDirect`, `FallbackModels`, `OpenRouter`, `AgentTools`, `ComputerSwitcher`, `NotificationsCard`, `SettingsPage.hosted`, `NewAgentDialog`, `agentsState`, `openrouter`), Playwright E2E (`remote-access.spec.ts`, `theme.spec.ts`), and Connect interop scripts (`connect/scripts/interop-*.ts`) to navigate to the matching Settings section routes.
3. **TUI checks:** `CARGO_TARGET_DIR=/home/jawad/.cache/zerohead-cargo-target cargo test -p zerohead-tui` + `cargo clippy -p zerohead-tui --all-targets -- -D warnings`.
4. **Independent high-effort review** (`gemini-4-neon` `xhigh`, `isolation: "shared"`), resolve findings, and update `AGENTS.md` / `CHANGELOG.md`.
