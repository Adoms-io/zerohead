<script setup lang="ts">
type StageTab = 'needs' | 'running' | 'team'
type ApprovalState = 'pending' | 'approved' | 'rejected'

const activeTab = ref<StageTab>('needs')
const approvalState = ref<ApprovalState>('pending')
const decisionChoice = ref<string | null>(null)

const pendingCount = computed(() => {
  let count = 0
  if (approvalState.value === 'pending') count++
  if (!decisionChoice.value) count++
  return count
})

const anyResolved = computed(() => approvalState.value !== 'pending' || decisionChoice.value !== null)

function resetDemo() {
  approvalState.value = 'pending'
  decisionChoice.value = null
}
</script>

<template>
  <div class="stage-window">
    <div class="stage-shell">
      <aside class="stage-sidebar" aria-label="Fieldnotes workspace summary">
        <div class="stage-company">
          <span class="stage-company-name"><SiteMark />Fieldnotes</span>
          <span class="stage-budget-mini">$41.80 / $120</span>
        </div>

        <ul class="stage-roster">
          <li class="stage-agent">
            <span class="agent-face" :class="!decisionChoice ? 'agent-face-needs' : ''" aria-hidden="true">M</span>
            <span class="stage-agent-info">
              <span class="stage-agent-name">Mira</span>
              <span class="stage-agent-meta">{{ decisionChoice ? 'Resumed Task #48' : 'Decision waiting' }}</span>
            </span>
          </li>
          <li class="stage-agent">
            <span class="agent-face agent-face-water" aria-hidden="true">D</span>
            <span class="stage-agent-info">
              <span class="stage-agent-name">Devon</span>
              <span class="stage-agent-meta">Running #49</span>
            </span>
          </li>
          <li class="stage-agent">
            <span class="agent-face agent-face-water" aria-hidden="true">S</span>
            <span class="stage-agent-info">
              <span class="stage-agent-name">Sora</span>
              <span class="stage-agent-meta">Running #50</span>
            </span>
          </li>
          <li class="stage-agent">
            <span class="agent-face" :class="approvalState === 'pending' ? 'agent-face-needs' : ''" aria-hidden="true">N</span>
            <span class="stage-agent-info">
              <span class="stage-agent-name">Nadia</span>
              <span class="stage-agent-meta">{{ approvalState === 'pending' ? 'Approval waiting' : 'Idle' }}</span>
            </span>
          </li>
        </ul>

        <div class="stage-sidebar-foot">
          <div class="stage-budget-row">
            <span>Monthly budget</span>
            <span class="stage-tabular">$41.80 / $120.00</span>
          </div>
          <div class="budget-track" aria-hidden="true">
            <div class="budget-fill budget-fill-35" />
          </div>
        </div>
      </aside>

      <div class="stage-main">
        <div class="stage-tabs" role="group" aria-label="Workspace views">
          <button
            type="button"
            class="stage-tab"
            :class="{ 'stage-tab-active': activeTab === 'needs' }"
            :aria-pressed="activeTab === 'needs'"
            @click="activeTab = 'needs'"
          >
            <span>Needs you</span>
            <span :class="pendingCount > 0 ? 'stage-count-needs' : 'stage-count-quiet'">{{ pendingCount }}</span>
          </button>
          <button
            type="button"
            class="stage-tab"
            :class="{ 'stage-tab-active': activeTab === 'running' }"
            :aria-pressed="activeTab === 'running'"
            @click="activeTab = 'running'"
          >
            <span class="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
            <span>Running now</span>
            <span class="stage-count-quiet">2</span>
          </button>
          <button
            type="button"
            class="stage-tab"
            :class="{ 'stage-tab-active': activeTab === 'team' }"
            :aria-pressed="activeTab === 'team'"
            @click="activeTab = 'team'"
          >
            <span>Team &amp; Delegation</span>
          </button>
        </div>

        <div class="stage-subbar">
          <p v-if="activeTab === 'needs'" class="stage-subbar-text">
            Fieldnotes · {{ pendingCount }} {{ pendingCount === 1 ? 'item' : 'items' }} waiting on you
          </p>
          <p v-else-if="activeTab === 'running'" class="stage-subbar-text">
            2 active runs · $41.80 of $120.00 monthly budget
          </p>
          <p v-else class="stage-subbar-text">
            Fieldnotes · 4 agents · 1 team · git-backed memory
          </p>
          <button
            v-if="activeTab === 'needs' && anyResolved"
            type="button"
            class="stage-reset"
            @click="resetDemo"
          >
            Reset demo
          </button>
        </div>

        <div v-if="activeTab === 'needs'" class="stage-body stage-needs-list">
          <article class="needs-card">
            <div class="needs-head">
              <span :class="approvalState === 'pending' ? 'needs-tag' : 'resolved-tag'">Approval</span>
              <span class="needs-meta">Nadia · Support &amp; Ops · Task #51 · Connector: Gmail</span>
            </div>
            <h3 class="needs-title">Send reply to acme-ops@customer.example via Gmail</h3>
            <p class="needs-preview">
              Explains the v2.4 retry fix for duplicate webhook deliveries and links the status page.
            </p>
            <details class="stage-details">
              <summary><UIcon name="i-lucide-chevron-right" class="i" aria-hidden="true" />Details</summary>
              <p class="stage-details-body">
                <code>Tool: GMAIL_SEND_EMAIL · To: acme-ops@customer.example · Subject: Re: Duplicate webhook deliveries (#312)</code>
              </p>
            </details>
            <div v-if="approvalState === 'pending'" class="needs-actions">
              <button type="button" class="btn main small" @click="approvalState = 'approved'">Approve &amp; send</button>
              <button type="button" class="btn small" @click="approvalState = 'rejected'">Reject</button>
            </div>
            <p v-else class="stage-resolved" role="status">
              {{ approvalState === 'approved' ? 'Approved — sent via Gmail connector.' : 'Rejected — Nadia stopped without sending.' }}
            </p>
          </article>

          <article class="needs-card">
            <div class="needs-head">
              <span :class="!decisionChoice ? 'needs-tag' : 'resolved-tag'">Decision</span>
              <span class="needs-meta">Mira · Engineering Lead · Task #48 · Reported up</span>
            </div>
            <h3 class="needs-title">Keep failed webhook payloads for 7 or 30 days?</h3>
            <p class="needs-preview">
              Devon's retry queue is ready; 30-day retention requires an archive index migration.
            </p>
            <div v-if="!decisionChoice" class="needs-actions">
              <button type="button" class="btn small" @click="decisionChoice = '7 days (ship in v2.4)'">7 days (ship in v2.4)</button>
              <button type="button" class="btn small" @click="decisionChoice = '30 days (add migration)'">30 days (add migration)</button>
            </div>
            <p v-else class="stage-resolved" role="status">
              Decided: {{ decisionChoice }} — Mira resumed Task #48.
            </p>
          </article>
        </div>

        <div v-else-if="activeTab === 'running'" class="stage-body stage-runs-list">
          <div class="run-row">
            <div class="run-title-line">
              <span class="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
              <span class="run-title">#49 Implement exponential backoff &amp; dead-letter table</span>
            </div>
            <p class="run-meta">Devon · Backend Dev · Codex</p>
            <p class="run-step">Running webhook retry integration tests (14 of 16 passing)</p>
            <p class="run-branch"><code>zh/49-webhook-retries · +184 -22 · 4 files</code></p>
            <p class="run-foot">Run #118 · 2m 14s · $0.42 · Ends on completion (no auto-retry)</p>
          </div>

          <div class="run-row">
            <div class="run-title-line">
              <span class="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
              <span class="run-title">#50 Update webhook settings UI and v2.4 migration docs</span>
            </div>
            <p class="run-meta">Sora · Frontend &amp; Docs · Antigravity</p>
            <p class="run-step">Drafting retry-policy settings form and v2.4 migration notes</p>
            <p class="run-branch"><code>zh/50-webhook-docs · +96 -14 · 3 files</code></p>
            <p class="run-foot">Run #119 · 1m 08s · $0.19 · Ends on completion (no auto-retry)</p>
          </div>

          <div class="run-row">
            <div class="run-title-line">
              <span class="status-dot status-dot-muted" aria-hidden="true" />
              <span class="run-title">#51 Triage Issue #312 and draft customer reply</span>
            </div>
            <p class="run-meta">Nadia · Support &amp; Ops · Pi</p>
            <p class="run-step">Ended cleanly · Linked Issue #312 to #49 and queued Gmail reply for approval.</p>
          </div>
        </div>

        <div v-else class="stage-body stage-team-view">
          <ul class="org-tree">
            <li class="org-node">
              <div class="org-line">
                <span class="org-owner">You (Owner)</span>
              </div>
              <ul class="org-branch">
                <li class="org-node">
                  <div class="org-line">
                    <span class="org-name">Mira</span>
                    <span class="org-detail">Engineering Lead (Claude Code → Antigravity) · #48 Ship v2.4 webhook retry queue</span>
                  </div>
                  <ul class="org-branch">
                    <li class="org-node">
                      <div class="org-line">
                        <span class="org-team-label">Team: Engineering</span>
                        <span class="org-detail">reports to Mira</span>
                      </div>
                      <ul class="org-branch">
                        <li class="org-node">
                          <div class="org-line">
                            <span class="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
                            <span class="org-name">Devon</span>
                            <span class="org-detail">Backend Dev (Codex) · #49 · <code>zh/49-webhook-retries</code></span>
                          </div>
                        </li>
                        <li class="org-node">
                          <div class="org-line">
                            <span class="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
                            <span class="org-name">Sora</span>
                            <span class="org-detail">Frontend &amp; Docs (Antigravity) · #50 · <code>zh/50-webhook-docs</code></span>
                          </div>
                        </li>
                      </ul>
                    </li>
                  </ul>
                </li>
                <li class="org-node">
                  <div class="org-line">
                    <span class="org-name">Nadia</span>
                    <span class="org-detail">Support &amp; Ops (Pi) · #51</span>
                    <span v-if="approvalState === 'pending'" class="needs-inline">1 approval waiting</span>
                    <span v-else class="org-detail">Idle</span>
                  </div>
                </li>
              </ul>
            </li>
          </ul>

          <div class="memory-strip">
            <p class="memory-strip-head">Shared git memory</p>
            <ul class="memory-list">
              <li><code>decisions/webhook-retention.md</code><span>commit 8f3a2c · Mira · Undo</span></li>
              <li><code>skills/release-checklist.md</code><span>Company Skill · 4 runs · Helpful</span></li>
              <li><code>teams/engineering/conventions.md</code><span>Scoped to Engineering</span></li>
            </ul>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
