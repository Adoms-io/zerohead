<script setup lang="ts">
import type { ContentNavigationItem } from '@nuxt/content'

defineProps<{ groups: ContentNavigationItem[] }>()
const { repoUrl } = useRuntimeConfig().public
const route = useRoute()
const { open: searchOpen } = useContentSearch()
const menuOpen = ref(false)
const menuButton = useTemplateRef<HTMLButtonElement>('menuButton')
let searchFromMenu = false

watch(() => route.path, () => (menuOpen.value = false))

// Search opened from the phone menu: the row that opened it is gone, so focus returns to the menu button.
function openSearch(fromMenu = false) {
  searchFromMenu = fromMenu
  menuOpen.value = false
  searchOpen.value = true
}
watch(searchOpen, (open) => {
  if (!open && searchFromMenu) {
    searchFromMenu = false
    nextTick(() => menuButton.value?.focus())
  }
})
function onKey(e: KeyboardEvent) {
  if (e.key !== 'Escape' || !menuOpen.value || searchOpen.value) return
  const inside = document.getElementById('site-menu')?.contains(document.activeElement)
  menuOpen.value = false
  if (inside || document.activeElement === menuButton.value) nextTick(() => menuButton.value?.focus())
}
onMounted(() => window.addEventListener('keydown', onKey))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))
</script>

<template>
  <header class="bar">
    <div class="inner">
      <NuxtLink class="brand" to="/"><SiteMark />zerohead</NuxtLink>
      <nav class="links" aria-label="Site">
        <NuxtLink to="/docs/get-started/install" :aria-current="route.path.startsWith('/docs') ? 'page' : undefined">Docs</NuxtLink>
        <NuxtLink to="/use-cases" :aria-current="route.path.startsWith('/use-cases') ? 'page' : undefined">Use cases</NuxtLink>
        <NuxtLink to="/compare" :aria-current="route.path.startsWith('/compare') ? 'page' : undefined">Compare</NuxtLink>
        <NuxtLink to="/changelog" :aria-current="route.path === '/changelog' ? 'page' : undefined">Changelog</NuxtLink>
        <a v-if="repoUrl" :href="repoUrl">GitHub</a>
      </nav>
      <div class="bar-end">
        <SiteAppearance />
        <button class="search" type="button" aria-label="Search the docs" @click="openSearch()">
          <UIcon name="i-lucide-search" class="i" aria-hidden="true" /><span>Search</span><kbd>Ctrl K</kbd>
        </button>
        <NuxtLink class="btn main small" to="/docs/get-started/install">Get started</NuxtLink>
        <button
          ref="menuButton"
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
      <button class="row-link" type="button" @click="openSearch(true)">Search the docs</button>
      <NuxtLink to="/docs/get-started/install">Get started</NuxtLink>
      <NuxtLink to="/use-cases">Use cases</NuxtLink>
      <NuxtLink to="/compare">Compare</NuxtLink>
      <NuxtLink to="/changelog">Changelog</NuxtLink>
      <a v-if="repoUrl" :href="repoUrl">GitHub</a>
      <DocsTree :groups="groups" id-prefix="menu" />
    </div>
  </div>
</template>
