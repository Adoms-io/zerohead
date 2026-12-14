<script setup lang="ts">
const { stats, loading, failed } = useDownloadStats()

const title = 'Downloads · zerohead'
const description = 'Aggregate download counts for zerohead releases by platform, country, and version.'

useSeoMeta({
  title,
  ogTitle: title,
  description,
  ogDescription: description
})

const siteUrl = useRuntimeConfig().public.siteUrl.replace(/\/$/, '')

const structuredData = computed(() => ({
  '@context': 'https://schema.org',
  '@graph': [
    {
      '@type': 'WebPage',
      '@id': `${siteUrl}/stats#webpage`,
      name: 'Downloads',
      description,
      url: `${siteUrl}/stats`,
      inLanguage: 'en',
      isPartOf: { '@id': `${siteUrl}/#website` },
      about: { '@id': `${siteUrl}/#software` }
    },
    {
      '@type': 'BreadcrumbList',
      '@id': `${siteUrl}/stats#breadcrumb`,
      itemListElement: [
        { '@type': 'ListItem', position: 1, name: 'Home', item: `${siteUrl}/` },
        { '@type': 'ListItem', position: 2, name: 'Downloads', item: `${siteUrl}/stats` }
      ]
    }
  ]
}))

useHead({
  script: [
    {
      type: 'application/ld+json',
      innerHTML: () => JSON.stringify(structuredData.value)
    }
  ]
})

const numberFmt = new Intl.NumberFormat('en-US')
const formatCount = (n: number) => numberFmt.format(n)

const PLATFORM_LABELS: Record<string, string> = {
  'linux-x86_64': 'Linux (x86_64)',
  'macos-aarch64': 'macOS (Apple Silicon)',
  'windows-x86_64': 'Windows (x64)'
}

function platformLabel(key: string): string {
  return PLATFORM_LABELS[key] ?? key
}

const regionNames = typeof Intl !== 'undefined' && 'DisplayNames' in Intl
  ? new Intl.DisplayNames(['en'], { type: 'region' })
  : null

function countryLabel(code: string): string {
  if (!code || code === 'XX') return 'Unknown'
  try {
    return regionNames?.of(code) ?? code
  } catch {
    return code
  }
}

function barWidth(value: number, max: number): number {
  if (max <= 0 || value <= 0) return 0
  return Math.max(4, Math.round((value / max) * 100))
}

const maxPlatform = computed(() => Math.max(1, ...(stats.value?.by_platform.map(r => r.total) ?? [1])))
const maxCountry = computed(() => Math.max(1, ...(stats.value?.by_country.map(r => r.total) ?? [1])))
const maxVersion = computed(() => Math.max(1, ...(stats.value?.by_version.map(r => r.total) ?? [1])))
const maxDaily = computed(() => Math.max(1, ...(stats.value?.daily.map(r => r.total) ?? [1])))

const dailyBars = computed(() => {
  const days = stats.value?.daily ?? []
  if (!days.length) return []
  const count = days.length
  const chartW = 600
  const chartH = 120
  const gap = 4
  const barW = Math.max(6, Math.floor((chartW - gap * (count - 1)) / count))
  const totalW = barW * count + gap * (count - 1)
  const startX = Math.max(0, Math.floor((chartW - totalW) / 2))
  return days.map((d, i) => {
    const h = Math.max(3, Math.round((d.total / maxDaily.value) * (chartH - 12)))
    return {
      ...d,
      x: startX + i * (barW + gap),
      y: chartH - h,
      width: barW,
      height: h
    }
  })
})
</script>

