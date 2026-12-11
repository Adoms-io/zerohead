// The website's only Worker code. It answers https://zerohead.app/download/<key> from the R2
// bucket zerohead-downloads (the DOWNLOADS binding in wrangler.jsonc), where the release workflow
// puts zerohead's releases (.github/workflows/release.yml):
//
//   releases/<version>/<file>   never changes, cached for a year
//   latest/<platform>           names the latest release, cached for 5 minutes (linux-x86_64,
//                               macos-aarch64, windows-x86_64; the archive is a .zip on Windows)
//
// Only /download/* is routed to this Worker (assets.run_worker_first in wrangler.jsonc); anything
// else that reaches it is passed to the static files. Only GET and HEAD; a single range is honoured.

const YEAR = 'public, max-age=31536000, immutable'
const SHORT = 'public, max-age=300'

export default {
  async fetch(request, env) {
    const url = new URL(request.url)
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
    return new Response(request.method === 'HEAD' ? null : object.body, { status, headers })
  }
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
