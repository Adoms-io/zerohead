<script setup lang="ts">
import type { ContentNavigationItem } from '@nuxt/content'

const { siteUrl, repoUrl } = useRuntimeConfig().public
const site = siteUrl.replace(/\/$/, '')
const route = useRoute()

useHead(() => ({
  link: [{ rel: 'canonical', href: site + route.path }]
}))
useSeoMeta({
  ogSiteName: 'zerohead',
  ogType: 'website',
  ogUrl: () => site + route.path,
  ogImage: `${site}/og.png`,
  ogImageWidth: 1200,
  ogImageHeight: 630,
  ogImageAlt: 'zerohead: run a company of AI agents on your own computer.',
  twitterCard: 'summary_large_image'
})

// The docs tree, from the folders under content/docs.
const { data: navigation } = await useAsyncData('navigation', () => queryCollectionNavigation('docs'))
const groups = computed<ContentNavigationItem[]>(() => navigation.value?.[0]?.children ?? [])
provide('docs-groups', groups)

// The search data is a static file (server/routes/search.json.ts), fetched the first time search opens.
const { open: searchOpen } = useContentSearch()
const files = ref<unknown[]>()
watch(searchOpen, async (open) => {
  if (open && !files.value) files.value = await $fetch<unknown[]>('/search.json')
})
</script>

<template>
  <UApp>
    <a class="skip" href="#main">Skip to content</a>
    <div class="site">
      <SiteBar :groups="groups" />
      <NuxtPage />
      <footer class="foot">
        <div class="inner">
          <span class="brand">zerohead</span>
          <NuxtLink v-if="route.path !== '/'" to="/">Home</NuxtLink>
          <NuxtLink to="/docs/get-started/install">Docs</NuxtLink>
          <NuxtLink to="/use-cases">Use cases</NuxtLink>
          <NuxtLink to="/compare">Compare</NuxtLink>
          <NuxtLink to="/changelog">Changelog</NuxtLink>
          <NuxtLink to="/stats">Downloads</NuxtLink>
          <a v-if="repoUrl" :href="repoUrl">GitHub</a>
          <NuxtLink to="/privacy">Privacy</NuxtLink>
          <span>MIT license</span>
        </div>
      </footer>
    </div>
    <ClientOnly>
      <LazyUContentSearch
        :files="(files as any)"
        :navigation="groups"
        :color-mode="false"
        :fuse="{ resultLimit: 20 }"
        placeholder="Search the docs"
      />
    </ClientOnly>
  </UApp>
</template>
