import type { Metadata } from 'next'
import { content, installPath, type Page } from './content/load'

export const statsDescription = 'Aggregate download counts for zerohead releases by platform, country, and version.'
export const imageAlt = 'zerohead: run a company of AI agents on your own computer.'

export function metadataFor(path: string, title: string, description: string): Metadata {
  return {
    title,
    description,
    alternates: { canonical: content().siteUrl + path },
  }
}

export function articleMetadata(page: Page) {
  return metadataFor(page.path, page.seo?.title ?? (page.path.startsWith('/docs/') ? page.title : `${page.title} · zerohead`), page.description)
}

type Crumb = [name: string, path: string]
type Entry = Record<string, unknown>

const graph = (...entries: Entry[]) => ({ '@context': 'https://schema.org', '@graph': entries })

function breadcrumbs(path: string, items: Crumb[]) {
  const { siteUrl } = content()
  return {
    '@type': 'BreadcrumbList',
    '@id': `${siteUrl}${path}#breadcrumb`,
    itemListElement: ([['Home', '/'], ...items] as Crumb[]).map(([name, url], index) => ({
      '@type': 'ListItem', position: index + 1, name, item: siteUrl + url,
    })),
  }
}

export function pageGraph(path: string, title: string, description: string, collection = false) {
  const { siteUrl } = content()
  const url = siteUrl + path
  return graph({
    '@type': collection ? 'CollectionPage' : 'WebPage',
    '@id': `${url}#${collection ? 'collection' : 'webpage'}`,
    name: title,
    description,
    url,
    inLanguage: 'en',
    isPartOf: { '@id': `${siteUrl}/#website` },
    about: { '@id': `${siteUrl}/#software` },
  }, breadcrumbs(path, [[title, path]]))
}

export function articleGraph(page: Page, parent?: Crumb, group?: string) {
  const { siteUrl } = content()
  const { path, title, description } = page
  const url = siteUrl + path
  const entries: Entry[] = [{
    '@type': path.startsWith('/docs/') ? 'TechArticle' : 'Article',
    '@id': `${url}#article`,
    headline: title,
    description,
    url,
    mainEntityOfPage: { '@type': 'WebPage', '@id': url },
    ...(group && { articleSection: group }),
    inLanguage: 'en',
    isPartOf: { '@id': `${siteUrl}/#website` },
    author: { '@id': `${siteUrl}/#organization` },
    publisher: { '@id': `${siteUrl}/#organization` },
    about: { '@id': `${siteUrl}/#software` },
  }, breadcrumbs(path, [...(parent ? [parent] : []), [title, path]])]
  if (path === installPath) {
    const howTo = installGraph(description)
    if (howTo) entries.push(howTo)
  }
  return graph(...entries)
}

function installGraph(description: string) {
  const { siteUrl, install: { start } } = content()
  const installCommands = start.commands?.length
    ? start.commands.map(c => `${c.label}: ${c.code}`)
    : start.code
      ? [start.code]
      : []
  if (!installCommands.length) return undefined
  return {
    '@type': 'HowTo',
    '@id': `${siteUrl}/docs/get-started/install#howto`,
    name: 'Install zerohead locally',
    description,
    totalTime: 'PT3M',
    tool: [
      {
        '@type': 'HowToTool',
        name: 'git (Git for Windows on Windows)'
      },
      {
        '@type': 'HowToTool',
        name: 'At least one supported agent CLI installed and signed in (Claude Code, Antigravity, Codex, OpenCode, Cursor, or Pi)'
      }
    ],
    step: [
      {
        '@type': 'HowToStep',
        position: 1,
        name: 'Verify system and prerequisites',
        text: 'Confirm your machine runs Linux (x86_64), Apple Silicon macOS (Intel Macs are not supported), or 64-bit Windows 10/11 (x64), with git installed and at least one supported agent CLI signed in.',
        url: `${siteUrl}/docs/get-started/install#what-it-needs`
      },
      {
        '@type': 'HowToStep',
        position: 2,
        name: 'Run the one-command installer',
        text: `Run the command for your operating system. ${installCommands.join(' ')} The installer verifies the SHA-256 checksum, installs zerohead for your user without sudo or administrator rights, and starts it as a background service.`,
        url: `${siteUrl}/docs/get-started/install#what-it-does`
      },
      {
        '@type': 'HowToStep',
        position: 3,
        name: 'Pair your browser',
        text: 'Open the one-time pairing link printed at http://localhost:4747 to pair your local browser, or run zerohead pair anytime for a fresh 10-minute code.',
        url: `${siteUrl}/docs/get-started/pair-a-browser`
      },
      {
        '@type': 'HowToStep',
        position: 4,
        name: 'Connect an agent tool and run your first task',
        text: 'Connect your signed-in agent CLI in Settings, create a company and agent, assign your first task, and set a monthly spending budget.',
        url: `${siteUrl}/docs/get-started/your-first-task`
      }
    ]
  }
}

