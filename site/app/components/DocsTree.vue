<script setup lang="ts">
import type { ContentNavigationItem } from '@nuxt/content'

defineProps<{ groups: ContentNavigationItem[] }>()
const route = useRoute()
</script>

<template>
  <nav class="tree" aria-label="Docs">
    <template v-for="group in groups" :key="group.path">
      <h3>{{ group.title }}</h3>
      <NuxtLink
        v-for="item in group.children"
        :key="item.path"
        :to="item.path"
        :aria-current="route.path === item.path ? 'page' : undefined"
      >{{ item.title }}</NuxtLink>
    </template>
  </nav>
</template>
