<!-- The 404 page (built as 404.html, which the host serves for an unknown address) and any other error. -->
<script setup lang="ts">
import type { NuxtError } from '#app'

const props = defineProps<{ error: NuxtError }>()
const lost = computed(() => props.error.statusCode === 404)
useSeoMeta({ title: () => (lost.value ? 'Page not found · zerohead' : 'Something went wrong · zerohead'), robots: 'noindex' })
</script>

<template>
  <UApp>
    <div class="site">
      <header class="bar">
        <div class="inner">
          <NuxtLink class="brand" to="/"><SiteMark />zerohead</NuxtLink>
          <div class="bar-end"><SiteAppearance /></div>
        </div>
      </header>
      <NotFound :lost="lost" />
      <footer class="foot">
        <div class="inner">
          <span class="brand">zerohead</span>
          <NuxtLink to="/">Home</NuxtLink>
          <NuxtLink to="/docs/get-started/install">Docs</NuxtLink>
          <NuxtLink to="/privacy">Privacy</NuxtLink>
          <span>MIT license</span>
        </div>
      </footer>
    </div>
  </UApp>
</template>
