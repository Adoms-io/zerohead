export interface StatsBreakdown {
  total: number
  installs: number
  updates: number
}

export interface PlatformStat extends StatsBreakdown {
  platform: string
}

export interface CountryStat extends StatsBreakdown {
  country: string
}

export interface VersionStat extends StatsBreakdown {
  version: string
}

export interface DailyStat extends StatsBreakdown {
  day: string
}

export interface DownloadStats {
  total: number
  installs: number
  updates: number
  countries: number
  by_platform: PlatformStat[]
  by_country: CountryStat[]
  by_version: VersionStat[]
  daily: DailyStat[]
}

export function useDownloadStats() {
  const stats = useState<DownloadStats | null>('download-stats', () => null)
  const loading = ref(false)
  const failed = ref(false)

  async function load() {
    if (stats.value) return
    loading.value = true
    failed.value = false
    try {
      const res = await fetch('/api/stats', { headers: { accept: 'application/json' } })
      if (!res.ok) {
        failed.value = true
        return
      }
      const data = (await res.json()) as DownloadStats
      if (typeof data?.total === 'number') stats.value = data
      else failed.value = true
    } catch {
      failed.value = true
    } finally {
      loading.value = false
    }
  }

  onMounted(() => {
    void load()
  })

  return { stats, loading, failed }
}
