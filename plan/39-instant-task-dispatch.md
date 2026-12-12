# 39. Instant task dispatch from the bottom dock

Status: Draft (web-only UX improvement). Zero SQLite migrations, zero `API_LEVEL` bump, and zero backend/protocol changes (`tasks.create` already supports every required field and wakes an active assignee automatically).

---

## 1. Why

Today, all three task-creation docks (`AgentDetailPage.tsx`, `HomePage.tsx`, and `TasksPage.tsx`) render a `.write` input bar with a submit button (`CornerDownLeft`), **but submitting it does not create a task**—it only sets `defaultTitle` and opens the `TaskCreateForm` modal `<Sheet>`.

For the common case ("give Ada a quick task" or "write a quick task for the company"), forcing a two-step modal flow adds needless friction:
- Typing `"Fix the login redirect"` on Ada's page and pressing Enter should dispatch the task to Ada immediately.
- Users who want to fill in a description, project, priority, status, parent task, or blockers still need a single-click way into `TaskCreateForm`, even before typing a title.

---

## 2. Current state in the codebase

| Surface | File & lines | Current submit behavior | Existing tests / docs coupled to old behavior |
|---|---|---|---|
| **Agent detail dock** | `web/src/pages/AgentDetailPage.tsx` (lines 856–883, 925–947) | `onSubmit` calls `setTaskTitle(draft.trim())`, opening `<Sheet title={\`New task for ${agent.name}\`}>` with `defaultAssigneeId={agent.id}`. Hidden when `retired`. | No unit/E2E test asserts the dialog on `AgentDetailPage`. |
| **Home dock** | `web/src/pages/HomePage.tsx` (lines 591–616, 675–699) | `onSubmit` calls `setDialog({ type: "task", title: draft.trim() })`, opening `<Sheet title="New task">` with no `defaultAssigneeId`. | `web/src/pages/HomePage.test.tsx:466–473`, `web/e2e/home.spec.ts:40–49` (`giveTaskFromHome`), `web/e2e/agent-tools.spec.ts:94–99`. |
| **Tasks dock** | `web/src/pages/TasksPage.tsx` (lines 332–383) | `onSubmit` calls `setCreateTitle(draft.trim())`, opening `<Sheet title="New task">` with no `defaultAssigneeId`. | `web/src/pages/TasksPage.test.tsx:369–376`, `web/src/App.reconnect.test.tsx:301–312`, `web/e2e/helpers.ts:411–416` (`openNewTaskForm`, used by `app.spec.ts`, `governance.spec.ts`, `connectors.spec.ts`, `composio.spec.ts`, `agent-settings.spec.ts`), `site/content/docs/1.get-started/3.your-first-task.md`, `site/content/docs/2.using-zerohead/2.tasks-and-runs.md`. |
| **Shared form & styles** | `web/src/components/TaskCreateForm.tsx`, `web/src/styles/shell.css`, `web/src/styles/tasks.css` | `.home-dock > .col > form.write` wraps `<input>` and one `.icon-btn` (`34×34px` desktop, `44×44px` on `@media (max-width: 599.98px)`). `.dock-note` in `tasks.css:499–507` renders helper/error text right above `.write`. | `web/e2e/tasks.spec.ts:506` checks `#tasks-new-task` visibility and `.write` dock positioning. |

Backend readiness (`crates/server/src/rpc.rs:1263–1286`, `web/src/api/generated/TasksCreateParams.ts`):
- `tasks.create` takes `{ company_id, title, description?, status?, kind?, priority?, project_id?, assignee_agent_id?, assignee_team_id?, parent_task_id?, blocked_by?, workspace_mode? }` and returns `{ task: Task }`.
- `useCreateTask()` (`web/src/api/hooks.ts:724–737`) returns `task` and updates/invalidates `queryKeys.task` and `queryKeys.tasksAll`.
- On the server, `state.engine.create_task` creates the task as `Actor::User` and wakes an active `assignee_agent_id` (or team manager for `assignee_team_id`) atomically.

---

## 3. Design & behavior

Extract one shared component, `web/src/components/TaskDockComposer.tsx`, used by `AgentDetailPage`, `HomePage`, and `TasksPage` so submission guards, inline feedback, keyboard semantics, and mobile sizing live in a single place with zero duplicated logic.

### 3.1 Agent page direct dispatch (`AgentDetailPage.tsx`)

