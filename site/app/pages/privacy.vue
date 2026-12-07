<script setup lang="ts">
const { data: page } = await useAsyncData('privacy', () => queryCollection('privacy').first())
if (!page.value) throw createError({ statusCode: 404, statusMessage: 'Page not found', fatal: true })

useSeoMeta({
  title: () => `${page.value!.title} · zerohead`,
  ogTitle: () => `${page.value!.title} · zerohead`,
  description: () => page.value!.description,
  ogDescription: () => page.value!.description
})
</script>

<template>
  <main v-if="page" id="main" class="inner article legal">
    <h1>{{ page.title }}</h1>
    <p v-if="page.description" class="lede">{{ page.description }}</p>
    <ContentRenderer :value="page" class="prose" />
  </main>
</template>
