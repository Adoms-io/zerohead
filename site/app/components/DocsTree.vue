<script setup lang="ts">
import type { ContentNavigationItem } from '@nuxt/content'

// The group titles are plain text, not headings: they come before the page's h1. Each group's
// list is named by its title. idPrefix keeps ids unique when the tree is on the page twice.
const props = defineProps<{ groups: ContentNavigationItem[], idPrefix?: string }>()
const route = useRoute()
const idOf = (path: string) => `${props.idPrefix ?? 'tree'}-${path.split('/').pop()}`
</script>

<template>
  <nav class="tree" aria-label="Docs">
    <template v-for="group in groups" :key="group.path">
      <p :id="idOf(group.path)" class="group">{{ group.title }}</p>
      <ul :aria-labelledby="idOf(group.path)">
        <li v-for="item in group.children" :key="item.path">
          <NuxtLink :to="item.path" :aria-current="route.path === item.path ? 'page' : undefined">{{ item.title }}</NuxtLink>
        </li>
      </ul>
    </template>
  </nav>
</template>
