<script setup lang="ts">
const { data: home } = await useAsyncData('home', () => queryCollection('home').first())
if (!home.value) throw createError({ statusCode: 500, statusMessage: 'content/home.yml is missing', fatal: true })

// The words that depend on whether the source is public (content/source/, one file per build).
const { data: words } = await useAsyncData('source', () => queryCollection('source').first())
if (!words.value) throw createError({ statusCode: 500, statusMessage: 'content/source/ is missing', fatal: true })
const description = computed(() => words.value!.description)
const status = computed(() => words.value!.status)

// The words that depend on whether the installer is out (content/install/, one file per build).
const { data: install } = await useAsyncData('install', () => queryCollection('install').first())
if (!install.value) throw createError({ statusCode: 500, statusMessage: 'content/install/ is missing', fatal: true })
const start = computed(() => install.value!.start)
// With a command to give (the installer is out), the commands are the hero's call to action and
// the install section at the end is not drawn; without one, the buttons and that section stay.
const commands = computed(() => start.value.commands ?? (start.value.code ? [{ label: '', code: start.value.code, note: undefined }] : []))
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

useSeoMeta({
  title: () => home.value!.title,
  ogTitle: () => home.value!.title,
  description: () => description.value,
  ogDescription: () => description.value
})

const config = useRuntimeConfig().public
const siteUrl = config.siteUrl.replace(/\/$/, '')
const repoUrl = config.repoUrl.replace(/\/$/, '')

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
    url: `${siteUrl}/`,
    downloadUrl: `${siteUrl}/docs/get-started/install`,
    ...(repoUrl
      ? {
          codeRepository: repoUrl,
          license: `${repoUrl}/blob/main/LICENSE`,
          programmingLanguage: ['Rust', 'TypeScript']
        }
      : {}),
    applicationCategory: 'DeveloperApplication',
    operatingSystem: 'Linux (x86_64), macOS (Apple Silicon), Windows 10/11 (x64)',
    description: 'Local control plane for running a company of AI agents on your own computer, with org trees, finite runs, git-backed company memory, monthly budgets, approvals, and optional encrypted remote access.',
    isAccessibleForFree: true,
    offers: {
      '@type': 'Offer',
      price: '0',
      priceCurrency: 'USD'
    },
    softwareRequirements: 'git (Git for Windows on Windows) and at least one supported agent CLI installed and signed in (Claude Code, Antigravity, Codex, OpenCode, Cursor, or Pi).',
    screenshot: `${siteUrl}/home-needs.png`,
    image: `${siteUrl}/og.png`,
    featureList: [
      'Local Rust server and web app with SQLite and git storage',
      'Org tree of AI agents with roles, managers, teams, and tasks',
      'Finite runs with live logs, plain-English summaries, and no automatic retry loops',
      'Git-backed Markdown company memory with commit history and undo',
      'Monthly spending budgets, subscription usage windows, and per-call tool approvals',
      'Built-in adapters for Claude Code, Antigravity, Codex, OpenCode, Cursor, Pi, scripts, and HTTP services',
      'Per-task Git worktrees and optional Docker or SSH project sandboxes',
      'Optional end-to-end encrypted remote access via zerohead Connect'
    ],
    publisher: { '@id': `${siteUrl}/#organization` }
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
      software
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
    <div class="runline" aria-hidden="true" />
    <main id="main" class="inner">
      <section class="hero">
        <h1>{{ home.headline }}</h1>
        <p class="lede">{{ home.lede }}</p>
        <div v-if="hasCommand" class="hero-install">
          <p v-if="lead!.label" class="code-label">{{ lead!.label }}</p>
          <pre class="code">{{ lead!.code }}</pre>
          <p v-if="lead!.note" class="agents-line">{{ lead!.note }}</p>
          <details v-if="others.length" class="other-systems">
            <summary><UIcon name="i-lucide-chevron-right" class="i" />{{ start.others ?? 'Other systems' }}</summary>
            <template v-for="command in others" :key="command.label">
              <p v-if="command.label" class="code-label">{{ command.label }}</p>
              <pre class="code">{{ command.code }}</pre>
              <p v-if="command.note" class="agents-line">{{ command.note }}</p>
            </template>
          </details>
          <p v-if="start.requires" class="status">
            {{ start.requires }}
            <NuxtLink class="prose-link" :to="start.link.to">{{ start.link.label }}</NuxtLink>.
          </p>
        </div>
        <div v-else class="acts">
          <NuxtLink class="btn main" :to="home.primary.to">{{ home.primary.label }}<UIcon name="i-lucide-arrow-right" class="i" /></NuxtLink>
          <NuxtLink class="btn" :to="home.secondary.to">{{ home.secondary.label }}</NuxtLink>
        </div>
        <p v-if="!hasCommand" class="status"><b>{{ status.lead }}</b> {{ status.text }} {{ install!.status }}</p>
      </section>

      <figure class="shot">
        <img :src="home.shot.src" :alt="home.shot.alt" width="1280" height="800">
        <figcaption>{{ home.shot.caption }}</figcaption>
      </figure>

      <section v-for="section in home.sections" :key="section.title" class="band">
        <h2>{{ section.title }}</h2>
        <p v-if="section.intro" class="intro">{{ section.intro }}</p>
        <dl class="rows">
          <div v-for="row in section.rows" :key="row.title" class="row">
            <dt>{{ row.title }}</dt>
            <dd>
              {{ row.text }}
              <p v-if="row.note" class="agents-line">{{ row.note }}</p>
            </dd>
          </div>
        </dl>
      </section>

      <section v-if="!hasCommand" class="band">
        <h2>{{ start.title }}</h2>
        <p class="more">{{ start.text }} <NuxtLink :to="start.link.to">{{ start.link.label }}</NuxtLink></p>
        <p v-if="start.note" class="more">{{ start.note }}</p>
      </section>
    </main>
  </div>
</template>
