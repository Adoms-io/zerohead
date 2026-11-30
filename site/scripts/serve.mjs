// A small static server for .output/public that answers the way the Cloudflare deployment in
// wrangler.jsonc does: /a/b serves a/b.html, unknown addresses get 404.html with status 404, and
// the redirects in _redirects apply. Used by scripts/check.mjs; no dependency.
import { createServer } from 'node:http'
import { readFile, stat } from 'node:fs/promises'
import { extname, join, normalize } from 'node:path'

const types = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.css': 'text/css',
  '.json': 'application/json', '.xml': 'application/xml', '.txt': 'text/plain; charset=utf-8',
  '.png': 'image/png', '.svg': 'image/svg+xml', '.woff2': 'font/woff2', '.ico': 'image/x-icon'
}

async function file(path) {
  try {
    return (await stat(path)).isFile() ? path : null
  } catch {
    return null
  }
}

export async function serve(root, port = 0) {
  const redirects = new Map()
  try {
    for (const line of (await readFile(join(root, '_redirects'), 'utf8')).split('\n')) {
      const [from, to, code] = line.trim().split(/\s+/)
      if (from && to) redirects.set(from, [to, Number(code) || 302])
    }
  } catch {}

  const server = createServer(async (req, res) => {
    const path = decodeURIComponent(new URL(req.url, 'http://x').pathname)
    const redirect = redirects.get(path)
    if (redirect) {
      res.writeHead(redirect[1], { location: redirect[0] }).end()
      return
    }
    const base = join(root, normalize(path).replace(/^(\.\.[/\\])+/, ''))
    const found = (await file(base)) ?? (await file(`${base}.html`)) ?? (await file(join(base, 'index.html')))
    const target = found ?? join(root, '404.html')
    res.writeHead(found ? 200 : 404, { 'content-type': types[extname(target)] ?? 'application/octet-stream' })
    res.end(await readFile(target))
  })
  await new Promise(resolve => server.listen(port, '127.0.0.1', resolve))
  return { server, url: `http://127.0.0.1:${server.address().port}` }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const { url } = await serve(process.argv[2] ?? '.output/public', Number(process.argv[3] ?? 4173))
  console.log(`Serving on ${url}`)
}
