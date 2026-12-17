import assert from 'node:assert/strict'
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { capture, compare } from './parity.mjs'

test('compares equivalent exports and labels differences by route and contract', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'zh-parity-test-'))
  t.after(() => rm(dir, { recursive: true, force: true }))
  const save = (path, text) => writeFile(join(dir, path), text)
  const page = `<!doctype html>
    <head>
      <title>Docs</title>
      <link rel="canonical" href="https://example.com/">
      <meta property="og:title" content="Docs">
      <script type="application/ld+json">{"name":"Docs","@type":"WebPage"}</script>
    </head>
    <nav><a href="/guide" aria-current="page">Guide</a></nav>
    <main><h1 id="docs">Docs</h1><p>Open the guide.</p><pre><code>x &lt; y\n</code></pre></main>
    <dialog><h2>Search</h2></dialog>`
  await save('index.html', page)
  await save('404.html', '<main><h1>Missing page</h1></main>')
  await save('_redirects', '/old /guide 301\n')
  await save('search.json', '[{"id":"/guide","title":"Guide"}]')
  await save('llms.txt', 'Docs\n')
  const baseline = await capture(dir)
  assert.deepEqual(compare(baseline, await capture(dir)), [])
  assert.equal(baseline.pages.get('/').head.length, 3)
  assert.deepEqual(baseline.pages.get('/').headings, [{ level: 'h1', id: 'docs', text: 'Docs' }])

  await save('index.html', page.replace('id="docs"', 'id="changed"')
    .replace('Open the guide.', 'Read the guide.')
    .replace('x &lt; y', 'x &lt; z')
    .replace('aria-current="page"', 'aria-current="false"')
    .replace('property="og:title" content="Docs"', 'property="og:title" content="Changed"')
    .replace('"WebPage"', '"Article"'))
  await save('_redirects', '/old /other 302\n')
  await save('search.json', '[{"id":"/guide","title":"Changed"}]')
  await save('llms.txt', 'Docs')
  await rm(join(dir, '404.html'))

  const changes = compare(baseline, await capture(dir))
  for (const label of [
    '/ headings', '/ anchors', '/ navigation', '/ text', '/ code', '/ head', '/ jsonLd',
    'page /404: missing from candidate', '/old redirect', '/llms.txt feed', '/search.json',
  ]) assert.ok(changes.includes(label), label)
  assert.ok(changes.includes('  - [2] ""'), 'reports the missing final newline')
})
