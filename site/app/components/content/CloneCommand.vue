<!-- `::clone-command` in a docs page: where to clone from, once the repository is public
     (NUXT_PUBLIC_REPO_URL). Renders nothing while the address is empty. -->
<script setup lang="ts">
const { repoUrl } = useRuntimeConfig().public
const code = computed(() => {
  if (!repoUrl) return ''
  const url = repoUrl.replace(/\/$/, '')
  const folder = url.split('/').pop()!.replace(/\.git$/, '')
  return `git clone ${url}.git\ncd ${folder}`
})
</script>

<template>
  <ProsePre v-if="code" :code="code" language="sh"><code>{{ code }}</code></ProsePre>
</template>
