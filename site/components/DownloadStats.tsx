'use client'

import type { ReactNode } from 'react'
import { useDownloadStats, type DownloadStats as Stats, type StatsBreakdown } from '../hooks/useDownloadStats'
import { SiteLink } from './SiteLink'

const numberFmt = new Intl.NumberFormat('en-US')
const formatCount = (value: number) => numberFmt.format(value)
const platformLabels: Record<string, string> = {
  'linux-x86_64': 'Linux (x86_64)',
  'macos-aarch64': 'macOS (Apple Silicon)',
  'windows-x86_64': 'Windows (x64)',
}
const regionNames = new Intl.DisplayNames(['en'], { type: 'region' })
function countryLabel(code: string) {
  if (!code || code === 'XX') return 'Unknown'
  try { return regionNames.of(code) ?? code } catch { return code }
}

function DailyChart({ days }: { days: Stats['daily'] }) {
  const count = days.length
  if (!count) return null
  const max = Math.max(1, ...days.map(day => day.total))
  const chartW = 600
  const chartH = 120
  const gap = 4
  const width = Math.max(6, Math.floor((chartW - gap * (count - 1)) / count))
  const start = Math.max(0, Math.floor((chartW - width * count - gap * (count - 1)) / 2))
  return <section className="stats-section">
    <h2>Recent activity</h2>
    <p className="stats-note">Daily release downloads (last {count} active days, UTC).</p>
    <div className="stats-chart-wrap">
      <svg className="stats-chart" viewBox="0 0 600 120" role="img"
        aria-label={`Daily downloads chart across ${count} days, peaking at ${max} downloads in a day`}>
        {days.map((day, index) => {
          const height = Math.max(3, Math.round((day.total / max) * (chartH - 12)))
          return <rect key={day.day} className="stats-chart-bar" x={start + index * (width + gap)}
            y={chartH - height} width={width} height={height} rx="2">
            <title>{`${day.day}: ${formatCount(day.total)} (${formatCount(day.installs)} installs, ${formatCount(day.updates)} updates)`}</title>
          </rect>
        })}
      </svg>
      <div className="stats-chart-axis">
        <span>{days[0].day}</span>
        <span>Peak: {formatCount(max)}/day</span>
        <span>{days.at(-1)!.day}</span>
      </div>
    </div>
  </section>
}

function Breakdown<T extends StatsBreakdown>({ title, rows, item }: {
  title: string; rows: T[]; item: (row: T) => [key: string, label: ReactNode]
}) {
  const max = Math.max(1, ...rows.map(row => row.total))
  return <section className="stats-section">
    <h2>{title}</h2>
    {rows.length === 0 ? <p className="stats-note">No downloads recorded yet.</p> : (
      <ul className="stats-list">
        {rows.map(row => {
          const [key, label] = item(row)
          const width = row.total <= 0 ? 0 : Math.max(4, Math.round(row.total / max * 100))
          return <li key={key} className="stats-row">
            <div className="stats-row-head">
              <span className="stats-row-name">{label}</span>
              <span className="stats-row-meta">
                <strong>{formatCount(row.total)}</strong>{' '}
                <span className="stats-row-sub">({formatCount(row.installs)} installs · {formatCount(row.updates)} updates)</span>
              </span>
            </div>
            <svg className="stats-bar" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true">
              <rect className="stats-bar-track" x="0" y="0" width="100" height="6" />
              <rect className="stats-bar-fill" x="0" y="0" width={width} height="6" />
            </svg>
          </li>
        })}
      </ul>
    )}
  </section>
}

export function DownloadStats() {
  const { stats, loading, failed } = useDownloadStats()
  if (!stats) {
    if (loading) return <div className="stats-empty" role="status">Loading download statistics…</div>
    if (failed) return <div className="stats-empty" role="status">Download statistics are unavailable right now.</div>
    return null
  }
  const totals: [string, number][] = [
    ['Total downloads', stats.total], ['Fresh installs', stats.installs],
    ['Auto-updates', stats.updates], ['Countries', stats.countries],
  ]
  return <>
    <section className="stats-summary" aria-label="Totals">
      {totals.map(([label, value]) => <div key={label} className="stats-card">
        <span className="stats-card-label">{label}</span>
        <strong className="stats-card-value">{formatCount(value)}</strong>
      </div>)}
    </section>
    <DailyChart days={stats.daily} />
    <Breakdown title="By platform" rows={stats.by_platform}
      item={row => [row.platform, platformLabels[row.platform] ?? row.platform]} />
    <Breakdown title="By country" rows={stats.by_country}
      item={row => [row.country, <>{countryLabel(row.country)} <code className="stats-code">{row.country}</code></>]} />
    <Breakdown title="By release" rows={stats.by_version}
      item={row => [row.version, <code>v{row.version}</code>]} />
    <section className="stats-section stats-foot">
      <h2>How these numbers work</h2>
      <p className="stats-note">
        Each completed download of a release archive (<code>.tar.gz</code> or <code>.zip</code>) increments an aggregate daily counter in Cloudflare D1 grouped by release version, platform, and the country code Cloudflare attaches to the request. Checksums, signatures, <code>HEAD</code> requests, and daily version checks are not counted. No IP addresses or identifiers are stored. Read the <SiteLink className="prose-link" href="/privacy">privacy policy</SiteLink>.
      </p>
    </section>
  </>
}
