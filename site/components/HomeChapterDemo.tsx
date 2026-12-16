'use client'

import { useState } from 'react'
import type { ChapterId } from '../lib/content/schema'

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

function TeamsDemo() {
  const [teamsTab, setTeamsTab] = useState<'delegation' | 'memory'>('delegation')
  const [cascadeDone, setCascadeDone] = useState(false)
  const [commitUndone, setCommitUndone] = useState(false)
  const [skillFeedback, setSkillFeedback] = useState<'helpful' | 'not-helpful'>('helpful')

  return (
    <>
      <div className="demo-tabs" role="group" aria-label="Teams and memory views">
        <button
          className={teamsTab === 'delegation' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={teamsTab === 'delegation'}
          onClick={() => setTeamsTab('delegation')}
        >{' '}Delegation{' '}</button>
        <button
          className={teamsTab === 'memory' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={teamsTab === 'memory'}
          onClick={() => setTeamsTab('memory')}
        >{' '}Git memory{' '}</button>
      </div>
      {teamsTab === 'delegation' ? (
        <div className="demo-body">
          <div className="demo-task-tree">
            <div className="demo-task-parent">
              <div className="demo-task-head">
                <span className={cascadeDone ? 'status-dot status-dot-muted' : 'status-dot status-dot-water'} aria-hidden="true" />
                <span className="demo-task-title">#48 Ship v2.4 webhook retry queue</span>
              </div>
              <p className="demo-meta">Mira · Engineering Lead ·{' '}{cascadeDone ? 'Done (with 2 subtasks)' : 'In progress · 2 subtasks'}</p>
            </div>
            <ul className="demo-subtasks">
              <li className="demo-subtask">
                <div className="demo-task-head">
                  <span className={cascadeDone ? 'status-dot status-dot-muted' : 'status-dot status-dot-water status-dot-pulse'} aria-hidden="true" />
                  <span className="demo-task-title">#49 Implement exponential backoff</span>
                </div>
                <p className="demo-meta">Devon ·{' '}{cascadeDone ? 'Done' : 'Unblocks #50'}</p>
              </li>
              <li className="demo-subtask">
                <div className="demo-task-head">
                  <span className={cascadeDone ? 'status-dot status-dot-muted' : 'status-dot status-dot-water status-dot-pulse'} aria-hidden="true" />
                  <span className="demo-task-title">#50 Update settings UI and v2.4 docs</span>
                </div>
                <p className="demo-meta">Sora ·{' '}{cascadeDone ? 'Done' : 'Running'}</p>
              </li>
            </ul>
          </div>
          {!cascadeDone && (
            <div className="demo-callout">
              <span className="needs-inline">1 decision reported up</span>
              <span className="demo-meta">Mira escalated payload retention (7 vs 30 days) to Needs you.</span>
            </div>
          )}
          <div className="demo-action-bar">
            {!cascadeDone ? (
              <button type="button" className="btn small" onClick={() => setCascadeDone(true)}>{' '}Mark #48 and 2 subtasks as done{' '}</button>
            ) : (
              <>
                <p className="demo-status-line" role="status">Marked #48, #49, and #50 done in one transaction.</p>
                <button type="button" className="stage-reset" onClick={() => setCascadeDone(false)}>Reset</button>
              </>
            )}
          </div>
        </div>
      ) : (
        <div className="demo-body">
          <p className="demo-mono-head">
            <code>memory.git · local Markdown commits</code>
          </p>
          <ul className="demo-commit-list">
            <li className="demo-commit-row">
              <div className="demo-commit-main">
                <code>decisions/webhook-retention.md</code>
                <p className="demo-meta">{commitUndone ? 'Reverted 8f3a2c in commit 9b4e10 · Ready to restore' : 'commit 8f3a2c · Mira · 7-day payload retention policy'}</p>
              </div>
              <button
                type="button"
                className="demo-mini-btn"
                aria-pressed={commitUndone}
                onClick={() => setCommitUndone(value => !value)}
              >{commitUndone ? 'Restore' : 'Undo'}</button>
            </li>
            <li className="demo-commit-row">
              <div className="demo-commit-main">
                <code>skills/release-checklist.md</code>
                <p className="demo-meta">{' '}Company Skill · 4 runs ·{' '}{skillFeedback === 'helpful' ? 'Kept in Engineering prompt context' : 'Flagged for next weekly reflection'}</p>
              </div>
              <div className="demo-mini-group">
                <button
                  className={skillFeedback === 'helpful' ? 'demo-mini-btn demo-mini-btn-active' : 'demo-mini-btn'}
                  type="button"
                  aria-pressed={skillFeedback === 'helpful'}
                  onClick={() => setSkillFeedback('helpful')}
                >{' '}Helpful{' '}</button>
                <button
                  className={skillFeedback === 'not-helpful' ? 'demo-mini-btn demo-mini-btn-active' : 'demo-mini-btn'}
                  type="button"
                  aria-pressed={skillFeedback === 'not-helpful'}
                  onClick={() => setSkillFeedback('not-helpful')}
                >{' '}Not helpful{' '}</button>
              </div>
            </li>
            <li className="demo-commit-row">
              <div className="demo-commit-main">
                <code>teams/engineering/conventions.md</code>
                <p className="demo-meta">Scoped to Engineering · Loaded for Devon and Sora</p>
              </div>
            </li>
          </ul>
        </div>
      )}
    </>
  )
}

function GuardrailsDemo() {
  const [guardrailsTab, setGuardrailsTab] = useState<'budget' | 'fallback' | 'retry'>('budget')

  return (
    <>
      <div className="demo-tabs" role="group" aria-label="Budget and safety views">
        <button
          className={guardrailsTab === 'budget' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={guardrailsTab === 'budget'}
          onClick={() => setGuardrailsTab('budget')}
        >{' '}Fail-closed budget{' '}</button>
        <button
          className={guardrailsTab === 'fallback' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={guardrailsTab === 'fallback'}
          onClick={() => setGuardrailsTab('fallback')}
        >{' '}Fallback chain{' '}</button>
        <button
          className={guardrailsTab === 'retry' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={guardrailsTab === 'retry'}
          onClick={() => setGuardrailsTab('retry')}
        >{' '}No auto-retry{' '}</button>
      </div>
      {guardrailsTab === 'budget' ? (
        <div className="demo-body">
          <div className="demo-budget-summary">
            <div className="stage-budget-row">
              <span className="demo-strong">Fieldnotes monthly budget</span>
              <span className="stage-tabular">$41.80 / $120.00</span>
            </div>
            <div className="budget-track" aria-hidden="true">
              <div className="budget-fill budget-fill-35" />
            </div>
          </div>
          <ul className="demo-cap-list">
            <li className="demo-cap-row">
              <div className="stage-budget-row">
                <span>Mira</span>
                <span className="stage-tabular">$18.40 / $45</span>
              </div>
              <div className="budget-track" aria-hidden="true">
                <div className="budget-fill budget-fill-41" />
              </div>
            </li>
            <li className="demo-cap-row">
              <div className="stage-budget-row">
                <span>Devon</span>
                <span className="stage-tabular">$12.60 / $35</span>
              </div>
              <div className="budget-track" aria-hidden="true">
                <div className="budget-fill budget-fill-36" />
              </div>
            </li>
            <li className="demo-cap-row">
              <div className="stage-budget-row">
                <span>Sora</span>
                <span className="stage-tabular">$7.30 / $25</span>
              </div>
              <div className="budget-track" aria-hidden="true">
                <div className="budget-fill budget-fill-29" />
              </div>
            </li>
            <li className="demo-cap-row">
              <div className="stage-budget-row">
                <span>Nadia</span>
                <span className="stage-tabular">$3.50 / $15</span>
              </div>
              <div className="budget-track" aria-hidden="true">
                <div className="budget-fill budget-fill-23" />
              </div>
            </li>
          </ul>
          <div className="needs-card demo-hold-card">
            <span className="needs-tag">Cap check simulation</span>
            <p className="demo-hold-text">{' '}$15.00 reached on Nadia → Next run blocked before start. Waiting on owner.{' '}</p>
          </div>
        </div>
      ) : guardrailsTab === 'fallback' ? (
        <div className="demo-body">
          <div className="demo-flow">
            <div className="demo-flow-step">
              <div className="demo-flow-head">
                <span className="demo-strong">Mira · Primary: Claude Code</span>
                <span className="demo-tag-plain">Usage window reached</span>
              </div>
              <p className="demo-meta">Primary CLI reported 5-hour window limit; switched cleanly before run start.</p>
            </div>
            <div className="demo-flow-step">
              <div className="demo-flow-head">
                <span className="demo-task-head">
                  <span className="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
                  <span className="demo-strong">Fallback #1: Antigravity</span>
                </span>
                <span className="demo-meta">Running inside $45.00 cap</span>
              </div>
              <p className="demo-meta">Automatically returns to Claude Code once the primary usage window resets.</p>
            </div>
          </div>
        </div>
      ) : (
        <div className="demo-body">
          <div className="demo-flow">
            <div className="demo-flow-step">
              <p className="demo-strong">Run #112 · Devon · Ended on test timeout</p>
              <p className="demo-meta">
                <span className="needs-inline">Stopped — 0 automatic retries · Waiting on you</span>
              </p>
              <p className="demo-meta">Failed runs stay stopped until you inspect them. Notifications and reports never wake an agent.</p>
            </div>
            <div className="demo-storage-foot">
              <code>SQLite: ~/.local/share/zerohead/fieldnotes.db · Memory: memory.git</code>
            </div>
          </div>
        </div>
      )}
    </>
  )
}

function LocalDemo() {
  const [localTab, setLocalTab] = useState<'web' | 'tui' | 'chat' | 'phone'>('web')
  const [phoneApproval, setPhoneApproval] = useState<'pending' | 'approved' | 'rejected'>('pending')

  return (
    <>
      <div className="demo-tabs" role="group" aria-label="Control surface views">
        <button
          className={localTab === 'web' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={localTab === 'web'}
          onClick={() => setLocalTab('web')}
        >{' '}Web app{' '}</button>
        <button
          className={localTab === 'tui' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={localTab === 'tui'}
          onClick={() => setLocalTab('tui')}
        >{' '}zerohead tui{' '}</button>
        <button
          className={localTab === 'chat' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={localTab === 'chat'}
          onClick={() => setLocalTab('chat')}
        >{' '}Standalone Chat{' '}</button>
        <button
          className={localTab === 'phone' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={localTab === 'phone'}
          onClick={() => setLocalTab('phone')}
        >{' '}Phone Connect{' '}</button>
      </div>
      {localTab === 'web' ? (
        <div className="demo-body">
          <div className="demo-web-bar">
            <code>127.0.0.1</code>
            <span className="demo-meta">Linux x86_64 · macOS Apple Silicon · Windows 10/11 x64</span>
          </div>
          <ul className="demo-adapter-map">
            <li>
              <span className="demo-strong">Mira</span>
              <span className="demo-meta">Engineering Lead</span>
              <code>Claude Code → Antigravity</code>
            </li>
            <li>
              <span className="demo-strong">Devon</span>
              <span className="demo-meta">Backend Dev</span>
              <code>Codex</code>
            </li>
            <li>
              <span className="demo-strong">Sora</span>
              <span className="demo-meta">Frontend &amp; Docs</span>
              <code>Antigravity</code>
            </li>
            <li>
              <span className="demo-strong">Nadia</span>
              <span className="demo-meta">Support &amp; Ops</span>
              <code>Pi</code>
            </li>
          </ul>
        </div>
      ) : localTab === 'tui' ? (
        <div className="demo-body">
          <div className="demo-tui">
            <div className="demo-tui-bar">[1] Inbox (2) [2] Tasks [3] Agents [4] Runs</div>
            <div className="demo-tui-row">
              <span className="needs-inline">Approval</span>
              <span>Nadia · Send reply to acme-ops@customer.example</span>
            </div>
            <div className="demo-tui-row">
              <span className="needs-inline">Decision</span>
              <span>Mira · Keep failed webhook payloads for 7 or 30 days?</span>
            </div>
            <div className="demo-tui-keys">[a] Approve [r] Reject</div>
            <div className="demo-tui-foot">
              <span className="status-dot status-dot-water status-dot-pulse" aria-hidden="true" />
              <span>Devon #49 zh/49-webhook-retries</span>
            </div>
          </div>
        </div>
      ) : localTab === 'chat' ? (
        <div className="demo-body">
          <p className="demo-meta demo-chat-meta">Direct 1-on-1 chat · Zero companies required · Optional read-only context: Fieldnotes</p>
          <div className="demo-chat-stack">
            <div className="demo-chat-user">
              <span className="demo-chat-who">You</span>
              <p>Summarize webhook retry progress since Monday</p>
            </div>
            <div className="demo-chat-reply">
              <span className="demo-chat-who">Standalone Chat</span>
              <p>
                {' '}Devon implemented exponential backoff on{' '}<code>zh/49-webhook-retries</code>{' '}(14 of 16 integration tests passing). Sora is drafting the retry-policy form and migration guide on{' '}<code>#50</code>, while Mira is waiting on your 7- vs 30-day payload retention call.{' '}
              </p>
            </div>
          </div>
        </div>
      ) : (
        <div className="demo-body">
          <div className="demo-phone">
            <div className="demo-phone-head">
              <code>connect.zerohead.app</code>
              <span>End-to-end encrypted · No open ports</span>
            </div>
            <div className="needs-card demo-phone-card">
              <span className={phoneApproval === 'pending' ? 'needs-tag' : 'resolved-tag'}>Approval</span>
              <p className="demo-strong">Send reply to acme-ops@customer.example via Gmail</p>
              <p className="demo-meta">Nadia · Task #51 · Connector: Gmail</p>
              {phoneApproval === 'pending' ? (
                <div className="needs-actions">
                  <button type="button" className="btn main small" onClick={() => setPhoneApproval('approved')}>Approve &amp; send</button>
                  <button type="button" className="btn small" onClick={() => setPhoneApproval('rejected')}>Reject</button>
                </div>
              ) : (
                <div className="demo-phone-done">
                  <p className="stage-resolved" role="status">{phoneApproval === 'approved' ? 'Approved from phone — sent via Gmail.' : 'Rejected from phone — Nadia stopped.'}</p>
                  <button type="button" className="stage-reset" onClick={() => setPhoneApproval('pending')}>Reset</button>
                </div>
              )}
            </div>
          </div>
        </div>
      )}
      <div className="adapter-strip">
        <ul className="adapter-chips" aria-label="Built-in agent adapters">
          {adapters.map(adapter => (
            <li key={adapter} className="adapter-chip">{adapter}</li>
          ))}
        </ul>
      </div>
    </>
  )
}

function IntegrationsDemo() {
  const [integrationsTab, setIntegrationsTab] = useState<'trigger' | 'routine' | 'bridge'>('trigger')

  return (
    <>
      <div className="demo-tabs" role="group" aria-label="Automation and messaging views">
        <button
          className={integrationsTab === 'trigger' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={integrationsTab === 'trigger'}
          onClick={() => setIntegrationsTab('trigger')}
        >{' '}Event Trigger{' '}</button>
        <button
          className={integrationsTab === 'routine' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={integrationsTab === 'routine'}
          onClick={() => setIntegrationsTab('routine')}
        >{' '}Scheduled Routine{' '}</button>
        <button
          className={integrationsTab === 'bridge' ? 'demo-tab demo-tab-active' : 'demo-tab'}
          type="button"
          aria-pressed={integrationsTab === 'bridge'}
          onClick={() => setIntegrationsTab('bridge')}
        >{' '}Chat Bridge{' '}</button>
      </div>
      {integrationsTab === 'trigger' ? (
        <div className="demo-body">
          <dl className="demo-pipeline">
            <div className="demo-pipe-row">
              <dt>Event</dt>
              <dd>GitHub Trigger · Issue #312 opened ("Duplicate invoice webhook on timeout")</dd>
            </div>
            <div className="demo-pipe-row">
              <dt>Policy</dt>
              <dd>
                {' '}Nadia ·{' '}<code>GITHUB_GET_ISSUE</code>: enabled ·{' '}<code>GMAIL_SEND_EMAIL</code>:{' '}<span className="needs-inline">ask owner</span>
              </dd>
            </div>
            <div className="demo-pipe-row">
              <dt>Outcome</dt>
              <dd>Opened Task #51, linked root cause to Devon's #49 branch, and paused customer reply for owner approval.</dd>
            </div>
          </dl>
        </div>
      ) : integrationsTab === 'routine' ? (
        <div className="demo-body">
          <dl className="demo-pipeline">
            <div className="demo-pipe-row">
              <dt>Schedule</dt>
              <dd>Weekdays 08:30 America/New_York · One run at a time · Notify only when needed</dd>
            </div>
            <div className="demo-pipe-row">
              <dt>Agent</dt>
              <dd>Nadia · Support &amp; Ops · Linear + Gmail connectors</dd>
            </div>
            <div className="demo-pipe-row">
              <dt>Outcome</dt>
              <dd>Triaged 6 overnight threads, closed 4 resolved items in Linear, and surfaced 1 billing question to Needs you.</dd>
            </div>
          </dl>
        </div>
      ) : (
        <div className="demo-body">
          <dl className="demo-pipeline">
            <div className="demo-pipe-row">
              <dt>Owner message</dt>
              <dd>
                <code>@Mira add 7-day payload retention to the v2.4 changelog</code>
              </dd>
            </div>
            <div className="demo-pipe-row">
              <dt>Outcome</dt>
              <dd>Created Task #52 for Mira; inline approval buttons sync in place when decided from web, TUI, or phone.</dd>
            </div>
          </dl>
          <p className="demo-privacy-note">{' '}Chat bridge messages pass through Telegram, Slack, or WhatsApp servers without E2E encryption; turn on Titles only to omit message bodies, or use zerohead Connect for end-to-end encryption.{' '}</p>
        </div>
      )}
    </>
  )
}

const demoByChapter = {
  teams: TeamsDemo,
  guardrails: GuardrailsDemo,
  local: LocalDemo,
  integrations: IntegrationsDemo,
}

export function HomeChapterDemo({ chapterId }: { chapterId: ChapterId }) {
  const Demo = demoByChapter[chapterId]
  return <div className="demo-panel"><Demo /></div>
}
