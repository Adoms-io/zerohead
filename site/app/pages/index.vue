<script setup lang="ts">
const { data: home } = await useAsyncData('home', () => queryCollection('home').first())
if (!home.value) throw createError({ statusCode: 500, statusMessage: 'content/home.yml is missing', fatal: true })

const lines = computed(() => home.value!.start.code.split('\n'))

// The words that depend on whether the source is public (content/source/, one file per build).
const { data: words } = await useAsyncData('source', () => queryCollection('source').first())
if (!words.value) throw createError({ statusCode: 500, statusMessage: 'content/source/ is missing', fatal: true })
const description = computed(() => words.value!.description)
const status = computed(() => words.value!.status)

useSeoMeta({
  title: () => home.value!.title,
  ogTitle: () => home.value!.title,
  description: () => description.value,
  ogDescription: () => description.value
})
</script>

<template>
  <div v-if="home">
    <div class="runline" aria-hidden="true" />
    <main id="main" class="inner">
      <section class="hero">
        <h1>{{ home.headline }}</h1>
        <p class="lede">{{ home.lede }}</p>
        <div class="acts">
          <NuxtLink class="btn main" :to="home.primary.to">{{ home.primary.label }}<UIcon name="i-lucide-arrow-right" class="i" /></NuxtLink>
          <NuxtLink class="btn" :to="home.secondary.to">{{ home.secondary.label }}</NuxtLink>
        </div>
        <p class="status"><b>{{ status.lead }}</b> {{ status.text }}</p>
      </section>

      <figure class="shot">
        <img :src="home.shot.src" :alt="home.shot.alt" width="1280" height="800">
        <figcaption>{{ home.shot.caption }}</figcaption>
      </figure>

      <section v-for="section in home.sections" :key="section.title" class="band">
        <h2>{{ section.title }}</h2>
        <p v-if="section.intro" class="intro">{{ section.intro }}</p>
        <dl class="rows">
          <div v-for="row in section.rows" :key="row.title" class="row">
            <dt>{{ row.title }}</dt>
            <dd>
              {{ row.text }}
              <p v-if="row.note" class="agents-line">{{ row.note }}</p>
            </dd>
          </div>
        </dl>
      </section>

      <section class="band">
        <h2>{{ home.start.title }}</h2>
        <p v-if="words?.start" class="intro">{{ words.start }}</p>
        <pre class="code"><template v-for="(line, i) in lines" :key="i"><span v-if="line.startsWith('#')" class="dim">{{ line }}</span><template v-else>{{ line }}</template>{{ i < lines.length - 1 ? '\n' : '' }}</template></pre>
        <p class="more">{{ home.start.text }} <NuxtLink :to="home.start.link.to">{{ home.start.link.label }}</NuxtLink></p>
      </section>
    </main>
  </div>
</template>
