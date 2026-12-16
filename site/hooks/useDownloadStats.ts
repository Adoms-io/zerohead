'use client'

import { useEffect, useState } from 'react'

export interface StatsBreakdown {
  total: number
  installs: number
  updates: number
}

export interface DownloadStats extends StatsBreakdown {
  countries: number
  by_platform: (StatsBreakdown & { platform: string })[]
  by_country: (StatsBreakdown & { country: string })[]
  by_version: (StatsBreakdown & { version: string })[]
  daily: (StatsBreakdown & { day: string })[]
}

let shared: Promise<DownloadStats> | undefined

function fetchStats() {
  return shared ??= fetch('/api/stats', { headers: { accept: 'application/json' } })
    .then(async response => {
      if (!response.ok) throw new Error('Download statistics are unavailable')
      const stats = await response.json() as DownloadStats
      if (typeof stats?.total !== 'number') throw new Error('Invalid download statistics')
      return stats
    }).catch(error => {
      shared = undefined
      throw error
    })
}

export function useDownloadStats() {
  const [stats, setStats] = useState<DownloadStats>()
  const [loading, setLoading] = useState(false)
  const [failed, setFailed] = useState(false)

  useEffect(() => {
    let mounted = true
    setLoading(true)
    fetchStats().then(
      data => { if (mounted) { setStats(data); setLoading(false) } },
      () => { if (mounted) { setFailed(true); setLoading(false) } },
    )
    return () => { mounted = false }
  }, [])
  return { stats, loading, failed }
}