<template>
  <main id="main" class="inner article stats-page">
    <h1>Downloads</h1>
    <p class="lede">
      Aggregate release archive downloads served by <code>zerohead.app/download</code>. No cookies, no IP addresses, and no telemetry from zerohead itself.
    </p>

    <div v-if="loading && !stats" class="stats-empty" role="status">
      Loading download statistics…
    </div>

    <div v-else-if="failed && !stats" class="stats-empty" role="status">
      Download statistics are unavailable right now.
    </div>

    <template v-else-if="stats">
      <section class="stats-summary" aria-label="Totals">
        <div class="stats-card">
          <span class="stats-card-label">Total downloads</span>
          <strong class="stats-card-value">{{ formatCount(stats.total) }}</strong>
        </div>
        <div class="stats-card">
          <span class="stats-card-label">Fresh installs</span>
          <strong class="stats-card-value">{{ formatCount(stats.installs) }}</strong>
        </div>
        <div class="stats-card">
          <span class="stats-card-label">Auto-updates</span>
          <strong class="stats-card-value">{{ formatCount(stats.updates) }}</strong>
        </div>
        <div class="stats-card">
          <span class="stats-card-label">Countries</span>
          <strong class="stats-card-value">{{ formatCount(stats.countries) }}</strong>
        </div>
      </section>

      <section v-if="dailyBars.length" class="stats-section">
        <h2>Recent activity</h2>
        <p class="stats-note">Daily release downloads (last {{ dailyBars.length }} active days, UTC).</p>
        <div class="stats-chart-wrap">
          <svg
            class="stats-chart"
            viewBox="0 0 600 120"
            role="img"
            :aria-label="`Daily downloads chart across ${dailyBars.length} days, peaking at ${maxDaily} downloads in a day`"
          >
            <rect
              v-for="bar in dailyBars"
              :key="bar.day"
              class="stats-chart-bar"
              :x="bar.x"
              :y="bar.y"
              :width="bar.width"
              :height="bar.height"
              rx="2"
            >
              <title>{{ bar.day }}: {{ formatCount(bar.total) }} ({{ formatCount(bar.installs) }} installs, {{ formatCount(bar.updates) }} updates)</title>
            </rect>
          </svg>
          <div class="stats-chart-axis">
            <span>{{ dailyBars[0]!.day }}</span>
            <span>Peak: {{ formatCount(maxDaily) }}/day</span>
            <span>{{ dailyBars[dailyBars.length - 1]!.day }}</span>
          </div>
        </div>
      </section>

      <section class="stats-section">
        <h2>By platform</h2>
        <p v-if="!stats.by_platform.length" class="stats-note">No downloads recorded yet.</p>
        <ul v-else class="stats-list">
          <li v-for="row in stats.by_platform" :key="row.platform" class="stats-row">
            <div class="stats-row-head">
              <span class="stats-row-name">{{ platformLabel(row.platform) }}</span>
              <span class="stats-row-meta">
                <strong>{{ formatCount(row.total) }}</strong>
                <span class="stats-row-sub">({{ formatCount(row.installs) }} installs · {{ formatCount(row.updates) }} updates)</span>
              </span>
            </div>
            <svg class="stats-bar" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true">
              <rect class="stats-bar-track" x="0" y="0" width="100" height="6" />
              <rect class="stats-bar-fill" x="0" y="0" :width="barWidth(row.total, maxPlatform)" height="6" />
            </svg>
          </li>
        </ul>
      </section>

      <section class="stats-section">
        <h2>By country</h2>
        <p v-if="!stats.by_country.length" class="stats-note">No downloads recorded yet.</p>
        <ul v-else class="stats-list">
          <li v-for="row in stats.by_country" :key="row.country" class="stats-row">
            <div class="stats-row-head">
              <span class="stats-row-name">
                {{ countryLabel(row.country) }}
                <code class="stats-code">{{ row.country }}</code>
              </span>
              <span class="stats-row-meta">
                <strong>{{ formatCount(row.total) }}</strong>
                <span class="stats-row-sub">({{ formatCount(row.installs) }} installs · {{ formatCount(row.updates) }} updates)</span>
              </span>
            </div>
            <svg class="stats-bar" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true">
              <rect class="stats-bar-track" x="0" y="0" width="100" height="6" />
              <rect class="stats-bar-fill" x="0" y="0" :width="barWidth(row.total, maxCountry)" height="6" />
            </svg>
          </li>
        </ul>
      </section>

      <section class="stats-section">
        <h2>By release</h2>
        <p v-if="!stats.by_version.length" class="stats-note">No downloads recorded yet.</p>
        <ul v-else class="stats-list">
          <li v-for="row in stats.by_version" :key="row.version" class="stats-row">
            <div class="stats-row-head">
              <span class="stats-row-name"><code>v{{ row.version }}</code></span>
              <span class="stats-row-meta">
                <strong>{{ formatCount(row.total) }}</strong>
                <span class="stats-row-sub">({{ formatCount(row.installs) }} installs · {{ formatCount(row.updates) }} updates)</span>
              </span>
            </div>
            <svg class="stats-bar" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true">
              <rect class="stats-bar-track" x="0" y="0" width="100" height="6" />
              <rect class="stats-bar-fill" x="0" y="0" :width="barWidth(row.total, maxVersion)" height="6" />
            </svg>
          </li>
        </ul>
      </section>

      <section class="stats-section stats-foot">
        <h2>How these numbers work</h2>
        <p class="stats-note">
          Each completed download of a release archive (<code>.tar.gz</code> or <code>.zip</code>) increments an aggregate daily counter in Cloudflare D1 grouped by release version, platform, and the country code Cloudflare attaches to the request. Checksums, signatures, <code>HEAD</code> requests, and daily version checks are not counted. No IP addresses or identifiers are stored. Read the <NuxtLink class="prose-link" to="/privacy">privacy policy</NuxtLink>.
        </p>
      </section>
    </template>
  </main>
</template>
