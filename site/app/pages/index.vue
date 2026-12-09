<script setup lang="ts">
const { data: home } = await useAsyncData('home', () => queryCollection('home').first())
if (!home.value) throw createError({ statusCode: 500, statusMessage: 'content/home.yml is missing', fatal: true })

// The words that depend on whether the source is public (content/source/, one file per build).
const { data: words } = await useAsyncData('source', () => queryCollection('source').first())
if (!words.value) throw createError({ statusCode: 500, statusMessage: 'content/source/ is missing', fatal: true })
const description = computed(() => words.value!.description)
const status = computed(() => words.value!.status)

// The words that depend on whether the installer is out (content/install/, one file per build).
const { data: install } = await useAsyncData('install', () => queryCollection('install').first())
if (!install.value) throw createError({ statusCode: 500, statusMessage: 'content/install/ is missing', fatal: true })
const start = computed(() => install.value!.start)
// With a command to give (the installer is out), the commands are the hero's call to action and
// the install section at the end is not drawn; without one, the buttons and that section stay.
const commands = computed(() => start.value.commands ?? (start.value.code ? [{ label: '', code: start.value.code }] : []))
const hasCommand = computed(() => commands.value.length > 0)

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
        <div v-if="hasCommand" class="hero-install">
          <template v-for="command in commands" :key="command.label">
            <p v-if="command.label" class="code-label">{{ command.label }}</p>
            <pre class="code">{{ command.code }}</pre>
          </template>
          <p class="more">{{ start.text }} <NuxtLink :to="start.link.to">{{ start.link.label }}</NuxtLink></p>
          <p v-if="start.note" class="more">{{ start.note }}</p>
          <p v-if="start.phone" class="more">{{ start.phone.text }} <a :href="start.phone.link.href">{{ start.phone.link.label }}</a></p>
        </div>
        <div v-else class="acts">
          <NuxtLink class="btn main" :to="home.primary.to">{{ home.primary.label }}<UIcon name="i-lucide-arrow-right" class="i" /></NuxtLink>
          <NuxtLink class="btn" :to="home.secondary.to">{{ home.secondary.label }}</NuxtLink>
        </div>
        <p class="status"><b>{{ status.lead }}</b> {{ status.text }} {{ install!.status }}</p>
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

      <section v-if="!hasCommand" class="band">
        <h2>{{ start.title }}</h2>
        <p class="more">{{ start.text }} <NuxtLink :to="start.link.to">{{ start.link.label }}</NuxtLink></p>
        <p v-if="start.note" class="more">{{ start.note }}</p>
      </section>
    </main>
  </div>
</template>
