import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdir, mkdtemp, readFile, readdir, rename, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { exportedRoutes, externalizeFlight, run } from './csp.mjs'

const routes = exportedRoutes(['/', '/changelog', '/docs/using-zerohead/composio'])
const assets = '_next/static/flight'
const manifest = '_next/static/test-build/_buildManifest.js'
const runtime = '(globalThis["TURBOPACK"] || (globalThis["TURBOPACK"] = [])).push({"otherChunks":["static/chunks/runtime.js"],"runtimeModuleIds":[29875]});'
const initializer = '(self.__next_f=self.__next_f||[]).push([0])'
const bootstrap = `<script id="_R_">${runtime}</script><script>${initializer}</script>`
const push = body => `self.__next_f.push(${JSON.stringify([1, body]).replaceAll('<', '\\u003c')})`
const inline = body => `<script>${body}</script>`
const assetPath = body => `${assets}/${createHash('sha256').update(body).digest('hex')}.js`
const external = body => `<script src="/${assetPath(body)}"></script>`
const cspHash = body => `'sha256-${createHash('sha256').update(body).digest('base64')}'`

async function fixture(t, expected = routes) {
  const dir = await mkdtemp(join(tmpdir(), 'zh-csp-test-'))
  t.after(() => rm(dir, { recursive: true, force: true }))
  await mkdir(join(dir, dirname(manifest)), { recursive: true })
  await writeFile(join(dir, manifest), '{}')
  for (const path of expected.values()) {
    await mkdir(dirname(join(dir, path)), { recursive: true })
    await writeFile(join(dir, path), bootstrap + inline(push(path)))
  }
  return dir
}

test('60+ distinct Flight blocks and 100+ routes use one short policy', async t => {
  const expected = exportedRoutes(['/', '/changelog', ...Array.from({ length: 105 }, (_, i) => `/docs/${i}`)])
  const dir = await fixture(t, expected)
  const changelog = join(dir, 'changelog.html')
  const passive = '<script type="application/ld+json">{"a":1}</script>'
  const separator = '\r\n<!-- separate scripts -->\r\n'
  const pushes = Array.from({ length: 64 }, (_, i) => push(`release ${i} \n é "</script> <&`))
  pushes.push('self.__next_f.push([3,"YWJjZA=="])', pushes[0])
  await writeFile(changelog, bootstrap + passive + pushes.map(inline).join(separator))
  await externalizeFlight(dir, expected)

  assert.equal(await readFile(changelog, 'utf8'), bootstrap + passive + pushes.map(external).join(separator))
  for (const body of pushes) assert.equal(await readFile(join(dir, assetPath(body)), 'utf8'), body)
  const { contents, policy, buildId, rules, longest } = await run(dir, false, expected)
  assert.equal(buildId, 'test-build')
  assert.equal(rules, 1)
  assert.deepEqual(contents.trimEnd().split('\n'), [
    '/*', `  Content-Security-Policy: ${policy}`, '  X-Zerohead-Build: test-build',
  ])
  assert.equal(longest, Math.max(...contents.split('\n').map(line => line.length)))
  assert.ok(longest < 600, `longest header line: ${longest}`)
  assert.deepEqual(policy.match(/'sha256-[^']+'/g), [cspHash(initializer), cspHash(runtime)])
  assert.equal((await readdir(join(dir, assets))).length, new Set(pushes).size + expected.size - 1)
  await run(dir, true, expected)
})

test('rejects unrecognized scripts and unsafe inline attributes before changing HTML', async t => {
  const dir = await fixture(t)
  const changelog = join(dir, 'changelog.html')
  for (const html of [
    '<template><div style=""></div></template>',
    '<svg><a xlink:href="java&#x09;script:alert(1)"></a></svg>',
    '<button ONCLICK="alert(1)">Continue</button>',
    '<iframe srcdoc="&lt;p&gt;hello&lt;/p&gt;"></iframe>',
    '<script type="speculationrules">{}</script>',
    '<script>alert(1)</script>',
    `<script async>${push('async')}</script>`,
    inline(`${push('good')};alert(1)`),
    inline('self.__next_f.push([1,alert(1)])'),
    inline('self.__next_f.push([2,"form state"])'),
    '<style> p {} </style>',
  ]) {
    const source = bootstrap + inline(push('release')) + html
    await writeFile(changelog, source)
    await assert.rejects(externalizeFlight(dir, routes), /changelog\.html: (disallowed|unrecognized|inline styles)/)
    assert.equal(await readFile(changelog, 'utf8'), source)
  }
})

test('verifies build identity even when CSP stays the same', async t => {
  const dir = await fixture(t)
  await externalizeFlight(dir, routes)
  const { policy } = await run(dir, false, routes)
  await rename(join(dir, dirname(manifest)), join(dir, '_next/static/new-build'))
  await assert.rejects(run(dir, true, routes), /differs.*build ID/)
  const next = await run(dir, false, routes)
  assert.equal(next.buildId, 'new-build')
  assert.equal(next.policy, policy)
  await run(dir, true, routes)
})

test('rejects stale Flight assets and unexpected script tags in staged output', async t => {
  const dir = await fixture(t)
  await externalizeFlight(dir, routes)
  const { contents } = await run(dir, false, routes)
  const headers = join(dir, '_headers')
  await writeFile(headers, contents.replace("connect-src 'self'", "connect-src 'none'"))
  await assert.rejects(run(dir, true, routes), /differs/)
  await writeFile(headers, contents)
  const body = push('changelog.html')
  const file = join(dir, assetPath(body))
  await writeFile(file, push('changed'))
  await assert.rejects(run(dir, true, routes), /invalid Flight asset or digest/)
  await rm(file)
  await assert.rejects(run(dir, true, routes), /asset list differs/)
  await writeFile(file, body)
  await writeFile(join(dir, 'changelog.html'), bootstrap + external(body).replace('<script ', '<script defer '))
  await assert.rejects(run(dir, true, routes), /unexpected Flight script tag/)
  await writeFile(join(dir, 'changelog.html'), bootstrap + external(body) + inline(body))
  await assert.rejects(run(dir, true, routes), /unrecognized inline script/)
})

test('fails for missing or unexpected HTML', async t => {
  const dir = await fixture(t)
  await writeFile(join(dir, 'extra.html'), '')
  await assert.rejects(externalizeFlight(dir, routes), /Unexpected HTML: extra.html/)
  await rm(join(dir, 'extra.html'))
  await rm(join(dir, '404.html'))
  await assert.rejects(externalizeFlight(dir, routes), /Missing HTML: 404.html/)
})
