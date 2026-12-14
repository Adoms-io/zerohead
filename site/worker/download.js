// The website's only Worker code. It answers:
//   - https://zerohead.app/download/<key> from the R2 bucket zerohead-downloads (the DOWNLOADS
//     binding in wrangler.jsonc), where the release workflow puts zerohead's releases
//     (.github/workflows/release.yml):
//       releases/<version>/<file>   never changes, cached for a year
//       latest/<platform>           names the latest release, cached for 5 minutes (linux-x86_64,
//                                   macos-aarch64, windows-x86_64; the archive is a .zip on Windows)
//   - https://zerohead.app/api/stats from the D1 database zerohead-site-stats (STATS_DB),
//     returning aggregate download counts (no IPs, user IDs, or cookies).
//
// Only /download/* and /api/stats are routed to this Worker (assets.run_worker_first in
// wrangler.jsonc); anything else that reaches it is passed to the static files.
// Only GET and HEAD; a single range is honoured on /download/*.

const YEAR = 'public, max-age=31536000, immutable'
const SHORT = 'public, max-age=300'
const ARCHIVE_KEY = /^releases\/([^/]+)\/zerohead-\1-([a-z0-9_-]+)\.(?:tar\.gz|zip)$/

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url)
    if (url.pathname === '/api/stats') return handleStats(request, env)
    if (!url.pathname.startsWith('/download/')) return env.ASSETS.fetch(request)
    if (request.method !== 'GET' && request.method !== 'HEAD') {
      return text(405, 'Only GET and HEAD.\n', { allow: 'GET, HEAD' })
    }
    let key
    try {
      key = decodeURIComponent(url.pathname.slice('/download/'.length))
    } catch {
      return notFound()
    }
    if (!key || key.split('/').some(part => part === '' || part === '.' || part === '..')) return notFound()

    const ranged = request.method === 'GET' && request.headers.has('range')
    let object
    try {
      object = request.method === 'HEAD'
        ? await env.DOWNLOADS.head(key)
        : await env.DOWNLOADS.get(key, ranged ? { range: request.headers } : {})
    } catch {
      // A range R2 refuses; any other failure of the bucket is not the visitor's.
      if (ranged) return text(416, 'That range is not in the file.\n')
      return text(502, 'The downloads cannot be read right now. Try again later.\n')
    }
    if (!object) return notFound()

    const headers = new Headers({
      'content-type': contentType(key),
      'cache-control': key.startsWith('latest/') ? SHORT : YEAR,
      'accept-ranges': 'bytes',
      'x-content-type-options': 'nosniff',
      etag: object.httpEtag,
      'last-modified': object.uploaded.toUTCString()
    })
    let status = 200
    let length = object.size
    // R2 answers a range it cannot use (two ranges, past the end, another unit) with the whole
    // file: that is a plain 200.
    const [start, count] = ranged && object.range ? span(object.range, object.size) : [0, object.size]
    if (start !== 0 || count !== object.size) {
      status = 206
      length = count
      headers.set('content-range', `bytes ${start}-${start + count - 1}/${object.size}`)
    }
    headers.set('content-length', String(length))

    // Count full binary downloads (or a ranged request starting at byte 0), ignoring HEAD,
    // checksums, signatures, update checks, mid-file resume chunks, and CI/live probes.
    if (
      env.STATS_DB &&
      request.method === 'GET' &&
      (status === 200 || (status === 206 && start === 0)) &&
      !request.headers.has('x-zerohead-check')
    ) {
      const parsed = parseArchiveKey(key)
      if (parsed) {
        const entry = {
          day: new Date().toISOString().slice(0, 10),
          kind: classifyKind(request.headers.get('user-agent')),
          version: parsed.version,
          platform: parsed.platform,
          country: normalizeCountry(request.cf?.country)
        }
        const write = recordDownload(env.STATS_DB, entry).catch(() => {})
        if (ctx && typeof ctx.waitUntil === 'function') ctx.waitUntil(write)
      }
    }

    return new Response(request.method === 'HEAD' ? null : object.body, { status, headers })
  }
}

export function parseArchiveKey(key) {
  const m = ARCHIVE_KEY.exec(key)
  if (!m) return null
  return { version: m[1], platform: m[2] }
}

function classifyKind(userAgent) {
  return (userAgent || '').toLowerCase().startsWith('zerohead') ? 'update' : 'install'
}

function normalizeCountry(raw) {
  if (typeof raw !== 'string') return 'XX'
  const code = raw.trim().toUpperCase()
  return /^[A-Z]{2}$/.test(code) ? code : 'XX'
}

async function recordDownload(db, { day, kind, version, platform, country }) {
  await db
    .prepare(
      `INSERT INTO download_daily (day, kind, version, platform, country, count)
       VALUES (?1, ?2, ?3, ?4, ?5, 1)
       ON CONFLICT (day, kind, version, platform, country)
       DO UPDATE SET count = count + 1`
    )
    .bind(day, kind, version, platform, country)
    .run()
}

function emptyStats() {
  return {
    total: 0,
    installs: 0,
    updates: 0,
    countries: 0,
    by_platform: [],
    by_country: [],
    by_version: [],
    daily: []
  }
}

