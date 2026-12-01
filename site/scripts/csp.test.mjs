// The Content-Security-Policy script (scripts/csp.mjs): `node --test scripts/csp.test.mjs`.
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdtemp, mkdir, readFile, writeFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { BEACON, LINE_LIMIT, build, policy } from './csp.mjs'

const sha = text => `'sha256-${createHash('sha256').update(text).digest('base64')}'`
const page = body => `<!doctype html><html><head><title>x</title></head><body>${body}</body></html>`

test('a page with two inline scripts gives a header with both hashes', () => {
  const a = 'window.__A__=1'
  const b = '{"imports":{"#entry":"/_nuxt/x.js"}}'
  const { value, scripts } = policy({ 'index.html': page(`<script>${a}</script><script type="importmap">${b}</script>`) })
  assert.equal(scripts, 2)
  const list = value.split('; ').find(d => d.startsWith('script-src'))
  assert.equal(list, `script-src 'self' ${[sha(a), sha(b)].sort().join(' ')} ${BEACON.join(' ')}`)
  // Cloudflare injects .../beacon.min.js/v<version>: the trailing-slash source is what matches it.
  assert.ok(BEACON.includes('https://static.cloudflareinsights.com/beacon.min.js/'))
})

test('the same script on every page is one hash, a different one on a page is another', () => {
  const same = '<script>window.__A__=1</script>'
  assert.equal(policy({ 'a.html': page(same), 'b.html': page(same) }).scripts, 1)
  assert.equal(policy({ 'a.html': page(same), 'b.html': page('<script>window.__B__=2</script>') }).scripts, 2)
})

test('scripts the browser does not run, and external ones, get no hash', () => {
  const html = page(`<script type="application/json" id="d">{"a":1}</script><script type="application/ld+json">{}</script>`
    + `<script type="module" src="/_nuxt/a.js" crossorigin></script><script src="/x.js"></script>`)
  assert.equal(policy({ 'a.html': html }).scripts, 0)
})

test('a style element is hashed, an empty or missing one is not', () => {
  const css = ':root{--a:1}'
  const { value, styles } = policy({ 'a.html': page(`<style id="c">${css}</style><style></style>`) })
  assert.equal(styles, 1)
  assert.ok(value.includes(`style-src 'self' ${sha(css)};`))
  assert.ok(policy({ 'a.html': page('') }).value.includes(`style-src 'self';`))
})

test('the rest of the policy is fixed, with no unsafe keyword and no wildcard', () => {
  const { value } = policy({ 'a.html': page('<script>1</script>') })
  for (const d of ["default-src 'self'", "connect-src 'self'", "object-src 'none'", "base-uri 'self'", "form-action 'self'", "frame-ancestors 'none'"]) {
    assert.ok(value.split('; ').includes(d), d)
  }
  assert.doesNotMatch(value, /unsafe|\*/)
})

test('an inline event handler fails, and the message names the page', () => {
  assert.throws(() => policy({ 'docs/x.html': page('<button onclick="go()">x</button>') }), /docs\/x\.html: an inline event handler \(onclick\) on <button>/)
  assert.throws(() => policy({ 'a.html': page('<img src=x onerror=alert(1)>') }), /onerror/)
})

test('a style attribute and a javascript: address fail, text that only looks like one does not', () => {
  assert.throws(() => policy({ 'a.html': page('<p style="color:red">x</p>') }), /a\.html: a style attribute on <p>/)
  assert.throws(() => policy({ 'a.html': page('<svg style=""></svg>') }), /a\.html: a style attribute on <svg>/)
  assert.throws(() => policy({ 'a.html': page('<a href="javascript:void(0)">x</a>') }), /javascript: address \(href\) on <a>/)
  policy({ 'a.html': page('<p title="onclick=1 style=2">use onclick="x" and style="y" here</p><!-- <b onclick="x"> -->') })
})

test('a policy over the line limit fails with the numbers, not a cut-off header', () => {
  const pages = Object.fromEntries(Array.from({ length: 40 }, (_, i) => [`${i}.html`, page(`<script>window.__${i}__=1</script>`)]))
  assert.throws(() => policy(pages), new RegExp(`over the ${LINE_LIMIT}.*40 script hashes`, 's'))
})

test('build writes _headers for every address, from the pages of the whole folder', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'csp-'))
  try {
    await mkdir(join(dir, 'docs'))
    await writeFile(join(dir, 'index.html'), page('<script>one()</script>'))
    await writeFile(join(dir, 'docs', 'a.html'), page('<script>two()</script>'))
    await writeFile(join(dir, '404.html'), page('<script>one()</script>'))
    assert.equal((await build(dir)).scripts, 2)
    const text = await readFile(join(dir, '_headers'), 'utf8')
    assert.match(text, /^\/\*\n {2}Content-Security-Policy: default-src 'self'; /m)
    assert.ok(text.includes(sha('one()')) && text.includes(sha('two()')))
    assert.ok(text.split('\n').every(l => l.length <= LINE_LIMIT))
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})