- **Default action (Enter or Send button):**
  - Trim `draft`. If empty (`!trimmed`), do nothing (no RPC call, no modal, no validation error).
  - Guard against double-submit with both `submittingRef.current` (synchronous check before async work) and `submitting` (`createTask.isPending`).
  - Call `createTask.mutateAsync` immediately with:
    ```ts
    {
      company_id: activeCompanyId,
      title: trimmed,
      description: "",
      status: "todo",
      priority: "medium",
      kind: "work",
      assignee_agent_id: agent.id,
    }
    ```
  - **On success:** Clear `draft` (`setDraft("")`), clear any error, and display brief inline feedback directly above `.write` using `.dock-note` (`role="status"`):
    > Task #{task.number} given to {agent.name}. [Open](/tasks/{task.id})
    (Clear the status note automatically when the user edits `draft` again so it stays fresh without relying on timers.)
    `Its tasks` updates automatically via `useCreateTask`'s invalidation of `queryKeys.tasksAll(company_id)`.
  - **On error:** Keep `draft` intact so the user does not lose their text, and show `formatErrorMessage(err, "Could not create task.")` in `.dock-note[role="alert"]` above `.write`.
- **Secondary "Add details" button:**
  - Rendered right beside the **Send** button inside `.write` (`type="button"`, `aria-label="Add details"`, `title="Add details"`, disabled while `isPending`).
  - Clicking **Add details** opens the existing `<Sheet title={\`New task for ${agent.name}\`}>` containing `<TaskCreateForm>` pre-filled with:
    - `defaultTitle={draft.trim()}` (works cleanly when `draft` is empty, opening with `""`)
    - `defaultAssigneeId={agent.id}`
  - Submitting `<TaskCreateForm>` clears `draft`, closes the sheet, and shows the same `.dock-note` confirmation link; canceling/dismissing the sheet preserves `draft` in the dock.
- **Retired agents:** Dock remains hidden when `retired` (`archived || deleted`).

### 3.2 Home page direct dispatch (`HomePage.tsx`)

#### Tradeoff: Default target on Home when pressing Enter / Send

| Option | Pros | Cons |
|---|---|---|
| **A. Always create `Unassigned` on Home** | Predictable with multiple agents. | Wakes nobody (`plan/05`); solo-founder setups with 1 agent still have to open the task to assign it, and `home.spec.ts` / `agent-tools.spec.ts` would not wake Ada on Enter. |
| **B. Silent auto-assign to single agent / top-level lead** | 1-keystroke wake for 1 agent. | Invisible magic when 2+ agents exist; user cannot tell before pressing Enter who receives the task, nor override it without opening the modal. |
| **C. Explicit compact inline assignee selector in the dock + smart default** | Transparent before sending: user sees and can change the target in 1 click without opening a dialog, and Enter still dispatches immediately. | Adds one compact `<select>` pill in the dock bar. |

**Decision: Option C (inline quick-assignee selector with smart default).**
- **Default target rule:**
  - Let `activeAgents = agents.filter((a) => a.status === "active")`.
  - If `activeAgents.length === 1`, default the quick selector to `activeAgents[0].id` (so in single-agent setups—including `home.spec.ts` and `agent-tools.spec.ts`—typing a task and pressing Enter immediately dispatches to Ada and wakes her).
  - Otherwise (`0` active agents or `2+` active agents), default to `""` (`Unassigned`) so Home never guesses between multiple specialists or wakes a paused agent unexpectedly.
  - Once the user explicitly picks an assignee (an agent or a team via `AssigneeOptions`) in the dock selector, preserve that choice across drafts in component state until changed or the selected ID disappears from `agents`/`teams`.
- **Control placement:**
  - A quiet inline `<select>` pill (`aria-label="Assign task to"`) tucked just above `.write` (or at the leading edge of `.dock-head`, sharing the row with `.dock-note` when present, e.g. `To: Ada — Engineer ▾` / `To: Unassigned ▾`) so `.write` itself stays clean and uncluttered on 360px phones while keeping the target unmistakable.
  - When `agents.length === 0`, omit or keep disabled/hidden (`Unassigned` only) so an empty company sees no extra selector chrome.
- **Direct dispatch & "Add details" on Home:**
  - Pressing **Enter** or clicking **Send** dispatches `tasks.create` immediately with `{ company_id, title: trimmed, description: "", status: "todo", priority: "medium", kind: "work", ...assigneeFields }` (if an agent or `team:...` is selected, pass `assignee_agent_id` or `assignee_team_id`; otherwise omit both for Unassigned).
  - **On success:** Clear `draft`, show `.dock-note` (`role="status"`) with a link to the created task:
    - When assigned to an agent/team: `Task #{task.number} given to {targetName}. Open`
    - When unassigned: `Task #{task.number} created (unassigned). Open`
  - **On error:** Preserve `draft`, show `.dock-note[role="alert"]`.
  - **Add details button** beside **Send**: opens `<Sheet title="New task">` with `<TaskCreateForm>` pre-filled with `defaultTitle={draft.trim()}` and the currently selected dock assignee (`defaultAssignee` supporting both `AgentId` and `team:<TeamId>`).

### 3.3 Tasks page (`TasksPage.tsx`)

**Align `TasksPage.tsx` with `HomePage.tsx` using the same `<TaskDockComposer>`.**

