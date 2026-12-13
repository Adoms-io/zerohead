<script setup lang="ts">
import type { ContentNavigationItem } from '@nuxt/content'

const route = useRoute()
const config = useRuntimeConfig().public
const siteUrl = config.siteUrl.replace(/\/$/, '')
const repoUrl = config.repoUrl
const groups = inject<Ref<ContentNavigationItem[]>>('docs-groups', ref([]))

const { data: page } = await useAsyncData(`docs:${route.path}`, () => queryCollection('docs').path(route.path).first())
if (!page.value) throw createError({ statusCode: 404, statusMessage: 'Page not found', fatal: true })

// While the source is not public, every docs page says so at the top (content/source/private.yml).
const { data: words } = await useAsyncData('source', () => queryCollection('source').first())
const notice = computed(() => words.value?.docsNotice ?? '')

// Install data for conditional HowTo JSON-LD on /docs/get-started/install (zero hardcoded script URLs).
const { data: install } = await useAsyncData('install', () => queryCollection('install').first())

const { data: surround } = await useAsyncData(`docs-surround:${route.path}`, () =>
  queryCollectionItemSurroundings('docs', route.path, { fields: ['title'] })
)

const group = computed(() => groups.value.find(g => g.children?.some(c => c.path === route.path)))
const toc = computed(() => page.value?.body?.toc?.links ?? [])
const editUrl = computed(() =>
  repoUrl && page.value ? `${repoUrl.replace(/\/$/, '')}/edit/main/site/content/${page.value.stem}.${page.value.extension}` : ''
)

useSeoMeta({
  title: () => page.value!.seo?.title ?? `${page.value!.title} · zerohead docs`,
  ogTitle: () => page.value!.seo?.title ?? `${page.value!.title} · zerohead docs`,
  description: () => page.value!.description,
  ogDescription: () => page.value!.description
})

const structuredData = computed(() => {
  const current = page.value!
  const isInstall = route.path === '/docs/get-started/install'

  const article: Record<string, unknown> = {
    '@type': 'TechArticle',
    '@id': `${siteUrl}${route.path}#article`,
    headline: current.title,
    description: current.description,
    url: `${siteUrl}${route.path}`,
    mainEntityOfPage: {
      '@type': 'WebPage',
      '@id': `${siteUrl}${route.path}`
    },
    ...(group.value ? { articleSection: group.value.title } : {}),
    inLanguage: 'en',
    isPartOf: { '@id': `${siteUrl}/#website` },
    author: { '@id': `${siteUrl}/#organization` },
    publisher: { '@id': `${siteUrl}/#organization` },
    about: { '@id': `${siteUrl}/#software` }
  }

  const breadcrumbItems = isInstall
    ? [
        { '@type': 'ListItem', position: 1, name: 'Home', item: `${siteUrl}/` },
        { '@type': 'ListItem', position: 2, name: current.title, item: `${siteUrl}/docs/get-started/install` }
      ]
    : [
        { '@type': 'ListItem', position: 1, name: 'Home', item: `${siteUrl}/` },
        { '@type': 'ListItem', position: 2, name: 'Docs', item: `${siteUrl}/docs/get-started/install` },
        { '@type': 'ListItem', position: 3, name: current.title, item: `${siteUrl}${route.path}` }
      ]

  const graph: Record<string, unknown>[] = [
    article,
    {
      '@type': 'BreadcrumbList',
      '@id': `${siteUrl}${route.path}#breadcrumb`,
      itemListElement: breadcrumbItems
    }
  ]

  if (isInstall && install.value) {
    const start = install.value.start
    const installCommands = start.commands?.length
      ? start.commands.map(c => `${c.label}: ${c.code}`)
      : start.code
        ? [start.code]
        : []
    if (installCommands.length > 0) {
      graph.push({
        '@type': 'HowTo',
        '@id': `${siteUrl}/docs/get-started/install#howto`,
        name: 'Install zerohead locally',
        description: current.description,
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
      })
    }
  }

  return {
    '@context': 'https://schema.org',
    '@graph': graph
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

// "On this page" marks the section being read.
const active = ref('')
let observer: IntersectionObserver | undefined
onMounted(() => {
  const headings = toc.value.map(l => document.getElementById(l.id)).filter((h): h is HTMLElement => !!h)
  active.value = headings[0]?.id ?? ''
  observer = new IntersectionObserver((entries) => {
    const seen = entries.filter(e => e.isIntersecting).map(e => e.target.id)
    if (seen.length) active.value = seen[0]!
  }, { rootMargin: '0px 0px -70% 0px' })
  headings.forEach(h => observer!.observe(h))
})
onBeforeUnmount(() => observer?.disconnect())
</script>

<template>
  <div v-if="page" class="inner docs">
    <div class="tree-wrap">
      <DocsTree :groups="groups" />
    </div>

    <main id="main" class="article">
      <p v-if="group" class="crumb">{{ group.title }}</p>
      <h1>{{ page.title }}</h1>
      <p v-if="page.description" class="lede">{{ page.description }}</p>
      <div v-if="notice" class="prose"><div class="note source-note">{{ notice }}</div></div>
      <ContentRenderer :value="page" class="prose" />

      <nav class="pager" aria-label="Pages">
        <NuxtLink v-if="surround?.[0]" class="prev" :to="surround[0].path">Previous<b>{{ surround[0].title }}</b></NuxtLink>
        <NuxtLink v-if="surround?.[1]" class="next" :to="surround[1].path">Next<b>{{ surround[1].title }}</b></NuxtLink>
      </nav>
      <p v-if="editUrl" class="edit"><a :href="editUrl">Edit this page</a></p>
    </main>

    <nav v-if="toc.length" class="toc" aria-label="On this page">
      <p>On this page</p>
      <a v-for="link in toc" :key="link.id" :href="`#${link.id}`" :aria-current="active === link.id ? 'true' : undefined">{{ link.text }}</a>
    </nav>
  </div>
</template>
