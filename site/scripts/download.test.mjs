// The /download/* Worker (worker/download.js) against a stand-in for the R2 bucket, in Node:
//   node --test scripts/download.test.mjs
// `pnpm preview` runs the real Worker in wrangler's local runtime with its own local bucket
// (README.md, "Downloads").
import { test } from 'node:test'
import assert from 'node:assert/strict'
import worker from '../worker/download.js'

const files = {
  'latest/linux-x86_64': 'version=0.1.0\nfile=zerohead-0.1.0-linux-x86_64.tar.gz\nsha256=00\n',
  'releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz': '0123456789',
  'releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz.sha256': '00  zerohead-0.1.0-linux-x86_64.tar.gz\n',
  'releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz.signed': 'zerohead release\n',
  'releases/0.1.0/notes.json': '[{"version":"0.1.0","date":"2026-12-01","notes":"### Added\\n- Initial release."}]\n',
  'releases/0.1.0/notes.json.signed': 'zerohead release notes\n',
  'latest/macos-aarch64': 'version=0.1.0\nfile=zerohead-0.1.0-macos-aarch64.tar.gz\nsha256=00\n',
  'releases/0.1.0/zerohead-0.1.0-macos-aarch64.tar.gz': 'mac',
  'latest/windows-x86_64': 'version=0.1.0\nfile=zerohead-0.1.0-windows-x86_64.zip\nsha256=00\n',
  'releases/0.1.0/zerohead-0.1.0-windows-x86_64.zip': 'PK',
  'releases/0.1.0/zerohead-0.1.0-windows-x86_64.zip.sha256': '00  zerohead-0.1.0-windows-x86_64.zip\n',
  'releases/0.1.0/zerohead-0.1.0-windows-x86_64.zip.signed': 'zerohead release\n'
}

// The parts of R2's API the Worker uses: head(), and get() with a Range header. Like the local R2
// of wrangler dev, a range it cannot use (two ranges, past the end, another unit) comes back as the
// whole file. `broken` makes every call throw, as a fault of the bucket would.
const bucket = {
  calls: [],
  broken: false,
  async head(key) {
    this.calls.push(['head', key])
    if (this.broken) throw new Error('bucket fault')
    return key in files ? meta(key) : null
  },
  async get(key, options = {}) {
    this.calls.push(['get', key])
    if (this.broken) throw new Error('bucket fault')
    if (!(key in files)) return null
    const bytes = new TextEncoder().encode(files[key])
    const whole = { ...meta(key), range: { offset: 0, length: bytes.length }, body: new Response(bytes).body }
    const header = options.range?.get('range')
    if (!header) return { ...meta(key), body: new Response(bytes).body }
    const m = header.match(/^bytes=(\d*)-(\d*)$/)
    if (!m) return whole
    const [, a, b] = m
    const range = a === '' ? { suffix: Number(b) } : { offset: Number(a), length: (b === '' ? bytes.length - 1 : Number(b)) - Number(a) + 1 }
    if (range.offset >= bytes.length) return whole
    const start = range.suffix ? bytes.length - range.suffix : range.offset
    const end = range.suffix ? bytes.length : start + range.length
    return { ...meta(key), range, body: new Response(bytes.slice(start, end)).body }
  }
}
function meta(key) {
  return { size: new TextEncoder().encode(files[key]).length, httpEtag: '"e"', uploaded: new Date(0) }
}
const assets = { fetch: () => new Response('static file') }
const env = { DOWNLOADS: bucket, ASSETS: assets }
const get = (path, init) => worker.fetch(new Request(`https://zerohead.app${path}`, init), env)

test('a release file: its bytes, its type, its length, a long cache', async () => {
  const res = await get('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz')
  assert.equal(res.status, 200)
  assert.equal(res.headers.get('content-type'), 'application/gzip')
  assert.equal(res.headers.get('content-length'), '10')
  assert.equal(res.headers.get('cache-control'), 'public, max-age=31536000, immutable')
  assert.equal(await res.text(), '0123456789')
  const sum = await get('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz.sha256')
  assert.equal(sum.headers.get('content-type'), 'text/plain; charset=utf-8')
  const signed = await get('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz.signed')
  assert.equal(signed.headers.get('content-type'), 'text/plain; charset=utf-8')
  const notes = await get('/download/releases/0.1.0/notes.json')
  assert.equal(notes.status, 200)
  assert.equal(notes.headers.get('content-type'), 'application/json; charset=utf-8')
  assert.equal(notes.headers.get('cache-control'), 'public, max-age=31536000, immutable')
  const notesSigned = await get('/download/releases/0.1.0/notes.json.signed')
  assert.equal(notesSigned.status, 200)
  assert.equal(notesSigned.headers.get('content-type'), 'text/plain; charset=utf-8')
  assert.equal(notesSigned.headers.get('cache-control'), 'public, max-age=31536000, immutable')
})

