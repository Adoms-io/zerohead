'use client'

import { Check, ChevronRight, Copy } from 'lucide-react'
import { Fragment, useEffect, useState } from 'react'
import { useClipboard } from '../hooks/useClipboard'
import type { Install, InstallCommand, InstallSystem } from '../lib/content/schema'
import { DownloadCount } from './DownloadCount'

function systemFromBrowser(): InstallSystem | null {
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } }
  const name = `${nav.userAgentData?.platform ?? ''} ${navigator.userAgent}`.toLowerCase()
  if (/iphone|ipad|android/.test(name)) return null
  if (/win/.test(name)) return 'windows'
  if (/mac/.test(name)) return 'macos'
  if (/linux|x11|cros/.test(name)) return 'linux'
  return null
}

function Command({ command, copied, copy }: {
  command: InstallCommand; copied: boolean; copy: (text: string) => Promise<void>
}) {
  const system = command.systems?.includes('windows') ? 'Windows PowerShell '
    : command.systems?.includes('linux') || command.systems?.includes('macos') ? 'Linux and macOS ' : ''
  const Icon = copied ? Check : Copy
  return <>
    {command.label && <p className="code-label">{command.label}</p>}
    <div className="hero-code-block">
      <pre className="code">{command.code}</pre>
      <button className="hero-copy" type="button"
        aria-label={`${copied ? 'Copied' : 'Copy'} ${system}install command`}
        onClick={() => void copy(command.code)}>
        <Icon className="i" aria-hidden="true" /><span>{copied ? 'Copied' : 'Copy'}</span>
      </button>
    </div>
    {command.note && <p className="agents-line">{command.note}</p>}
  </>
}

export function InstallCommands({ start, trustSource, repoUrl }: {
  start: Install['start']; trustSource: string; repoUrl: string
}) {
  const [system, setSystem] = useState<InstallSystem | null>(null)
  useEffect(() => setSystem(systemFromBrowser()), [])
  const { copied, copy } = useClipboard()
  const commands = start.commands ?? (start.code ? [{ label: '', code: start.code }] : [])
  const leadIndex = Math.max(0, commands.findIndex(command => system !== null && command.systems?.includes(system)))
  const lead = commands[leadIndex]
  const others = commands.filter((_, index) => index !== leadIndex)
  if (!lead) return null
  return <div className="hero-install">
    <Command command={lead} copied={copied === lead.code} copy={copy} />
    {others.length > 0 && <details className="other-systems">
      <summary><ChevronRight className="i" aria-hidden="true" />{start.others ?? 'Other systems'}</summary>
      {others.map(command => <Command key={command.label} command={command} copied={copied === command.code} copy={copy} />)}
    </details>}
    <p className="status trust-strip">
      No <code>sudo</code> required — installs for your user.{' '}
      {trustSource}{repoUrl && <> (<a className="prose-link" href={repoUrl}>source on GitHub</a>)</>}
      {!trustSource.endsWith('.') && '.'}
      {Boolean(start.scripts?.length) && <>
        {' '}Inspect{' '}
        {start.scripts!.map((script, index) => <Fragment key={script.href}>
          {index > 0 && ' or '}<a className="prose-link" href={script.href}>{script.label}</a>
        </Fragment>)}
        {' '}before running.
      </>}
      <DownloadCount />
    </p>
    {start.requires && <p className="status trust-requires">{start.requires}</p>}
    <span className="sr-only" aria-live="polite">{copied !== null ? 'Install command copied to clipboard.' : ''}</span>
  </div>
}
