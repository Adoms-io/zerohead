<script setup lang="ts">
import { revealAppearance } from '@zerohead/design/appearance'

function toggle(event: MouseEvent, key: 'design' | 'theme') {
  const root = document.documentElement
  const next = key === 'design'
    ? (root.dataset.design === 'alpine' ? 'classic' : 'alpine')
    : (getComputedStyle(root).colorScheme === 'light' ? 'dark' : 'light')

  revealAppearance(event.currentTarget as HTMLElement, () => {
    if (next === 'classic') delete root.dataset.design
    else root.dataset[key] = next
    try {
      if (next === 'classic') localStorage.removeItem('zerohead.design')
      else localStorage.setItem('zerohead.' + key, next)
    } catch {
      // The choice still applies to this visit without browser storage.
    }
  })
}
</script>

<template>
  <button type="button" class="appearance-toggle" title="Switch design" @click="toggle($event, 'design')">
    <UIcon name="i-lucide-mountain" class="i landscape" aria-hidden="true" />
    <span class="sr-only">Switch to </span><span class="to-alpine">Alpine</span><span class="to-classic">Classic</span>
  </button>
  <button type="button" class="appearance-toggle" title="Toggle light and dark" @click="toggle($event, 'theme')">
    <span class="to-light"><UIcon name="i-lucide-sun" class="i" aria-hidden="true" /><span class="sr-only">Use light theme</span></span>
    <span class="to-dark"><UIcon name="i-lucide-moon" class="i" aria-hidden="true" /><span class="sr-only">Use dark theme</span></span>
  </button>
</template>
