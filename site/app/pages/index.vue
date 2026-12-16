<script setup lang="ts">
const adapters = [
  ['Claude Code', 'claude-code'], ['Codex', 'codex'], ['Antigravity', 'antigravity'],
  ['OpenCode', 'opencode'], ['Cursor', 'cursor'], ['Pi', 'pi']
] as const

interface InstallCommand {
  label: string
  code: string
  note?: string
  systems?: ('linux' | 'macos' | 'windows')[]
}

const { data: home } = await useAsyncData('home', () => queryCollection('home').first())
if (!home.value) throw createError({ statusCode: 500, statusMessage: 'content/home.yml is missing', fatal: true })

// The words that depend on whether the source is public (content/source/, one file per build).
const { data: words } = await useAsyncData('source', () => queryCollection('source').first())
if (!words.value) throw createError({ statusCode: 500, statusMessage: 'content/source/ is missing', fatal: true })
const description = computed(() => words.value!.description)
const status = computed(() => words.value!.status)
const trustSource = computed(() => words.value!.trustSource)

// The words that depend on whether the installer is out (content/install/, one file per build).
const { data: install } = await useAsyncData('install', () => queryCollection('install').first())
if (!install.value) throw createError({ statusCode: 500, statusMessage: 'content/install/ is missing', fatal: true })
const start = computed(() => install.value!.start)
const commands = computed<InstallCommand[]>(() =>
  start.value.commands ?? (start.value.code ? [{ label: '', code: start.value.code }] : [])
)
const hasCommand = computed(() => commands.value.length > 0)

// The command for this visitor's system leads; the rest wait in a fold. The built page leads with
// the first command (no script has run yet); after loading, the browser's system picks the lead.
const system = ref<'linux' | 'macos' | 'windows' | null>(null)
onMounted(() => {
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } }
  const name = `${nav.userAgentData?.platform ?? ''} ${navigator.userAgent}`.toLowerCase()
  if (/iphone|ipad|android/.test(name)) return
  if (/win/.test(name)) system.value = 'windows'
  else if (/mac/.test(name)) system.value = 'macos'
  else if (/linux|x11|cros/.test(name)) system.value = 'linux'
})
const leadIndex = computed(() => {
  const found = commands.value.findIndex(c => system.value && c.systems?.includes(system.value))
  return found < 0 ? 0 : found
})
const lead = computed(() => commands.value[leadIndex.value])
const others = computed(() => commands.value.filter((_, i) => i !== leadIndex.value))

const copiedCode = ref<string | null>(null)
const copiedLabel = ref('')
let copyTimer: ReturnType<typeof setTimeout> | undefined

function copyAriaLabel(command: InstallCommand, copied: boolean): string {
  if (command.systems?.includes('windows')) {
    return copied ? 'Copied Windows PowerShell install command' : 'Copy Windows PowerShell install command'
  }
  if (command.systems?.includes('linux') || command.systems?.includes('macos')) {
    return copied ? 'Copied Linux and macOS install command' : 'Copy Linux and macOS install command'
  }
  return copied ? 'Copied install command' : 'Copy install command'
}

async function copyCommand(code: string) {
  try {
    await navigator.clipboard.writeText(code)
    copiedCode.value = code
    copiedLabel.value = 'Install command copied to clipboard.'
    if (copyTimer) clearTimeout(copyTimer)
    copyTimer = setTimeout(() => {
      copiedCode.value = null
      copiedLabel.value = ''
    }, 2000)
  } catch {
    // Ignore clipboard errors in restricted browser contexts.
  }
}

const { stats: downloadStats } = useDownloadStats()
const downloadCountLabel = computed(() => {
  const total = downloadStats.value?.total ?? 0
  if (total <= 0) return ''
  return `${new Intl.NumberFormat('en-US').format(total)} ${total === 1 ? 'download' : 'downloads'}`
})

onBeforeUnmount(() => {
  if (copyTimer) clearTimeout(copyTimer)
})

const faqItems = computed(() => [
  ...home.value!.faq.items,
  {
    question: home.value!.faq.licenseQuestion,
    answer: words.value!.faqLicense
  }
])

