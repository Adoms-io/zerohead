<script setup lang="ts">
const props = defineProps<{
  chapterId: 'teams' | 'guardrails' | 'local' | 'integrations'
}>()

const teamsTab = ref<'delegation' | 'memory'>('delegation')
const cascadeDone = ref(false)
const commitUndone = ref(false)
const skillFeedback = ref<'helpful' | 'not-helpful'>('helpful')

const guardrailsTab = ref<'budget' | 'fallback' | 'retry'>('budget')

const localTab = ref<'web' | 'tui' | 'chat' | 'phone'>('web')
const phoneApproval = ref<'pending' | 'approved' | 'rejected'>('pending')

const integrationsTab = ref<'trigger' | 'routine' | 'bridge'>('trigger')

const adapters = [
  'Claude Code',
  'Antigravity',
  'Codex',
  'OpenCode',
  'Cursor',
  'Pi',
  'Process scripts',
  'HTTP services'
]
</script>

<template>
  <div class="demo-panel">
    <!-- Chapter 1: Teams & Git Memory -->
    <template v-if="props.chapterId === 'teams'">
      <div class="demo-tabs" role="group" aria-label="Teams and memory views">
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': teamsTab === 'delegation' }"
          :aria-pressed="teamsTab === 'delegation'"
          @click="teamsTab = 'delegation'"
        >
          Delegation
        </button>
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': teamsTab === 'memory' }"
          :aria-pressed="teamsTab === 'memory'"
          @click="teamsTab = 'memory'"
        >
          Git memory
        </button>
      </div>

      <div v-if="teamsTab === 'delegation'" class="demo-body">
        <div class="demo-task-tree">
          <div class="demo-task-parent">
            <div class="demo-task-head">
              <span class="status-dot" :class="cascadeDone ? 'status-dot-muted' : 'status-dot-water'" aria-hidden="true" />
              <span class="demo-task-title">#48 Ship v2.4 webhook retry queue</span>
            </div>
            <p class="demo-meta">Mira · Engineering Lead · {{ cascadeDone ? 'Done (with 2 subtasks)' : 'In progress · 2 subtasks' }}</p>
          </div>

          <ul class="demo-subtasks">
            <li class="demo-subtask">
              <div class="demo-task-head">
                <span class="status-dot" :class="cascadeDone ? 'status-dot-muted' : 'status-dot-water status-dot-pulse'" aria-hidden="true" />
                <span class="demo-task-title">#49 Implement exponential backoff</span>
              </div>
              <p class="demo-meta">Devon · {{ cascadeDone ? 'Done' : 'Unblocks #50' }}</p>
            </li>
            <li class="demo-subtask">
              <div class="demo-task-head">
                <span class="status-dot" :class="cascadeDone ? 'status-dot-muted' : 'status-dot-water status-dot-pulse'" aria-hidden="true" />
                <span class="demo-task-title">#50 Update settings UI and v2.4 docs</span>
              </div>
              <p class="demo-meta">Sora · {{ cascadeDone ? 'Done' : 'Running' }}</p>
            </li>
          </ul>
        </div>

        <div v-if="!cascadeDone" class="demo-callout">
          <span class="needs-inline">1 decision reported up</span>
          <span class="demo-meta">Mira escalated payload retention (7 vs 30 days) to Needs you.</span>
        </div>

        <div class="demo-action-bar">
          <button
            v-if="!cascadeDone"
            type="button"
            class="btn small"
            @click="cascadeDone = true"
          >
            Mark #48 and 2 subtasks as done
          </button>
          <template v-else>
            <p class="demo-status-line" role="status">Marked #48, #49, and #50 done in one transaction.</p>
            <button type="button" class="stage-reset" @click="cascadeDone = false">Reset</button>
          </template>
        </div>
      </div>

      <div v-else class="demo-body">
        <p class="demo-mono-head"><code>memory.git · local Markdown commits</code></p>
        <ul class="demo-commit-list">
          <li class="demo-commit-row">
            <div class="demo-commit-main">
              <code>decisions/webhook-retention.md</code>
              <p class="demo-meta">
                {{ commitUndone ? 'Reverted 8f3a2c in commit 9b4e10 · Ready to restore' : 'commit 8f3a2c · Mira · 7-day payload retention policy' }}
              </p>
            </div>
            <button
              type="button"
              class="demo-mini-btn"
              :aria-pressed="commitUndone"
              @click="commitUndone = !commitUndone"
            >
              {{ commitUndone ? 'Restore' : 'Undo' }}
            </button>
          </li>

          <li class="demo-commit-row">
            <div class="demo-commit-main">
              <code>skills/release-checklist.md</code>
              <p class="demo-meta">
                Company Skill · 4 runs · {{ skillFeedback === 'helpful' ? 'Kept in Engineering prompt context' : 'Flagged for next weekly reflection' }}
              </p>
            </div>
            <div class="demo-mini-group">
              <button
                type="button"
                class="demo-mini-btn"
                :class="{ 'demo-mini-btn-active': skillFeedback === 'helpful' }"
                :aria-pressed="skillFeedback === 'helpful'"
                @click="skillFeedback = 'helpful'"
              >
                Helpful
              </button>
              <button
                type="button"
                class="demo-mini-btn"
                :class="{ 'demo-mini-btn-active': skillFeedback === 'not-helpful' }"
                :aria-pressed="skillFeedback === 'not-helpful'"
                @click="skillFeedback = 'not-helpful'"
              >
                Not helpful
              </button>
            </div>
          </li>

          <li class="demo-commit-row">
            <div class="demo-commit-main">
              <code>teams/engineering/conventions.md</code>
              <p class="demo-meta">Scoped to Engineering · Loaded for Devon and Sora</p>
            </div>
          </li>
        </ul>
      </div>
    </template>

    <!-- Chapter 2: Budgets, Fallbacks & No Auto-Retry -->
    <template v-else-if="props.chapterId === 'guardrails'">
      <div class="demo-tabs" role="group" aria-label="Budget and safety views">
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': guardrailsTab === 'budget' }"
          :aria-pressed="guardrailsTab === 'budget'"
          @click="guardrailsTab = 'budget'"
        >
          Fail-closed budget
        </button>
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': guardrailsTab === 'fallback' }"
          :aria-pressed="guardrailsTab === 'fallback'"
          @click="guardrailsTab = 'fallback'"
        >
          Fallback chain
        </button>
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': guardrailsTab === 'retry' }"
          :aria-pressed="guardrailsTab === 'retry'"
          @click="guardrailsTab = 'retry'"
        >
          No auto-retry
        </button>
      </div>

      <div v-if="guardrailsTab === 'budget'" class="demo-body">
        <div class="demo-budget-summary">
          <div class="stage-budget-row">
            <span class="demo-strong">Fieldnotes monthly budget</span>
            <span class="stage-tabular">$41.80 / $120.00</span>
          </div>
          <div class="budget-track" aria-hidden="true">
            <div class="budget-fill budget-fill-35" />
          </div>
        </div>

        <ul class="demo-cap-list">
          <li class="demo-cap-row">
            <div class="stage-budget-row">
              <span>Mira</span>
              <span class="stage-tabular">$18.40 / $45</span>
            </div>
            <div class="budget-track" aria-hidden="true">
              <div class="budget-fill budget-fill-41" />
            </div>
          </li>
          <li class="demo-cap-row">
            <div class="stage-budget-row">
              <span>Devon</span>
              <span class="stage-tabular">$12.60 / $35</span>
            </div>
            <div class="budget-track" aria-hidden="true">
              <div class="budget-fill budget-fill-36" />
            </div>
          </li>
          <li class="demo-cap-row">
            <div class="stage-budget-row">
              <span>Sora</span>
              <span class="stage-tabular">$7.30 / $25</span>
            </div>
            <div class="budget-track" aria-hidden="true">
              <div class="budget-fill budget-fill-29" />
            </div>
          </li>
          <li class="demo-cap-row">
            <div class="stage-budget-row">
              <span>Nadia</span>
              <span class="stage-tabular">$3.50 / $15</span>
            </div>
            <div class="budget-track" aria-hidden="true">
              <div class="budget-fill budget-fill-23" />
            </div>
          </li>
        </ul>

        <div class="needs-card demo-hold-card">
          <span class="needs-tag">Cap check simulation</span>
          <p class="demo-hold-text">
            $15.00 reached on Nadia → Next run blocked before start. Waiting on owner.
          </p>
        </div>
      </div>

      <div v-else-if="guardrailsTab === 'fallback'" class="demo-body">
        <div class="demo-flow">
          <div class="demo-flow-step">
            <div class="demo-flow-head">
              <span class="demo-strong">Mira · Primary: Claude Code</span>
              <span class="demo-tag-plain">Usage window reached</span>
            </div>
            <p class="demo-meta">Primary CLI reported 5-hour window limit; switched cleanly before run start.</p>
          </div>
          <div class="demo-flow-step">
            <div class="demo-flow-head">
              <span class="demo-task-head">
                <span class="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
                <span class="demo-strong">Fallback #1: Antigravity</span>
              </span>
              <span class="demo-meta">Running inside $45.00 cap</span>
            </div>
            <p class="demo-meta">Automatically returns to Claude Code once the primary usage window resets.</p>
          </div>
        </div>
      </div>

      <div v-else class="demo-body">
        <div class="demo-flow">
          <div class="demo-flow-step">
            <p class="demo-strong">Run #112 · Devon · Ended on test timeout</p>
            <p class="demo-meta">
              <span class="needs-inline">Stopped — 0 automatic retries · Waiting on you</span>
            </p>
            <p class="demo-meta">Failed runs stay stopped until you inspect them. Notifications and reports never wake an agent.</p>
          </div>
          <div class="demo-storage-foot">
            <code>SQLite: ~/.local/share/zerohead/fieldnotes.db · Memory: memory.git</code>
          </div>
        </div>
      </div>
    </template>

    <!-- Chapter 3: Local Binary, TUI, Standalone Chat & Phone Connect -->
    <template v-else-if="props.chapterId === 'local'">
      <div class="demo-tabs" role="group" aria-label="Control surface views">
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': localTab === 'web' }"
          :aria-pressed="localTab === 'web'"
          @click="localTab = 'web'"
        >
          Web app
        </button>
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': localTab === 'tui' }"
          :aria-pressed="localTab === 'tui'"
          @click="localTab = 'tui'"
        >
          zerohead tui
        </button>
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': localTab === 'chat' }"
          :aria-pressed="localTab === 'chat'"
          @click="localTab = 'chat'"
        >
          Standalone Chat
        </button>
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': localTab === 'phone' }"
          :aria-pressed="localTab === 'phone'"
          @click="localTab = 'phone'"
        >
          Phone Connect
        </button>
      </div>

      <div v-if="localTab === 'web'" class="demo-body">
        <div class="demo-web-bar">
          <code>127.0.0.1</code>
          <span class="demo-meta">Linux x86_64 · macOS Apple Silicon · Windows 10/11 x64</span>
        </div>
        <ul class="demo-adapter-map">
          <li><span class="demo-strong">Mira</span><span class="demo-meta">Engineering Lead</span><code>Claude Code → Antigravity</code></li>
          <li><span class="demo-strong">Devon</span><span class="demo-meta">Backend Dev</span><code>Codex</code></li>
          <li><span class="demo-strong">Sora</span><span class="demo-meta">Frontend &amp; Docs</span><code>Antigravity</code></li>
          <li><span class="demo-strong">Nadia</span><span class="demo-meta">Support &amp; Ops</span><code>Pi</code></li>
        </ul>
      </div>

      <div v-else-if="localTab === 'tui'" class="demo-body">
        <div class="demo-tui">
          <div class="demo-tui-bar">[1] Inbox (2)  [2] Tasks  [3] Agents  [4] Runs</div>
          <div class="demo-tui-row">
            <span class="needs-inline">Approval</span>
            <span>Nadia · Send reply to acme-ops@customer.example</span>
          </div>
          <div class="demo-tui-row">
            <span class="needs-inline">Decision</span>
            <span>Mira · Keep failed webhook payloads for 7 or 30 days?</span>
          </div>
          <div class="demo-tui-keys">[a] Approve  [r] Reject</div>
          <div class="demo-tui-foot">
            <span class="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
            <span>Devon #49 zh/49-webhook-retries</span>
          </div>
        </div>
      </div>

      <div v-else-if="localTab === 'chat'" class="demo-body">
        <p class="demo-meta demo-chat-meta">Direct 1-on-1 chat · Zero companies required · Optional read-only context: Fieldnotes</p>
        <div class="demo-chat-stack">
          <div class="demo-chat-user">
            <span class="demo-chat-who">You</span>
            <p>Summarize webhook retry progress since Monday</p>
          </div>
          <div class="demo-chat-reply">
            <span class="demo-chat-who">Standalone Chat</span>
            <p>
              Devon implemented exponential backoff on <code>zh/49-webhook-retries</code> (14 of 16 integration tests passing).
              Sora is drafting the retry-policy form and migration guide on <code>#50</code>, while Mira is waiting on your 7- vs 30-day payload retention call.
            </p>
          </div>
        </div>
      </div>

      <div v-else class="demo-body">
        <div class="demo-phone">
          <div class="demo-phone-head">
            <code>connect.zerohead.app</code>
            <span>End-to-end encrypted · No open ports</span>
          </div>
          <div class="needs-card demo-phone-card">
            <span :class="phoneApproval === 'pending' ? 'needs-tag' : 'resolved-tag'">Approval</span>
            <p class="demo-strong">Send reply to acme-ops@customer.example via Gmail</p>
            <p class="demo-meta">Nadia · Task #51 · Connector: Gmail</p>
            <div v-if="phoneApproval === 'pending'" class="needs-actions">
              <button type="button" class="btn main small" @click="phoneApproval = 'approved'">Approve &amp; send</button>
              <button type="button" class="btn small" @click="phoneApproval = 'rejected'">Reject</button>
            </div>
            <div v-else class="demo-phone-done">
              <p class="stage-resolved" role="status">
                {{ phoneApproval === 'approved' ? 'Approved from phone — sent via Gmail.' : 'Rejected from phone — Nadia stopped.' }}
              </p>
              <button type="button" class="stage-reset" @click="phoneApproval = 'pending'">Reset</button>
            </div>
          </div>
        </div>
      </div>

      <div class="adapter-strip">
        <ul class="adapter-chips" aria-label="Built-in agent adapters">
          <li v-for="adapter in adapters" :key="adapter" class="adapter-chip">{{ adapter }}</li>
        </ul>
      </div>
    </template>

    <!-- Chapter 4: Triggers, Routines & Chat Bridge -->
    <template v-else>
      <div class="demo-tabs" role="group" aria-label="Automation and messaging views">
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': integrationsTab === 'trigger' }"
          :aria-pressed="integrationsTab === 'trigger'"
          @click="integrationsTab = 'trigger'"
        >
          Event Trigger
        </button>
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': integrationsTab === 'routine' }"
          :aria-pressed="integrationsTab === 'routine'"
          @click="integrationsTab = 'routine'"
        >
          Scheduled Routine
        </button>
        <button
          type="button"
          class="demo-tab"
          :class="{ 'demo-tab-active': integrationsTab === 'bridge' }"
          :aria-pressed="integrationsTab === 'bridge'"
          @click="integrationsTab = 'bridge'"
        >
          Chat Bridge
        </button>
      </div>

      <div v-if="integrationsTab === 'trigger'" class="demo-body">
        <dl class="demo-pipeline">
          <div class="demo-pipe-row">
            <dt>Event</dt>
            <dd>GitHub Trigger · Issue #312 opened ("Duplicate invoice webhook on timeout")</dd>
          </div>
          <div class="demo-pipe-row">
            <dt>Policy</dt>
            <dd>
              Nadia · <code>GITHUB_GET_ISSUE</code>: enabled · <code>GMAIL_SEND_EMAIL</code>: <span class="needs-inline">ask owner</span>
            </dd>
          </div>
          <div class="demo-pipe-row">
            <dt>Outcome</dt>
            <dd>Opened Task #51, linked root cause to Devon's #49 branch, and paused customer reply for owner approval.</dd>
          </div>
        </dl>
      </div>

      <div v-else-if="integrationsTab === 'routine'" class="demo-body">
        <dl class="demo-pipeline">
          <div class="demo-pipe-row">
            <dt>Schedule</dt>
            <dd>Weekdays 08:30 America/New_York · One run at a time · Notify only when needed</dd>
          </div>
          <div class="demo-pipe-row">
            <dt>Agent</dt>
            <dd>Nadia · Support &amp; Ops · Linear + Gmail connectors</dd>
          </div>
          <div class="demo-pipe-row">
            <dt>Outcome</dt>
            <dd>Triaged 6 overnight threads, closed 4 resolved items in Linear, and surfaced 1 billing question to Needs you.</dd>
          </div>
        </dl>
      </div>

      <div v-else class="demo-body">
        <dl class="demo-pipeline">
          <div class="demo-pipe-row">
            <dt>Owner message</dt>
            <dd><code>@Mira add 7-day payload retention to the v2.4 changelog</code></dd>
          </div>
          <div class="demo-pipe-row">
            <dt>Outcome</dt>
            <dd>Created Task #52 for Mira; inline approval buttons sync in place when decided from web, TUI, or phone.</dd>
          </div>
        </dl>
        <p class="demo-privacy-note">
          Chat bridge messages pass through Telegram, Slack, or WhatsApp servers without E2E encryption; turn on Titles only to omit message bodies, or use zerohead Connect for end-to-end encryption.
        </p>
      </div>
    </template>
  </div>
</template>
