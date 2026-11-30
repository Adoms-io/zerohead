<script setup lang="ts">
import type { ContentNavigationItem } from '@nuxt/content'

defineProps<{ groups: ContentNavigationItem[] }>()
const { repoUrl } = useRuntimeConfig().public
const route = useRoute()
const { open: searchOpen } = useContentSearch()
const menuOpen = ref(false)

watch(() => route.path, () => (menuOpen.value = false))

function openSearch() {
  menuOpen.value = false
  searchOpen.value = true
}
function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape') menuOpen.value = false
}
onMounted(() => window.addEventListener('keydown', onKey))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))
</script>

<template>
  <header class="bar">
    <div class="inner">
      <NuxtLink class="brand" to="/"><SiteMark />zerohead</NuxtLink>
      <nav class="links" aria-label="Site">
        <NuxtLink to="/docs/get-started/quickstart" :aria-current="route.path.startsWith('/docs') ? 'page' : undefined">Docs</NuxtLink>
        <a v-if="repoUrl" :href="repoUrl">GitHub</a>
      </nav>
      <div class="bar-end">
        <button class="search" type="button" @click="openSearch">
          <UIcon name="i-lucide-search" class="i" />Search the docs<kbd>Ctrl K</kbd>
        </button>
        <NuxtLink class="btn main small" to="/docs/get-started/quickstart">Get started</NuxtLink>
        <button
          class="menu-btn"
          type="button"
          :aria-label="menuOpen ? 'Close menu' : 'Menu'"
          :aria-expanded="menuOpen"
          aria-controls="site-menu"
          @click="menuOpen = !menuOpen"
        >
          <UIcon :name="menuOpen ? 'i-lucide-x' : 'i-lucide-menu'" class="i" />
        </button>
      </div>
    </div>
  </header>
  <div v-if="menuOpen" id="site-menu" class="sheet">
    <div class="inner">
      <button class="row-link" type="button" @click="openSearch">Search the docs</button>
      <NuxtLink to="/docs/get-started/quickstart">Get started</NuxtLink>
      <a v-if="repoUrl" :href="repoUrl">GitHub</a>
      <DocsTree :groups="groups" />
    </div>
  </div>
</template>
