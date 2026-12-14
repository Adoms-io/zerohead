<script setup lang="ts">
const route = useRoute()

const { data: page } = await useAsyncData(`use-cases:${route.path}`, () => queryCollection('useCases').path(route.path).first())
if (!page.value) throw createError({ statusCode: 404, statusMessage: 'Page not found', fatal: true })

useSeoMeta({
  title: () => page.value!.seo?.title ?? `${page.value!.title} · zerohead`,
  ogTitle: () => page.value!.seo?.title ?? `${page.value!.title} · zerohead`,
  description: () => page.value!.description,
  ogDescription: () => page.value!.description
})

const siteUrl = useRuntimeConfig().public.siteUrl.replace(/\/$/, '')

const structuredData = computed(() => ({
  '@context': 'https://schema.org',
  '@graph': [
    {
      '@type': 'Article',
      '@id': `${siteUrl}${route.path}#article`,
      headline: page.value!.title,
      description: page.value!.description,
      url: `${siteUrl}${route.path}`,
      mainEntityOfPage: {
        '@type': 'WebPage',
        '@id': `${siteUrl}${route.path}`
      },
      inLanguage: 'en',
      author: { '@id': `${siteUrl}/#organization` },
      publisher: { '@id': `${siteUrl}/#organization` },
      isPartOf: { '@id': `${siteUrl}/#website` },
      about: { '@id': `${siteUrl}/#software` }
    },
    {
      '@type': 'BreadcrumbList',
      '@id': `${siteUrl}${route.path}#breadcrumb`,
      itemListElement: [
        { '@type': 'ListItem', position: 1, name: 'Home', item: `${siteUrl}/` },
        { '@type': 'ListItem', position: 2, name: 'Use cases', item: `${siteUrl}/use-cases` },
        { '@type': 'ListItem', position: 3, name: page.value!.title, item: `${siteUrl}${route.path}` }
      ]
    }
  ]
}))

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
  <main v-if="page" id="main" class="inner article legal">
    <p class="crumb"><NuxtLink class="crumb-link" to="/use-cases">Use cases</NuxtLink></p>
    <h1>{{ page.title }}</h1>
    <p v-if="page.description" class="lede">{{ page.description }}</p>
    <ContentRenderer :value="page" class="prose" />
  </main>
</template>
