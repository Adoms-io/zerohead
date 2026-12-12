<script setup lang="ts">
import type { ContentNavigationItem } from '@nuxt/content'

const route = useRoute()
const { repoUrl } = useRuntimeConfig().public
const groups = inject<Ref<ContentNavigationItem[]>>('docs-groups', ref([]))

const { data: page } = await useAsyncData(`docs:${route.path}`, () => queryCollection('docs').path(route.path).first())
if (!page.value) throw createError({ statusCode: 404, statusMessage: 'Page not found', fatal: true })

// While the source is not public, every docs page says so at the top (content/source/private.yml).
const { data: words } = await useAsyncData('source', () => queryCollection('source').first())
const notice = computed(() => words.value?.docsNotice ?? '')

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
