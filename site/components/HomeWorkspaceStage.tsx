'use client'

import { ChevronRight } from 'lucide-react'
import { useState } from 'react'
import { SiteMark } from './SiteMark'

type StageTab = 'needs' | 'running' | 'team'
type ApprovalState = 'pending' | 'approved' | 'rejected'

export function HomeWorkspaceStage() {
  const [activeTab, setActiveTab] = useState<StageTab>('needs')
  const [approvalState, setApprovalState] = useState<ApprovalState>('pending')
  const [decisionChoice, setDecisionChoice] = useState<string | null>(null)
  const pendingCount = Number(approvalState === 'pending') + Number(!decisionChoice)

  function resetDemo() {
    setApprovalState('pending')
    setDecisionChoice(null)
  }

  return (
    <div className="stage-window">
      <div className="stage-shell">
        <aside className="stage-sidebar" aria-label="Fieldnotes workspace summary">
          <div className="stage-company">
            <span className="stage-company-name">
              <SiteMark />Fieldnotes
            </span>
            <span className="stage-budget-mini">$41.80 / $120</span>
          </div>
          <ul className="stage-roster">
            <li className="stage-agent">
              <span className={!decisionChoice ? 'agent-face agent-face-needs' : 'agent-face'} aria-hidden="true">M</span>
              <span className="stage-agent-info">
                <span className="stage-agent-name">Mira</span>
                <span className="stage-agent-meta">{decisionChoice ? 'Resumed Task #48' : 'Decision waiting'}</span>
              </span>
            </li>
            <li className="stage-agent">
              <span className="agent-face agent-face-water" aria-hidden="true">D</span>
              <span className="stage-agent-info">
                <span className="stage-agent-name">Devon</span>
                <span className="stage-agent-meta">Running #49</span>
              </span>
            </li>
            <li className="stage-agent">
              <span className="agent-face agent-face-water" aria-hidden="true">S</span>
              <span className="stage-agent-info">
                <span className="stage-agent-name">Sora</span>
                <span className="stage-agent-meta">Running #50</span>
              </span>
            </li>
            <li className="stage-agent">
              <span className={approvalState === 'pending' ? 'agent-face agent-face-needs' : 'agent-face'} aria-hidden="true">N</span>
              <span className="stage-agent-info">
                <span className="stage-agent-name">Nadia</span>
                <span className="stage-agent-meta">{approvalState === 'pending' ? 'Approval waiting' : 'Idle'}</span>
              </span>
            </li>
          </ul>
          <div className="stage-sidebar-foot">
            <div className="stage-budget-row">
              <span>Monthly budget</span>
              <span className="stage-tabular">$41.80 / $120.00</span>
            </div>
            <div className="budget-track" aria-hidden="true">
              <div className="budget-fill budget-fill-35" />
            </div>
          </div>
        </aside>
        <div className="stage-main">
          <div className="stage-tabs" role="group" aria-label="Workspace views">
            <button
              className={activeTab === 'needs' ? 'stage-tab stage-tab-active' : 'stage-tab'}
              type="button"
              aria-pressed={activeTab === 'needs'}
              onClick={() => setActiveTab('needs')}
            >
              <span>Needs you</span>
              <span className={pendingCount > 0 ? 'stage-count-needs' : 'stage-count-quiet'}>{pendingCount}</span>
            </button>
            <button
              className={activeTab === 'running' ? 'stage-tab stage-tab-active' : 'stage-tab'}
              type="button"
              aria-pressed={activeTab === 'running'}
              onClick={() => setActiveTab('running')}
            >
              <span className="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
              <span>Running now</span>
              <span className="stage-count-quiet">2</span>
            </button>
            <button
              className={activeTab === 'team' ? 'stage-tab stage-tab-active' : 'stage-tab'}
              type="button"
              aria-pressed={activeTab === 'team'}
              onClick={() => setActiveTab('team')}
            >
              <span>Team &amp; Delegation</span>
            </button>
          </div>
          <div className="stage-subbar">
            {activeTab === 'needs' ? (
              <p className="stage-subbar-text">{' '}Fieldnotes ·{' '}{pendingCount}{' '}{pendingCount === 1 ? 'item' : 'items'}{' '}waiting on you{' '}</p>
            ) :
            activeTab === 'running' ? (
              <p className="stage-subbar-text">{' '}2 active runs · $41.80 of $120.00 monthly budget{' '}</p>
            ) : (
              <p className="stage-subbar-text">{' '}Fieldnotes · 4 agents · 1 team · git-backed memory{' '}</p>
            )}
            {activeTab === 'needs' && pendingCount < 2 && (
              <button type="button" className="stage-reset" onClick={resetDemo}>{' '}Reset demo{' '}</button>
            )}
          </div>
          {activeTab === 'needs' ? (
            <div className="stage-body stage-needs-list">
              <article className="needs-card">
                <div className="needs-head">
                  <span className={approvalState === 'pending' ? 'needs-tag' : 'resolved-tag'}>Approval</span>
                  <span className="needs-meta">Nadia · Support &amp; Ops · Task #51 · Connector: Gmail</span>
                </div>
                <h3 className="needs-title">Send reply to acme-ops@customer.example via Gmail</h3>
                <p className="needs-preview">{' '}Explains the v2.4 retry fix for duplicate webhook deliveries and links the status page.{' '}</p>
                <details className="stage-details">
                  <summary>
                    <ChevronRight className="i" aria-hidden="true" />Details
                  </summary>
                  <p className="stage-details-body">
                    <code>Tool: GMAIL_SEND_EMAIL · To: acme-ops@customer.example · Subject: Re: Duplicate webhook deliveries (#312)</code>
                  </p>
                </details>
                {approvalState === 'pending' ? (
                  <div className="needs-actions">
                    <button type="button" className="btn main small" onClick={() => setApprovalState('approved')}>Approve &amp; send</button>
                    <button type="button" className="btn small" onClick={() => setApprovalState('rejected')}>Reject</button>
                  </div>
                ) : (
                  <p className="stage-resolved" role="status">{approvalState === 'approved' ? 'Approved — sent via Gmail connector.' : 'Rejected — Nadia stopped without sending.'}</p>
                )}
              </article>
              <article className="needs-card">
                <div className="needs-head">
                  <span className={!decisionChoice ? 'needs-tag' : 'resolved-tag'}>Decision</span>
                  <span className="needs-meta">Mira · Engineering Lead · Task #48 · Reported up</span>
                </div>
                <h3 className="needs-title">Keep failed webhook payloads for 7 or 30 days?</h3>
                <p className="needs-preview">{' '}Devon's retry queue is ready; 30-day retention requires an archive index migration.{' '}</p>
                {!decisionChoice ? (
                  <div className="needs-actions">
                    <button type="button" className="btn small" onClick={() => setDecisionChoice('7 days (ship in v2.4)')}>7 days (ship in v2.4)</button>
                    <button type="button" className="btn small" onClick={() => setDecisionChoice('30 days (add migration)')}>30 days (add migration)</button>
                  </div>
                ) : (
                  <p className="stage-resolved" role="status">{' '}Decided:{' '}{decisionChoice}{' '}— Mira resumed Task #48.{' '}</p>
                )}
              </article>
            </div>
          ) :
          activeTab === 'running' ? (
            <div className="stage-body stage-runs-list">
              <div className="run-row">
                <div className="run-title-line">
                  <span className="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
                  <span className="run-title">#49 Implement exponential backoff &amp; dead-letter table</span>
                </div>
                <p className="run-meta">Devon · Backend Dev · Codex</p>
                <p className="run-step">Running webhook retry integration tests (14 of 16 passing)</p>
                <p className="run-branch">
                  <code>zh/49-webhook-retries · +184 -22 · 4 files</code>
                </p>
                <p className="run-foot">Run #118 · 2m 14s · $0.42 · Ends on completion (no auto-retry)</p>
              </div>
              <div className="run-row">
                <div className="run-title-line">
                  <span className="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
                  <span className="run-title">#50 Update webhook settings UI and v2.4 migration docs</span>
                </div>
                <p className="run-meta">Sora · Frontend &amp; Docs · Antigravity</p>
                <p className="run-step">Drafting retry-policy settings form and v2.4 migration notes</p>
                <p className="run-branch">
                  <code>zh/50-webhook-docs · +96 -14 · 3 files</code>
                </p>
                <p className="run-foot">Run #119 · 1m 08s · $0.19 · Ends on completion (no auto-retry)</p>
              </div>
              <div className="run-row">
                <div className="run-title-line">
                  <span className="status-dot status-dot-muted" aria-hidden="true" />
                  <span className="run-title">#51 Triage Issue #312 and draft customer reply</span>
                </div>
                <p className="run-meta">Nadia · Support &amp; Ops · Pi</p>
                <p className="run-step">Ended cleanly · Linked Issue #312 to #49 and queued Gmail reply for approval.</p>
              </div>
            </div>
          ) : (
            <div className="stage-body stage-team-view">
              <ul className="org-tree">
                <li className="org-node">
                  <div className="org-line">
                    <span className="org-owner">You (Owner)</span>
                  </div>
                  <ul className="org-branch">
                    <li className="org-node">
                      <div className="org-line">
                        <span className="org-name">Mira</span>
                        <span className="org-detail">Engineering Lead (Claude Code → Antigravity) · #48 Ship v2.4 webhook retry queue</span>
                      </div>
                      <ul className="org-branch">
                        <li className="org-node">
                          <div className="org-line">
                            <span className="org-team-label">Team: Engineering</span>
                            <span className="org-detail">reports to Mira</span>
                          </div>
                          <ul className="org-branch">
                            <li className="org-node">
                              <div className="org-line">
                                <span className="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
                                <span className="org-name">Devon</span>
                                <span className="org-detail">
                                  Backend Dev (Codex) · #49 ·{' '}<code>zh/49-webhook-retries</code>
                                </span>
                              </div>
                            </li>
                            <li className="org-node">
                              <div className="org-line">
                                <span className="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
                                <span className="org-name">Sora</span>
                                <span className="org-detail">
                                  Frontend &amp; Docs (Antigravity) · #50 ·{' '}<code>zh/50-webhook-docs</code>
                                </span>
                              </div>
                            </li>
                          </ul>
                        </li>
                      </ul>
                    </li>
                    <li className="org-node">
                      <div className="org-line">
                        <span className="org-name">Nadia</span>
                        <span className="org-detail">Support &amp; Ops (Pi) · #51</span>
                        {approvalState === 'pending' ? (
                          <span className="needs-inline">1 approval waiting</span>
                        ) : (
                          <span className="org-detail">Idle</span>
                        )}
                      </div>
                    </li>
                  </ul>
                </li>
              </ul>
              <div className="memory-strip">
                <p className="memory-strip-head">Shared git memory</p>
                <ul className="memory-list">
                  <li>
                    <code>decisions/webhook-retention.md</code>
                    <span>commit 8f3a2c · Mira · Undo</span>
                  </li>
                  <li>
                    <code>skills/release-checklist.md</code>
                    <span>Company Skill · 4 runs · Helpful</span>
                  </li>
                  <li>
                    <code>teams/engineering/conventions.md</code>
                    <span>Scoped to Engineering</span>
                  </li>
                </ul>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  )
}
