// Build all source/installer configurations using copies of the authored content.
import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { siteRoot } from '../lib/build-config.ts'
import { localSite } from './local-site.mjs'

const root = fileURLToPath(new URL('../', import.meta.url))
const output = resolve(process.argv[2] ?? join(tmpdir(), 'zh-next-install-matrix'))
const sandbox = await mkdtemp(join(tmpdir(), 'zh-next-fixture-'))
const canonical = 'https://fixture.example'
await mkdir(output, { recursive: true })

function build(env) {
  execFileSync(process.execPath, ['scripts/export.mjs'], { cwd: root, env, stdio: 'inherit' })
}

try {
  const fixture = join(sandbox, 'content')
  await cp(join(siteRoot, 'content'), fixture, { recursive: true })
  for (const [ready, everywhere, label] of [[false, false, 'coming'], [true, false, 'linux'], [true, true, 'everywhere']]) {
    for (const [mode, repo] of [['private', ''], ['public', 'https://github.com/Adoms-io/zerohead']]) {
      const env = { ...process.env, NUXT_PUBLIC_REPO_URL: repo, NUXT_PUBLIC_SITE_URL: '' }
      if (label !== 'everywhere') {
        await writeFile(join(fixture, 'installer.yml'), `ready: ${ready}\nmacos_windows: ${everywhere}\n`)
        env.ZEROHEAD_CONTENT_DIR = fixture
        if (label === 'linux' && mode === 'public') env.NUXT_PUBLIC_SITE_URL = canonical + '/'
      } else {
        delete env.ZEROHEAD_CONTENT_DIR
      }
      build(env)
      execFileSync(process.execPath, ['scripts/links.mjs'], { cwd: root, env, stdio: 'inherit' })
      const destination = join(output, `${mode}-${label}`)
      await rm(destination, { recursive: true, force: true })
      await cp(join(root, '.output'), destination, { recursive: true })
      const { url, close } = await localSite(join(destination, 'public'))
      try {
        for (const [file, enabled] of [['install.sh', ready], ['install.ps1', everywhere]]) {
          const response = await fetch(`${url}/${file}`)
          assert.equal(response.status, enabled ? 200 : 404, `${mode} ${label} ${file}`)
          if (enabled) assert.deepEqual(Buffer.from(await response.arrayBuffer()), await readFile(join(siteRoot, 'public', file)))
          else await response.body?.cancel()
        }
        if (env.NUXT_PUBLIC_SITE_URL) {
          for (const path of ['/', '/docs/get-started/install', '/stats', '/privacy', '/use-cases', '/compare']) {
            const html = await fetch(url + path).then(response => response.text())
            assert.ok(html.includes(`rel="canonical" href="${canonical}${path}"`), path)
            assert.ok(html.includes(`property="og:url" content="${canonical}${path}"`), path)
            assert.ok(html.includes(`property="og:image" content="${canonical}/og.png"`), path)
            if (path !== '/privacy') assert.ok(html.includes(`"${canonical}${path}#`), path)
          }
        }
      } finally {
        await close()
      }
      console.log(`Installer matrix passed: ${mode} ${label}.`)
    }
  }
  await writeFile(join(fixture, 'installer.yml'), 'ready: false\nmacos_windows: true\n')
  const invalid = spawnSync(process.execPath, ['scripts/export.mjs'], {
    cwd: root, env: { ...process.env, ZEROHEAD_CONTENT_DIR: fixture }, encoding: 'utf8',
  })
  assert.notEqual(invalid.status, 0)
  assert.match(invalid.stderr, /macos_windows: true needs ready: true/)
} finally {
  await rm(sandbox, { recursive: true, force: true })
}
