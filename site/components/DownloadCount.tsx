'use client'

import { useDownloadStats } from '../hooks/useDownloadStats'
import { SiteLink } from './SiteLink'

export function DownloadCount() {
  const { stats } = useDownloadStats()
  const total = stats?.total ?? 0
  if (total <= 0) return null
  const count = new Intl.NumberFormat('en-US').format(total)
  return <> · <SiteLink className="prose-link" href="/stats">{count} {total === 1 ? 'download' : 'downloads'}</SiteLink></>
}
