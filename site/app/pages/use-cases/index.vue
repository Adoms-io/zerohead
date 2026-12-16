<script setup lang="ts">
const { data: page } = await useAsyncData('use-cases-index', () => queryCollection('useCases').path('/use-cases').first())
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
      '@type': 'CollectionPage',
      '@id': `${siteUrl}/use-cases#collection`,
      name: page.value!.title,
      description: page.value!.description,
      url: `${siteUrl}/use-cases`,
      inLanguage: 'en',
      isPartOf: { '@id': `${siteUrl}/#website` },
      about: { '@id': `${siteUrl}/#software` }
    },
    {
      '@type': 'BreadcrumbList',
      '@id': `${siteUrl}/use-cases#breadcrumb`,
      itemListElement: [
        { '@type': 'ListItem', position: 1, name: 'Home', item: `${siteUrl}/` },
        { '@type': 'ListItem', position: 2, name: page.value!.title, item: `${siteUrl}/use-cases` }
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
  <main v-if="page" id="main" class="inner article legal guide-index">
    <h1>{{ page.title }}</h1>
    <p v-if="page.description" class="lede">{{ page.description }}</p>
    <ContentRenderer :value="page" class="prose" />
  </main>
</template>