export function faqItems() {
  const { home, source } = content()
  return [...home.faq.items, { question: home.faq.licenseQuestion, answer: source.faqLicense }]
}

export function homeGraph() {
  const { siteUrl, repoUrl, source, version: appVersion } = content()
  const organization: Record<string, unknown> = {
    '@type': 'Organization',
    '@id': `${siteUrl}/#organization`,
    name: 'zerohead',
    url: `${siteUrl}/`
  }
  if (repoUrl) organization.sameAs = [repoUrl]

  const software: Record<string, unknown> = {
    '@type': repoUrl ? ['SoftwareApplication', 'SoftwareSourceCode'] : 'SoftwareApplication',
    '@id': `${siteUrl}/#software`,
    name: 'zerohead',
    softwareVersion: appVersion,
    url: `${siteUrl}/`,
    downloadUrl: `${siteUrl}/docs/get-started/install`,
    releaseNotes: `${siteUrl}/changelog`,
    ...(repoUrl
      ? {
          codeRepository: repoUrl,
          license: `${repoUrl}/blob/main/LICENSE`,
          programmingLanguage: ['Rust', 'TypeScript']
        }
      : {}),
    applicationCategory: 'DeveloperApplication',
    operatingSystem: 'Linux (x86_64), macOS (Apple Silicon), Windows 10/11 (x64)',
    description: 'Local control plane for running a company of AI agents on your own computer, with org trees, finite runs, git-backed company memory and skills, monthly budgets, approvals, per-task Git worktrees, terminal UI, and optional encrypted remote access.',
    isAccessibleForFree: true,
    offers: {
      '@type': 'Offer',
      price: '0',
      priceCurrency: 'USD'
    },
    softwareRequirements: 'git (Git for Windows on Windows) and at least one supported agent CLI installed and signed in (Claude Code, Antigravity, Codex, OpenCode, Cursor, or Pi).',
    screenshot: [
      `${siteUrl}/home-needs.png`,
      `${siteUrl}/home-needs-light.png`
    ],
    image: `${siteUrl}/og.png`,
    featureList: [
      'Single local Rust server with embedded web app and keyboard-driven terminal UI (zerohead tui)',
      'Org tree of AI agents with roles, managers, nested teams, subtasks with transactional completion, blockers, and instant task dispatch',
      'Finite runs with plain-English summaries, raw logs, inline media attachments, and no automatic retry loops',
      'Git-backed Markdown company memory and Company Skills with commit history, undo, and run-feedback learning loop',
      'Decision-only owner Inbox with manager report_up escalation and automatic spend-anomaly alerts',
      'Fail-closed monthly dollar budgets, subscription usage windows, automatic fallback model chains, and per-call tool approvals',
      'Built-in adapters for Claude Code, Antigravity, Codex, OpenCode, Cursor, Pi, Process scripts, and HTTP services',
      'Scheduled Routines and Composio event Triggers with per-tool enable switches and per-call owner approvals',
      'Per-task Git worktrees with diff review, merge, and pull request actions, plus optional Docker or SSH project sandboxes',
      'Personal Assistants with private memory and Standalone Chat (/chat) with optional read-only company context',
      'Built-in starter templates and secret-stripped portable company export and paused-first import',
      'Optional end-to-end encrypted phone access via zerohead Connect and single-owner Telegram, Slack, or WhatsApp Chat bridge'
    ],
    publisher: { '@id': `${siteUrl}/#organization` }
  }

  const faqPage = {
    '@type': 'FAQPage',
    '@id': `${siteUrl}/#faq`,
    mainEntity: faqItems().map(item => ({
      '@type': 'Question',
      name: item.question,
      acceptedAnswer: {
        '@type': 'Answer',
        text: item.answer
      }
    }))
  }

  return {
    '@context': 'https://schema.org',
    '@graph': [
      {
        '@type': 'WebSite',
        '@id': `${siteUrl}/#website`,
        url: `${siteUrl}/`,
        name: 'zerohead',
        description: source.description,
        inLanguage: 'en',
        publisher: { '@id': `${siteUrl}/#organization` }
      },
      organization,
      software,
      faqPage
    ]
  }
}
