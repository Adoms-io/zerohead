<!-- A code block: plain text in the code colour, with a copy button. -->
<script setup lang="ts">
const props = defineProps<{ code?: string, language?: string, filename?: string, meta?: string }>()
const copied = ref(false)
let timer: ReturnType<typeof setTimeout> | undefined

async function copy() {
  await navigator.clipboard.writeText(props.code ?? '')
  copied.value = true
  clearTimeout(timer)
  timer = setTimeout(() => (copied.value = false), 2000)
}
</script>

<template>
  <div class="code-block">
    <pre><slot /></pre>
    <button class="copy" type="button" :aria-label="copied ? 'Copied' : 'Copy code'" @click="copy">
      <UIcon :name="copied ? 'i-lucide-check' : 'i-lucide-copy'" class="i" />
    </button>
    <span class="sr-only" aria-live="polite">{{ copied ? 'Copied' : '' }}</span>
  </div>
</template>
