<script setup lang="ts">
defineProps<{ lost?: boolean }>()
</script>

<template>
  <main id="main" class="inner lost">
    <h1>{{ lost ? 'There is no page here.' : 'Something went wrong.' }}</h1>
    <p class="lede">{{ lost ? 'The address may be old, or mistyped.' : 'Try the page again in a moment.' }}</p>
    <div class="acts">
      <NuxtLink class="btn main" to="/docs/get-started/quickstart">Read the docs</NuxtLink>
      <NuxtLink class="btn" to="/">Home</NuxtLink>
    </div>
  </main>
</template>