test('latest: plain text, a short cache', async () => {
  const res = await get('/download/latest/linux-x86_64')
  assert.equal(res.status, 200)
  assert.equal(res.headers.get('content-type'), 'text/plain; charset=utf-8')
  assert.equal(res.headers.get('cache-control'), 'public, max-age=300')
  assert.match(await res.text(), /^version=0\.1\.0$/m)
})

test('macOS and Windows: latest/ as text, the .tar.gz and the .zip as what they are', async () => {
  for (const platform of ['macos-aarch64', 'windows-x86_64']) {
    const res = await get(`/download/latest/${platform}`)
    assert.equal(res.status, 200)
    assert.equal(res.headers.get('content-type'), 'text/plain; charset=utf-8')
    assert.equal(res.headers.get('cache-control'), 'public, max-age=300')
  }
  const mac = await get('/download/releases/0.1.0/zerohead-0.1.0-macos-aarch64.tar.gz')
  assert.equal(mac.headers.get('content-type'), 'application/gzip')
  const zip = await get('/download/releases/0.1.0/zerohead-0.1.0-windows-x86_64.zip')
  assert.equal(zip.status, 200)
  assert.equal(zip.headers.get('content-type'), 'application/zip')
  assert.equal(zip.headers.get('cache-control'), 'public, max-age=31536000, immutable')
  assert.equal(await zip.text(), 'PK')
  for (const end of ['.sha256', '.signed']) {
    const res = await get(`/download/releases/0.1.0/zerohead-0.1.0-windows-x86_64.zip${end}`)
    assert.equal(res.headers.get('content-type'), 'text/plain; charset=utf-8')
  }
})

test('HEAD: the headers without a body', async () => {
  const res = await get('/download/latest/linux-x86_64', { method: 'HEAD' })
  assert.equal(res.status, 200)
  assert.equal(res.headers.get('content-length'), String(files['latest/linux-x86_64'].length))
  assert.equal(await res.text(), '')
})

test('a range: 206 with Content-Range', async () => {
  const path = '/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz'
  let res = await get(path, { headers: { range: 'bytes=2-5' } })
  assert.equal(res.status, 206)
  assert.equal(res.headers.get('content-range'), 'bytes 2-5/10')
  assert.equal(res.headers.get('content-length'), '4')
  assert.equal(await res.text(), '2345')
  res = await get(path, { headers: { range: 'bytes=-3' } })
  assert.equal(res.headers.get('content-range'), 'bytes 7-9/10')
  assert.equal(await res.text(), '789')
  // What the local R2 does with a range it cannot use: the whole file, so a plain 200.
  for (const range of ['bytes=50-', 'bytes=0-1,4-5', 'lines=1-2']) {
    res = await get(path, { headers: { range } })
    assert.equal(res.status, 200, range)
    assert.equal(res.headers.get('content-range'), null, range)
    assert.equal(await res.text(), '0123456789', range)
  }
})

test('a fault of the bucket: 416 for a range, 502 for anything else', async () => {
  bucket.broken = true
  try {
    const path = '/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz'
    assert.equal((await get(path, { headers: { range: 'bytes=2-5' } })).status, 416)
    assert.equal((await get(path)).status, 502)
    assert.equal((await get(path, { method: 'HEAD' })).status, 502)
  } finally {
    bucket.broken = false
  }
})

test('missing files and odd keys: 404', async () => {
  for (const path of ['/download/', '/download/latest/', '/download/latest/macos', '/download/%E0%A4%A', '/download/latest//linux-x86_64', '/download/latest/%2F/x', '/download/latest/%2E%2E%2Fx']) {
    const res = await get(path)
    assert.equal(res.status, 404, path)
    assert.equal(res.headers.get('cache-control'), 'no-store', path)
  }
})

test('only GET and HEAD', async () => {
  for (const method of ['POST', 'PUT', 'DELETE', 'PATCH']) {
    const res = await get('/download/latest/linux-x86_64', { method })
    assert.equal(res.status, 405, method)
    assert.equal(res.headers.get('allow'), 'GET, HEAD')
  }
  assert.ok(!bucket.calls.some(([verb]) => verb !== 'get' && verb !== 'head'))
})

test('anything else is left to the static files', async () => {
  const res = await get('/docs')
  assert.equal(await res.text(), 'static file')
})