useSeoMeta({
  title: () => home.value!.title,
  ogTitle: () => home.value!.title,
  description: () => description.value,
  ogDescription: () => description.value
})

const config = useRuntimeConfig().public
const siteUrl = config.siteUrl.replace(/\/$/, '')
const repoUrl = config.repoUrl.replace(/\/$/, '')
const appVersion = config.appVersion

const structuredData = computed(() => {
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
    mainEntity: faqItems.value.map(item => ({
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
        description: description.value,
        inLanguage: 'en',
        publisher: { '@id': `${siteUrl}/#organization` }
      },
      organization,
      software,
      faqPage
    ]
  }
})

useHead({
  script: [
    {
      type: 'application/ld+json',
      innerHTML: () => JSON.stringify(structuredData.value)
    }
  ]
})
</script>

<template>
  <div v-if="home">
    <main id="main">
      <section class="hero">
        <div class="inner">
          <NuxtLink class="edition" to="/changelog">
            {{ repoUrl ? 'Open source' : 'zerohead' }} · v{{ appVersion }}
          </NuxtLink>
          <h1>{{ home.headline }}</h1>
          <p class="lede">{{ home.lede }}</p>
          <div class="acts">
            <NuxtLink class="btn main" :to="home.primary.to">
              {{ hasCommand ? home.installGuide.label : home.primary.label }}
              <UIcon name="i-lucide-arrow-up-right" class="i" aria-hidden="true" />
            </NuxtLink>
            <a class="hero-action-link" :href="home.explore.to">
              {{ home.explore.label }} <UIcon name="i-lucide-arrow-down" class="i" aria-hidden="true" />
            </a>
          </div>
          <p v-if="!hasCommand" class="status"><b>{{ status.lead }}</b> {{ status.text }} {{ install!.status }}</p>
        </div>
      </section>
      <nav class="platforms" aria-label="Supported agents">
        <div class="inner">
          <span>Works with</span>
          <NuxtLink v-for="[name, slug] in adapters" :key="slug" :to="`/docs/agents/${slug}`">{{ name }}</NuxtLink>
        </div>
      </nav>
      <div class="inner">
        <section id="stage" class="stage-section" aria-label="Interactive Fieldnotes workspace">
          <h2>Where you come in</h2>
          <HomeWorkspaceStage />
          <p class="stage-caption">{{ home.stageCaption }}</p>
        </section>

        <section
          v-for="(chapter, idx) in home.chapters"
          :id="chapter.id"
          :key="chapter.id"
          class="chapter"
          :class="{ 'chapter-flip': idx % 2 === 1 }"
        >
          <div class="chapter-copy">
            <h2>{{ chapter.headline }}</h2>
            <p class="chapter-text">{{ chapter.copy }}</p>
            <p class="chapter-links">
              <NuxtLink v-for="link in chapter.links" :key="link.to" class="prose-link" :to="link.to">{{ link.label }}</NuxtLink>
            </p>
          </div>
          <div class="chapter-visual">
            <HomeChapterDemo :chapter-id="chapter.id" />
          </div>
        </section>

        <section id="faq" class="faq-section">
          <h2>{{ home.faq.title }}</h2>
          <div class="faq-list">
            <details v-for="item in faqItems" :key="item.question" class="faq-item">
              <summary>
                <span>{{ item.question }}</span>
                <UIcon name="i-lucide-chevron-down" class="i faq-chevron" aria-hidden="true" />
              </summary>
              <p class="faq-answer">{{ item.answer }}</p>
            </details>
          </div>
        </section>

        <section class="momentum-section" aria-label="Recent releases and guides">
          <p class="momentum-lead">
            Actively shipped — <b>v{{ appVersion }}</b> {{ home.momentum.summary }}
          </p>
          <div class="momentum-rails">
            <p class="momentum-rail">
              <NuxtLink class="prose-link" to="/changelog">Changelog (v{{ appVersion }})</NuxtLink>
              <template v-for="item in home.momentum.useCases" :key="item.to">
                · <NuxtLink class="prose-link" :to="item.to">{{ item.label }}</NuxtLink>
              </template>
            </p>
            <p class="momentum-rail">
              <template v-for="(item, idx) in home.momentum.comparisons" :key="item.to">
                <template v-if="idx > 0"> · </template><NuxtLink class="prose-link" :to="item.to">{{ item.label }}</NuxtLink>
              </template>
            </p>
          </div>
        </section>

        <section class="closing-section">
          <h2>{{ home.closing.headline }}</h2>
          <p class="closing-sub">{{ home.closing.subcopy }}</p>
          <template v-if="hasCommand">
            <div class="hero-install">
              <p v-if="lead!.label" class="code-label">{{ lead!.label }}</p>
              <div class="hero-code-block">
                <pre class="code">{{ lead!.code }}</pre>
                <button
                  class="hero-copy"
                  type="button"
                  :aria-label="copyAriaLabel(lead!, copiedCode === lead!.code)"
                  @click="copyCommand(lead!.code)"
                >
                  <UIcon :name="copiedCode === lead!.code ? 'i-lucide-check' : 'i-lucide-copy'" class="i" aria-hidden="true" />
                  <span>{{ copiedCode === lead!.code ? 'Copied' : 'Copy' }}</span>
                </button>
              </div>
              <p v-if="lead!.note" class="agents-line">{{ lead!.note }}</p>
              <details v-if="others.length" class="other-systems">
                <summary><UIcon name="i-lucide-chevron-right" class="i" aria-hidden="true" />{{ start.others ?? 'Other systems' }}</summary>
                <template v-for="command in others" :key="command.label">
                  <p v-if="command.label" class="code-label">{{ command.label }}</p>
                  <div class="hero-code-block">
                    <pre class="code">{{ command.code }}</pre>
                    <button
                      class="hero-copy"
                      type="button"
                      :aria-label="copyAriaLabel(command, copiedCode === command.code)"
                      @click="copyCommand(command.code)"
                    >
                      <UIcon :name="copiedCode === command.code ? 'i-lucide-check' : 'i-lucide-copy'" class="i" aria-hidden="true" />
                      <span>{{ copiedCode === command.code ? 'Copied' : 'Copy' }}</span>
                    </button>
                  </div>
                  <p v-if="command.note" class="agents-line">{{ command.note }}</p>
                </template>
              </details>
              <p class="status trust-strip">
                No <code>sudo</code> required — installs for your user.
                {{ trustSource }}<template v-if="repoUrl"> (<a class="prose-link" :href="repoUrl">source on GitHub</a>)</template><template v-if="!trustSource.endsWith('.')">.</template><template v-if="start.scripts?.length">
                  Inspect
                  <template v-for="(script, idx) in start.scripts" :key="script.href">
                    <template v-if="idx > 0"> or </template><a class="prose-link" :href="script.href">{{ script.label }}</a>
                  </template>
                  before running.
                </template><template v-if="downloadCountLabel">
                  · <NuxtLink class="prose-link" to="/stats">{{ downloadCountLabel }}</NuxtLink>
                </template>
              </p>
              <p v-if="start.requires" class="status trust-requires">
                {{ start.requires }}
              </p>
              <span class="sr-only" aria-live="polite">{{ copiedLabel }}</span>
            </div>
            <div class="acts closing-acts">
              <NuxtLink class="btn main" :to="home.closing.primary.to">
                {{ home.closing.primary.label }}<UIcon name="i-lucide-arrow-right" class="i" aria-hidden="true" />
              </NuxtLink>
              <NuxtLink class="btn" :to="home.closing.secondary.to">
                {{ home.closing.secondary.label }}
              </NuxtLink>
            </div>
          </template>
          <template v-else>
            <p class="more">{{ start.text }} <NuxtLink :to="start.link.to">{{ start.link.label }}</NuxtLink></p>
            <p v-if="start.note" class="more">{{ start.note }}</p>
          </template>
        </section>
      </div>
    </main>
  </div>
</template>
