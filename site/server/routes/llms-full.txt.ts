import { existsSync } from 'node:fs'
import { readdir, readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { queryCollection } from '@nuxt/content/nitro'

interface ParsedMarkdown {
  title: string
  description: string
  path?: string
  body: string
}

function resolveContentDir(): string {
  const direct = join(process.cwd(), 'content')
  if (existsSync(direct)) return direct
  const nested = join(process.cwd(), 'site', 'content')
  if (existsSync(nested)) return nested
  throw new Error('Could not locate site/content directory')
}

function unquote(value: string): string {
  const trimmed = value.trim()
  if ((trimmed.startsWith('"') && trimmed.endsWith('"')) || (trimmed.startsWith('\'') && trimmed.endsWith('\''))) {
    return trimmed.slice(1, -1).replace(/\\"/g, '"').replace(/''/g, '\'')
  }
  return trimmed
}

function parseMarkdown(raw: string): ParsedMarkdown {
  const normalized = raw.replace(/\r\n/g, '\n')
  const match = normalized.match(/^---\n([\s\S]*?)\n---\n?([\s\S]*)$/)
  if (!match) {
    return { title: '', description: '', body: normalized.trim() }
  }
  const frontmatter = match[1] ?? ''
  const body = (match[2] ?? '').trim()
  const titleMatch = frontmatter.match(/^title:\s*(.+)$/m)
  const descMatch = frontmatter.match(/^description:\s*(.+)$/m)
  const pathMatch = frontmatter.match(/^path:\s*(.+)$/m)
  return {
    title: titleMatch ? unquote(titleMatch[1]!) : '',
    description: descMatch ? unquote(descMatch[1]!) : '',
    path: pathMatch ? unquote(pathMatch[1]!) : undefined,
    body
  }
}

function cleanMdc(body: string, cloneSnippet: string): string {
  let text = body
  // Replace ::clone-command\n:: dynamically when cloneSnippet is available, else strip it.
  text = text.replace(/^::clone-command\s*\n::\s*$/gm, () => {
    if (!cloneSnippet) return ''
    return `\`\`\`sh\n${cloneSnippet}\n\`\`\``
  })
  // Convert ::note\n...\n:: blocks into standard Markdown blockquotes.
  text = text.replace(/^::note\s*\n([\s\S]*?)\n::\s*$/gm, (_, inner: string) => {
    const lines = inner.trim().split('\n')
    return lines.map((line, i) => (i === 0 ? `> Note: ${line}` : line ? `> ${line}` : '>')).join('\n')
  })
  // Strip any remaining empty MDC wrappers.
  text = text.replace(/^::[a-z0-9-]+\s*\n::\s*$/gm, '')
  return text.replace(/\n{3,}/g, '\n\n').trim()
}

function numericOrder(name: string): number {
  const m = name.match(/^(\d+)\./)
  return m ? Number(m[1]) : Number.MAX_SAFE_INTEGER
}

function canonicalDocsPath(groupDir: string, fileName: string, explicitPath?: string): string {
  if (explicitPath) return explicitPath
  const group = groupDir.replace(/^\d+\./, '')
  const slug = fileName.replace(/\.md$/, '').replace(/^\d+\./, '')
  return `/docs/${group}/${slug}`
}

async function formatDocFile(
  contentDir: string,
  relPath: string,
  canonicalPath: string,
  site: string,
  cloneSnippet: string
): Promise<string> {
  const raw = await readFile(join(contentDir, relPath), 'utf8')
  const parsed = parseMarkdown(raw)
  const urlPath = parsed.path ?? canonicalPath
  const cleaned = cleanMdc(parsed.body, cloneSnippet)
  const metaLines = [
    '---',
    `### ${parsed.title}`,
    `Source: ${site}${urlPath}`
  ]
  if (parsed.description) metaLines.push(`Description: ${parsed.description}`)
  return `${metaLines.join('\n')}\n\n${cleaned}`
}

async function readSortedMarkdown(dirPath: string): Promise<string[]> {
  const entries = await readdir(dirPath, { withFileTypes: true })
  return entries
    .filter(e => e.isFile() && e.name.endsWith('.md'))
    .map(e => e.name)
    .sort((a, b) => numericOrder(a) - numericOrder(b) || a.localeCompare(b))
}

export default defineEventHandler(async (event) => {
  const config = useRuntimeConfig(event)
  const site = config.public.siteUrl.replace(/\/$/, '')
  const repo = config.public.repoUrl.replace(/\/$/, '')
  const appVersion = config.public.appVersion
  const installerReady = Boolean(config.installerReady)
  const macosWindowsReady = Boolean(config.macosWindowsReady)
  const installPage = String(config.installPage)
  const contentDir = resolveContentDir()

  const [installData, sourceData] = await Promise.all([
    queryCollection(event, 'install').first(),
    queryCollection(event, 'source').first()
  ])

  const cloneSnippet = repo && sourceData?.clone
    ? sourceData.clone
        .replaceAll('{repo}', repo)
        .replaceAll('{folder}', repo.split('/').pop()!.replace(/\.git$/, ''))
    : ''

  const headerLines = [
    '# zerohead — Complete Documentation & Reference',
    '',
    '> Local-first control plane for running a company of AI agents on your own computer.',
    '',
    `- Canonical site: ${site}`,
    `- Version: ${appVersion}`,
    '- License: MIT'
  ]
  if (repo) headerLines.push(`- Source repository: ${repo}`)
  headerLines.push(
    `- Concise index: ${site}/llms.txt`,
    `- Sitemap: ${site}/sitemap.xml`
  )

  const summarySection = [
    '## 1. Product Summary & Verified Constraints',
    '',
    'zerohead is a single Rust server with an embedded web app and keyboard-driven terminal UI (`zerohead tui`) that runs locally on your own computer. Agents work as employees in an org tree with roles, managers, nested teams, and instructions. They pick up tasks in finite runs that never retry by themselves, share git-backed Markdown company memory and Company Skills, surface only decisions and reviews in a calm Inbox, and stay inside the budgets, usage windows, fallback chains, and approval gates you set.',
    '',
    `- **Current release:** \`v${appVersion}\` (MIT license).`,
    '- **Supported systems:** Linux (`x86_64`), macOS on Apple Silicon (Intel Macs are not supported), and 64-bit Windows 10/11 (`x64`).',
    '- **Prerequisites:** `git` (Git for Windows on Windows) and at least one supported agent CLI installed and signed in.',
    '- **Agent adapters:** Claude Code and Antigravity (`agy`) are the most actively tested. Codex, OpenCode, Cursor (`cursor-agent`), and Pi are also built in (less tested), alongside Process scripts and HTTP services.',
    '- **Sandboxing:** zerohead adds no OS sandbox around agent processes by default (Claude Code has no built-in sandbox on Windows). Optional per-project Docker container and SSH sandboxes are supported, plus adapter-level sandbox flags where available (Codex, Antigravity).',
    '- **Spend-safety invariants:** Nothing retries automatically; failed runs stay failed until you decide. Monthly dollar budgets and subscription windows are checked fail-closed before every run. Usage with an unknown price is never counted as $0, and spend that cannot be recorded stops the company until acknowledged. Outside MCP and Composio connectors support per-tool enable/disable switches and per-call human approvals.',
    '- **Local storage & remote access:** Each company lives in its own SQLite file and git repository in your data folder. Optional end-to-end encrypted remote access is available via zerohead Connect (`https://connect.zerohead.app`). Optional Chat bridge (Telegram, Slack, WhatsApp) transmits messages through those third-party chat servers without end-to-end encryption (with a **Titles only** mode to omit body snippets).'
  ].join('\n')

  const installLines = ['## 2. Installation Overview', '']
  if (!installerReady) {
    installLines.push(`The installer is not yet enabled in this build. See ${site}/docs/get-started/install.`)
  } else {
    const start = installData?.start
    const activeCommands = start?.commands?.length
      ? start.commands
      : start?.code
        ? [{ label: 'Linux (x86_64)', code: start.code, note: undefined }]
        : []
    for (const cmd of activeCommands) {
      if (cmd.label) installLines.push(`- **${cmd.label}:** \`${cmd.code}\``)
      else installLines.push(`- \`${cmd.code}\``)
      if (cmd.note) installLines.push(`  - ${cmd.note}`)
    }
    const scripts = start?.scripts ?? []
    const allowedScripts = scripts.filter(s => macosWindowsReady || !s.href.endsWith('.ps1'))
    if (allowedScripts.length) {
      installLines.push(
        `- **Inspectable installer scripts:** ${allowedScripts.map(s => `${site}${s.href}`).join(', ')}`
      )
    }
    if (start?.requires) installLines.push(`- **Requirements:** ${start.requires}`)
    installLines.push(`- **Full guide:** ${site}/docs/get-started/install`)
  }

  // Section 3: Documentation in deterministic navigation order.
  const docsBlocks: string[] = ['## 3. Documentation']

  const getStartedFiles = [installPage, '2.pair-a-browser.md', '3.your-first-task.md']
  for (const file of getStartedFiles) {
    const canonical = file === installPage
      ? '/docs/get-started/install'
      : canonicalDocsPath('1.get-started', file)
    docsBlocks.push(await formatDocFile(contentDir, join('docs/1.get-started', file), canonical, site, cloneSnippet))
  }

  for (const groupDir of ['2.using-zerohead', '3.agents', '4.reference']) {
    const files = await readSortedMarkdown(join(contentDir, 'docs', groupDir))
    for (const file of files) {
      const canonical = canonicalDocsPath(groupDir, file)
      docsBlocks.push(await formatDocFile(contentDir, join('docs', groupDir, file), canonical, site, cloneSnippet))
    }
  }

  if (repo) {
    const contribFiles = await readSortedMarkdown(join(contentDir, 'docs', '5.contributing'))
    for (const file of contribFiles) {
      const canonical = canonicalDocsPath('5.contributing', file)
      docsBlocks.push(await formatDocFile(contentDir, join('docs', '5.contributing', file), canonical, site, cloneSnippet))
    }
  }

  // Section 4: Use Cases.
  const useCaseEntries: Array<[string, string]> = [
    ['use-cases/index.md', '/use-cases'],
    ['use-cases/solo-founders.md', '/use-cases/solo-founders'],
    ['use-cases/coding-teams-with-git-worktrees.md', '/use-cases/coding-teams-with-git-worktrees'],
    ['use-cases/phone-and-telegram-approvals.md', '/use-cases/phone-and-telegram-approvals'],
    ['use-cases/budget-safe-agent-runs.md', '/use-cases/budget-safe-agent-runs']
  ]
  const useCasesBlocks = ['## 4. Use Cases']
  for (const [rel, path] of useCaseEntries) {
    useCasesBlocks.push(await formatDocFile(contentDir, rel, path, site, cloneSnippet))
  }

  // Section 5: Architectural Comparisons.
  const compareEntries: Array<[string, string]> = [
    ['compare/index.md', '/compare'],
    ['compare/local-control-plane-vs-cloud-agent-platforms.md', '/compare/local-control-plane-vs-cloud-agent-platforms'],
    ['compare/zerohead-vs-terminal-tabs-and-cron-scripts.md', '/compare/zerohead-vs-terminal-tabs-and-cron-scripts']
  ]
  const compareBlocks = ['## 5. Architectural Comparisons']
  for (const [rel, path] of compareEntries) {
    compareBlocks.push(await formatDocFile(contentDir, rel, path, site, cloneSnippet))
  }

  // Section 6: Changelog.
  const changelogBlocks = [
    '## 6. Changelog',
    await formatDocFile(contentDir, 'changelog.md', '/changelog', site, cloneSnippet)
  ]

  // Section 7: Privacy Policy.
  const privacyBlocks = [
    '## 7. Privacy Policy',
    await formatDocFile(contentDir, 'privacy.md', '/privacy', site, cloneSnippet)
  ]

  setHeader(event, 'content-type', 'text/plain; charset=utf-8')
  return [
    headerLines.join('\n'),
    summarySection,
    installLines.join('\n'),
    docsBlocks.join('\n\n'),
    useCasesBlocks.join('\n\n'),
    compareBlocks.join('\n\n'),
    changelogBlocks.join('\n\n'),
    privacyBlocks.join('\n\n')
  ].join('\n\n') + '\n'
})