Why align instead of leaving `TasksPage` on the old dialog-on-Enter flow:
- `HomePage` and `TasksPage` share the exact same `.home-dock` / `.write` UI and placeholder (`"Write a task for your company"`). Having Enter dispatch immediately on Home and Agent pages while opening a modal on Tasks would violate user expectations.
- `TasksPage` already has `extra.agent` in URL search params: if `?agent=<agentId>` is active (and not `__unassigned__`) and the user hasn't manually changed the dock selector, initialize the dock's default target to that filtered agent; otherwise use the same smart default as Home (`activeAgents.length === 1` → that agent, else `Unassigned`).
- Clicking **Add details** opens `<Sheet title="New task">` pre-filled with `defaultTitle={draft.trim()}` and the selected dock assignee (preserving the full modal path for `openNewTaskForm` in E2E tests and users wanting descriptions/projects/priorities/blockers).

*(Note: `TaskDetailPage.tsx` uses `.home-dock` to post comments/replies to an existing task, not to create tasks—leave `TaskDetailPage.tsx` unchanged.)*

### 3.4 `TaskCreateForm.tsx` minor alignment

- Extend `TaskCreateFormProps` so `defaultAssigneeId?: string` (or `defaultAssignee?: string`) accepts both an `AgentId` and `${TEAM_ASSIGNEE}${TeamId}`, so clicking **Add details** after picking a team in the Home/Tasks quick selector preserves the team selection inside the sheet.
- Ensure `<Sheet>` on `AgentDetailPage.tsx` conditionally renders `<TaskCreateForm>` only while open (`{taskTitle !== null ? <Sheet ...>...</Sheet> : null}`, matching `HomePage.tsx` and `TasksPage.tsx`) so `TaskCreateForm`'s `useState(defaultTitle ?? "")` and `useState(defaultAssigneeId ?? "")` always initialize freshly on open.

---

## 4. Layout, Styling, and Accessibility

All CSS uses only tokens from `design/tokens.css` (no hardcoded colors/radii; verified with `pnpm --dir design check`):

- **Button structure inside `.write`** (`web/src/styles/shell.css`):
  - Keep existing input `id`s and `<label className="sr-only">` strings (`#agent-new-task` / `"Give <Name> a task"`, `#home-new-task` / `"New task"`, `#tasks-new-task` / `"New task"`) so labels and accessibility landmarks stay intact.
  - Place **Add details** (`type="button"`) immediately before **Send** (`type="submit"`) inside `.write`:
    - On desktop (`>= 600px`): `.dock-details` renders as a quiet compact button (`height: 34px`, `padding: 0 10px`, `gap: 6px`, `border-radius: var(--rounded-control)`, `color: var(--text-secondary)`, hover `background: var(--hover); color: var(--text)`) with `<SlidersHorizontal className="icon" aria-hidden="true" />` and `<span className="dock-details-label">Add details</span>`.
    - On mobile (`@media (max-width: 599.98px)`): `.dock-details-label` hides visually (`sr-only` behavior via CSS or `display: none` while `aria-label="Add details"` and `title="Add details"` remain on the button) and `.dock-details` becomes `width: 44px; height: 44px; padding: 0;`—matching `.icon-btn`'s `44×44px` touch target and leaving plenty of width for the text input on a `360px` phone.
  - **Send** button (`type="submit"`):
    - Class `.icon-btn.dock-send` (`34×34px` desktop, `44×44px` mobile), `aria-label` set to `` `Send task to ${agentName}` `` on agent pages or `"Send task"` on Home/Tasks, `title="Send task"`.
    - When `draft.trim().length > 0` and not pending, style `.dock-send[data-ready="true"]` subtly with `color: var(--text)` (or primary action pill `background: var(--action); color: var(--action-text)` on hover/ready—using tokens only).
    - While pending (`isPending`), set `disabled` on both buttons, `readOnly` + `aria-busy="true"` on the `<input>`, and show `<Loader2 className="icon animate-spin" aria-hidden="true" />` in the Send button (respecting `@media (prefers-reduced-motion: reduce)`).
- **Dock header row (`.dock-bar` above `.write`):**
  - Contains the `.dock-note` status/error feedback (`role="status"` on success with `<Link to={\`/tasks/${created.id}\`}>`, `role="alert"` on RPC failure) and, on Home/Tasks when agents exist, the compact `<select className="dock-target">` (`min-height: 30px` desktop, `44px` on `< 600px` mobile touch target, styled with `--text-secondary`, `--line`, `--raised`, `--rounded-control`).
- **Keyboard behavior:**
  - Pressing **Enter** in the `<input>` always triggers `onSubmit` (direct dispatch) because **Add details** has `type="button"`.
  - Focus ring comes from `.write:focus-within` (`outline: 2px solid var(--text)`) and global `:focus-visible` on the buttons and `<select>`.