async function handleStats(request, env) {
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return text(405, 'Only GET and HEAD.\n', { allow: 'GET, HEAD' })
  }
  if (!env.STATS_DB) {
    return jsonResponse(emptyStats(), request.method === 'HEAD', 'no-store')
  }
  try {
    const [totalsRes, platformRes, countryRes, versionRes, dailyRes] = await env.STATS_DB.batch([
      env.STATS_DB.prepare(
        `SELECT kind, COALESCE(SUM(count), 0) AS total
         FROM download_daily
         GROUP BY kind`
      ),
      env.STATS_DB.prepare(
        `SELECT platform,
                COALESCE(SUM(count), 0) AS total,
                COALESCE(SUM(CASE WHEN kind = 'install' THEN count ELSE 0 END), 0) AS installs,
                COALESCE(SUM(CASE WHEN kind = 'update' THEN count ELSE 0 END), 0) AS updates
         FROM download_daily
         GROUP BY platform
         ORDER BY total DESC, platform ASC`
      ),
      env.STATS_DB.prepare(
        `SELECT country,
                COALESCE(SUM(count), 0) AS total,
                COALESCE(SUM(CASE WHEN kind = 'install' THEN count ELSE 0 END), 0) AS installs,
                COALESCE(SUM(CASE WHEN kind = 'update' THEN count ELSE 0 END), 0) AS updates
         FROM download_daily
         GROUP BY country
         ORDER BY total DESC, country ASC
         LIMIT 50`
      ),
      env.STATS_DB.prepare(
        `SELECT version,
                COALESCE(SUM(count), 0) AS total,
                COALESCE(SUM(CASE WHEN kind = 'install' THEN count ELSE 0 END), 0) AS installs,
                COALESCE(SUM(CASE WHEN kind = 'update' THEN count ELSE 0 END), 0) AS updates
         FROM download_daily
         GROUP BY version`
      ),
      env.STATS_DB.prepare(
        `SELECT day,
                COALESCE(SUM(count), 0) AS total,
                COALESCE(SUM(CASE WHEN kind = 'install' THEN count ELSE 0 END), 0) AS installs,
                COALESCE(SUM(CASE WHEN kind = 'update' THEN count ELSE 0 END), 0) AS updates
         FROM download_daily
         GROUP BY day
         ORDER BY day DESC
         LIMIT 30`
      )
    ])

    let installs = 0
    let updates = 0
    for (const row of totalsRes.results ?? []) {
      if (row.kind === 'install') installs = Number(row.total) || 0
      else if (row.kind === 'update') updates = Number(row.total) || 0
    }
    const by_platform = (platformRes.results ?? []).map(r => ({
      platform: String(r.platform),
      total: Number(r.total) || 0,
      installs: Number(r.installs) || 0,
      updates: Number(r.updates) || 0
    }))
    const by_country = (countryRes.results ?? []).map(r => ({
      country: String(r.country),
      total: Number(r.total) || 0,
      installs: Number(r.installs) || 0,
      updates: Number(r.updates) || 0
    }))
    const by_version = (versionRes.results ?? [])
      .map(r => ({
        version: String(r.version),
        total: Number(r.total) || 0,
        installs: Number(r.installs) || 0,
        updates: Number(r.updates) || 0
      }))
      .sort((a, b) => compareSemverDesc(a.version, b.version))
    const daily = (dailyRes.results ?? [])
      .map(r => ({
        day: String(r.day),
        total: Number(r.total) || 0,
        installs: Number(r.installs) || 0,
        updates: Number(r.updates) || 0
      }))
      .reverse()

    const knownCountries = by_country.filter(c => c.country !== 'XX').length
    return jsonResponse(
      {
        total: installs + updates,
        installs,
        updates,
        countries: knownCountries,
        by_platform,
        by_country,
        by_version,
        daily
      },
      request.method === 'HEAD',
      SHORT
    )
  } catch {
    // Unmigrated local database or transient D1 fault: return empty stats so the site never breaks.
    return jsonResponse(emptyStats(), request.method === 'HEAD', 'no-store')
  }
}

function compareSemverDesc(a, b) {
  const pa = a.split('.').map(n => Number.parseInt(n, 10))
  const pb = b.split('.').map(n => Number.parseInt(n, 10))
  const len = Math.max(pa.length, pb.length)
  for (let i = 0; i < len; i++) {
    const da = Number.isNaN(pa[i]) ? 0 : pa[i]
    const db = Number.isNaN(pb[i]) ? 0 : pb[i]
    if (da !== db) return db - da
  }
  return b.localeCompare(a)
}

function jsonResponse(payload, headOnly, cacheControl) {
  const body = JSON.stringify(payload)
  return new Response(headOnly ? null : body, {
    status: 200,
    headers: {
      'content-type': 'application/json; charset=utf-8',
      'cache-control': cacheControl,
      'x-content-type-options': 'nosniff'
    }
  })
}

// The first byte and the number of bytes of an R2 range.
function span(range, size) {
  if ('suffix' in range && range.suffix !== undefined) {
    const count = Math.min(range.suffix, size)
    return [size - count, count]
  }
  const start = range.offset ?? 0
  return [start, range.length ?? size - start]
}

function contentType(key) {
  if (key.endsWith('.tar.gz')) return 'application/gzip'
  if (key.endsWith('.zip')) return 'application/zip'
  if (key.endsWith('.json')) return 'application/json; charset=utf-8'
  if (key.endsWith('.sha256') || key.endsWith('.signed') || key.startsWith('latest/')) return 'text/plain; charset=utf-8'
  return 'application/octet-stream'
}

function notFound() {
  return text(404, 'There is no download here.\n')
}

function text(status, body, extra = {}) {
  return new Response(body, {
    status,
    headers: { 'content-type': 'text/plain; charset=utf-8', 'cache-control': 'no-store', ...extra }
  })
}