function makeFakeDb() {
  const rows = new Map()
  return {
    rows,
    broken: false,
    prepare(sql) {
      return {
        sql,
        args: [],
        bind(...args) {
          this.args = args
          return this
        },
        async run() {
          if (this.broken) throw new Error('db fault')
          const [day, kind, version, platform, country] = this.args
          const k = `${day}|${kind}|${version}|${platform}|${country}`
          const prev = rows.get(k) ?? { day, kind, version, platform, country, count: 0 }
          prev.count += 1
          rows.set(k, prev)
          return { success: true }
        }
      }
    },
    async batch(stmts) {
      if (this.broken) throw new Error('db fault')
      const all = [...rows.values()]
      const group = (keyFn) => {
        const map = new Map()
        for (const r of all) {
          const k = keyFn(r)
          const cur = map.get(k) ?? { total: 0, installs: 0, updates: 0 }
          cur.total += r.count
          if (r.kind === 'install') cur.installs += r.count
          if (r.kind === 'update') cur.updates += r.count
          map.set(k, cur)
        }
        return map
      }
      return stmts.map((s) => {
        if (s.sql.includes('GROUP BY kind')) {
          const m = group(r => r.kind)
          return { results: [...m.entries()].map(([kind, v]) => ({ kind, total: v.total })) }
        }
        if (s.sql.includes('GROUP BY platform')) {
          const m = group(r => r.platform)
          return { results: [...m.entries()].map(([platform, v]) => ({ platform, ...v })).sort((a, b) => b.total - a.total) }
        }
        if (s.sql.includes('GROUP BY country')) {
          const m = group(r => r.country)
          return { results: [...m.entries()].map(([country, v]) => ({ country, ...v })).sort((a, b) => b.total - a.total) }
        }
        if (s.sql.includes('GROUP BY version')) {
          const m = group(r => r.version)
          return { results: [...m.entries()].map(([version, v]) => ({ version, ...v })) }
        }
        if (s.sql.includes('GROUP BY day')) {
          const m = group(r => r.day)
          return { results: [...m.entries()].map(([day, v]) => ({ day, ...v })).sort((a, b) => b.day.localeCompare(a.day)) }
        }
        return { results: [] }
      })
    }
  }
}

function reqWithCf(path, init = {}, cf = {}) {
  const req = new Request(`https://zerohead.app${path}`, init)
  Object.defineProperty(req, 'cf', { value: cf })
  return req
}

test('download stats: records installs and updates, ignores metadata, HEAD, mid-range, and CI checks', async () => {
  const db = makeFakeDb()
  const statsEnv = { DOWNLOADS: bucket, ASSETS: assets, STATS_DB: db }
  const pending = []
  const ctx = { waitUntil: p => pending.push(p) }

  // 1. Fresh curl install from MY
  await worker.fetch(reqWithCf('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz', { headers: { 'user-agent': 'curl/8.18.0' } }, { country: 'MY' }), statsEnv, ctx)
  // 2. Auto-update from US
  await worker.fetch(reqWithCf('/download/releases/0.1.0/zerohead-0.1.0-macos-aarch64.tar.gz', { headers: { 'user-agent': 'zerohead/0.1.0' } }, { country: 'US' }), statsEnv, ctx)
  // 3. Windows install with range starting at 0 (counts)
  await worker.fetch(reqWithCf('/download/releases/0.1.0/zerohead-0.1.0-windows-x86_64.zip', { headers: { range: 'bytes=0-1' } }, { country: 'DE' }), statsEnv, ctx)
  // 4. Should NOT count: HEAD, .sha256, .signed, latest/, mid-file 206, x-zerohead-check
  await worker.fetch(reqWithCf('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz', { method: 'HEAD' }, { country: 'GB' }), statsEnv, ctx)
  await worker.fetch(reqWithCf('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz.sha256', {}, { country: 'GB' }), statsEnv, ctx)
  await worker.fetch(reqWithCf('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz.signed', {}, { country: 'GB' }), statsEnv, ctx)
  await worker.fetch(reqWithCf('/download/latest/linux-x86_64', {}, { country: 'GB' }), statsEnv, ctx)
  await worker.fetch(reqWithCf('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz', { headers: { range: 'bytes=2-5' } }, { country: 'GB' }), statsEnv, ctx)
  await worker.fetch(reqWithCf('/download/releases/0.1.0/zerohead-0.1.0-linux-x86_64.tar.gz', { headers: { 'x-zerohead-check': '1' } }, { country: 'GB' }), statsEnv, ctx)

  await Promise.all(pending)

  const res = await worker.fetch(new Request('https://zerohead.app/api/stats'), statsEnv)
  assert.equal(res.status, 200)
  assert.equal(res.headers.get('cache-control'), 'public, max-age=300')
  const data = await res.json()
  assert.equal(data.total, 3)
  assert.equal(data.installs, 2)
  assert.equal(data.updates, 1)
  assert.equal(data.countries, 3)
  assert.equal(data.by_platform.length, 3)
  assert.equal(data.by_country.length, 3)
  assert.equal(data.by_version[0].version, '0.1.0')
  assert.equal(data.by_version[0].total, 3)
})

test('/api/stats: graceful empty response without DB or on DB fault, 405 on POST', async () => {
  const empty = await get('/api/stats')
  assert.equal(empty.status, 200)
  assert.equal(empty.headers.get('cache-control'), 'no-store')
  assert.equal((await empty.json()).total, 0)

  const db = makeFakeDb()
  db.broken = true
  const fault = await worker.fetch(new Request('https://zerohead.app/api/stats'), { DOWNLOADS: bucket, ASSETS: assets, STATS_DB: db })
  assert.equal(fault.status, 200)
  assert.equal((await fault.json()).total, 0)

  const post = await get('/api/stats', { method: 'POST' })
  assert.equal(post.status, 405)
  assert.equal(post.headers.get('allow'), 'GET, HEAD')
})