---

## 5. Testing & Documentation updates

### 5.1 Unit / component tests (Vitest + Testing Library)

| File | Updates & new cases |
|---|---|
| `web/src/components/TaskDockComposer.test.tsx` (new) | Direct dispatch on Enter and Send click; empty / whitespace Enter does nothing; double-submit guard ignores second submit while `tasks.create` promise is pending; RPC failure preserves `draft` and renders `role="alert"`; success clears `draft`, renders `role="status"` link to `/tasks/:id`, and clears notice when typing again; **Add details** opens sheet with `draft` (including when empty) and creates nothing by itself. |
| `web/src/pages/TeamScreens.test.tsx` | Add tests under `describe("One agent")` for `AgentDetailPage`: typing in `"Give Ada a task"` + Enter dispatches `tasks.create` with `assignee_agent_id: "agent-1"`, `status: "todo"`, `priority: "medium"`, `description: ""`; empty Enter sends nothing; clicking **Add details** opens `"New task for Ada"` dialog with `Title` pre-filled and `Assignee` defaulted to Ada; RPC error preserves `draft`. |
| `web/src/pages/HomePage.test.tsx` | Update line 466 (`"opens the new-task form..."`) to assert: (1) typing + Enter dispatches `tasks.create` directly (defaulting to Ada when she is the only active agent, or Unassigned when 2+ active agents exist unless changed via `"Assign task to"`); (2) clicking **Add details** opens `"New task"` dialog with the typed title and calls `tasks.create` 0 times. |
| `web/src/pages/TasksPage.test.tsx` | Update line 369 (`"gives a task from the box at the bottom..."`) to test direct dispatch on Enter/Send AND clicking **Add details** to open the `"New task"` sheet pre-filled with `"Check the footer"`. |
| `web/src/App.reconnect.test.tsx` | Update lines 301–312 (`"Wired via hook"`) to either test direct dispatch (`Enter` / `"Send task"`) or click `"Add details"` before `"Create task"`, verifying `tasks.create` is still wired end-to-end through `useCreateTask`. |

### 5.2 Playwright E2E specs

| File | Updates & new cases |
|---|---|
| `web/e2e/helpers.ts` | Update `openNewTaskForm(page, title)` (lines 411–416) to fill `title` if non-empty and click `page.getByRole("button", { name: "Add details" })` instead of pressing Enter. All 5 downstream specs (`app.spec.ts`, `governance.spec.ts`, `connectors.spec.ts`, `composio.spec.ts`, `agent-settings.spec.ts`) continue exercising the full modal form automatically. |
| `web/e2e/home.spec.ts` | Update `giveTaskFromHome` (lines 40–49) so typing in `"New task"` and pressing Enter dispatches directly to Ada (the sole active agent) with no dialog, and verify `"Add details"` opens the `"New task"` dialog with the typed title on both desktop (`1280×800`) and phone (`360×780`). |
| `web/e2e/agent-tools.spec.ts` | Update lines 94–99: typing `"Ship the thing"` and pressing Enter on Home dispatches directly to Ada without opening a dialog (and still leaves Ada waiting for Claude Code with zero running rows). |
| `web/e2e/team.spec.ts` | Add a quick assertion on `AgentDetailPage` (desktop + phone) verifying `#agent-new-task` + **Add details** and direct dispatch layout pass `assertScreenLayout`. |

### 5.3 Docs (`site/content/docs/`)

- `site/content/docs/1.get-started/3.your-first-task.md` (§ "Give it a task", lines 28–34): Document direct dispatch from the agent's page or Home/Tasks (type and press Enter to send right away) alongside **Add details** when you need a description, project, priority, or assignee picker.
- `site/content/docs/2.using-zerohead/2.tasks-and-runs.md` (line 10): Update the sentence *"Type a task in the box at the bottom and press Enter: the new-task form opens with your words as the title."* to explain that pressing Enter sends the task right away and **Add details** opens the full form.

---

## 6. Verification checklist (for implementation PR)

1. `pnpm --dir design check` (tokens & contrast parity).
2. `pnpm --dir web typecheck && pnpm --dir web test` (all Vitest specs including updated `HomePage.test.tsx`, `TasksPage.test.tsx`, `TeamScreens.test.tsx`, `App.reconnect.test.tsx`, and new `TaskDockComposer.test.tsx`).
3. `pnpm --dir web build`.
4. `pnpm --dir site build` (if docs are edited, verify clean static build).
5. Targeted Playwright E2E specs (`home.spec.ts`, `tasks.spec.ts`, `team.spec.ts`, `agent-tools.spec.ts`, `app.spec.ts`) covering both desktop (`1280×800`) and phone (`360×780`) layouts, 44px mobile touch targets, and zero horizontal overflow (`assertScreenLayout`).
