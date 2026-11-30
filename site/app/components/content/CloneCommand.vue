<!-- `::clone-command` in a docs page: where to clone from, once the repository is public. The command
     comes from content/source/public.yml, which only a build with NUXT_PUBLIC_REPO_URL loads, so a
     private build renders nothing and ships no clone command. -->
<script setup lang="ts">
const { repoUrl } = useRuntimeConfig().public
const { data: words } = await useAsyncData('source', () => queryCollection('source').first())
const code = computed(() => {
  if (!repoUrl || !words.value?.clone) return ''
  const repo = repoUrl.replace(/\/$/, '')
  return words.value.clone.replaceAll('{repo}', repo).replaceAll('{folder}', repo.split('/').pop()!.replace(/\.git$/, ''))
})
</script>

<template>
  <ProsePre v-if="code" :code="code" language="sh"><code>{{ code }}</code></ProsePre>
</template>
