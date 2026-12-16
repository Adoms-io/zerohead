import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { exportedRoutes, headersFor, inspect, run } from './csp.mjs'

const routes = exportedRoutes(['/', '/changelog', '/docs/using-zerohead/composio'])
const digest = text => `'sha256-${createHash('sha256').update(text).digest('base64')}'`

test('hashes browser text and deduplicates scripts, import maps and styles', () => {
  const { scripts, styles } = inspect(`
    <script> self.__next_f.push([1])\r\n</script>
    <script> self.__next_f.push([1])\n</script>
    <script>self.__next_f.push([2])</script>
    <script type="importmap">{"imports":{}}</script>
    <script src="/app.js">ignored</script>
    <script type="application/ld+json">{}</script>
    <script type="application/json">{}</script>
    <pre>&lt;script&gt;example&lt;/script&gt;</pre>
    <style> p {} </style><style> </style>
  `, 'index.html')
  assert.deepEqual([...scripts], [
    digest(' self.__next_f.push([1])\n'), digest('self.__next_f.push([2])'), digest('{"imports":{}}'),
  ])
  assert.deepEqual([...styles], [digest(' p {} ')])
})

test('rejects inline attributes and unsupported inline script types', () => {
  for (const html of [
    '<template><div style=""></div></template>',
    '<svg><a xlink:href="java&#x09;script:alert(1)"></a></svg>',
    '<button ONCLICK="alert(1)">Continue</button>',
    '<iframe srcdoc="&lt;p&gt;hello&lt;/p&gt;"></iframe>',
    '<script type="speculationrules">{}</script>',
  ]) {
    assert.throws(() => inspect(html, 'example.html'), /example\.html: (disallowed|unsupported)/)
  }
})

async function fixture(t, expected = routes) {
  const dir = await mkdtemp(join(tmpdir(), 'zh-csp-test-'))
  t.after(() => rm(dir, { recursive: true, force: true }))
  for (const [route, file] of expected) {
    await mkdir(dirname(join(dir, file)), { recursive: true })
    await writeFile(join(dir, file), `<script>${JSON.stringify(route)}</script>`)
  }
  return dir
}

test('uses a fallback union and detaches before each full exact policy', async t => {
  const dir = await fixture(t)
  const { contents, policies } = await run(dir, false, routes)
  assert.equal(policies.size, 3)
  assert.equal(policies.get('/*').scripts, 2)
  assert.match(contents, /\/changelog\n  ! Content-Security-Policy\n  Content-Security-Policy: default-src/)
  assert.ok(policies.get('/*').value.includes(digest('"/"')))
  assert.ok(policies.get('/*').value.includes(digest('"/404"')))
  assert.ok(!policies.get('/changelog').value.includes(digest('"/"')))
  await run(dir, true, routes)
  await writeFile(join(dir, '_headers'), contents.replace(digest('"/"'), digest('changed')))
  await assert.rejects(run(dir, true, routes), /differs/)
})

test('fails for missing or unexpected HTML', async t => {
  const dir = await fixture(t)
  await writeFile(join(dir, 'extra.html'), '')
  await assert.rejects(headersFor(dir, routes), /Unexpected HTML: extra.html/)
  await rm(join(dir, 'extra.html'))
  await rm(join(dir, '404.html'))
  await assert.rejects(headersFor(dir, routes), /Missing HTML: 404.html/)
})

test('reports both Cloudflare limits', async t => {
  const dir = await fixture(t)
  await writeFile(join(dir, 'changelog.html'), Array.from({ length: 40 }, (_, i) => `<script>${i}</script>`).join(''))
  await assert.rejects(headersFor(dir, routes), /\/changelog: .*2000-character limit \(40 script/)
  const tooMany = new Map(routes)
  for (let i = 0; i < 98; i++) tooMany.set(`/page-${i}`, `page-${i}.html`)
  const many = await fixture(t, tooMany)
  await assert.rejects(headersFor(many, tooMany), /101 rules/)
})
