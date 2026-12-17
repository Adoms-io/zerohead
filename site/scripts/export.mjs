import { execFileSync } from 'node:child_process'
import { cp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { content } from '../lib/content/load.ts'
import { exportedRoutes, externalizeFlight, run } from './csp.mjs'
import { audit } from './audit.mjs'

const root = fileURLToPath(new URL('../', import.meta.url))
const out = join(root, 'out')
const staged = join(root, '.output/public')
const publicDir = join(root, 'public')
const report = join(root, '.output/build-report.json')
const option = process.argv[2]
if (process.argv.length > 3 || (option && option !== '--verify')) throw new Error('Usage: node scripts/export.mjs [--verify]')

const paths = async dir => (await readdir(dir, { recursive: true, withFileTypes: true }))
  .filter(entry => entry.isFile()).map(entry => join(entry.parentPath, entry.name).slice(dir.length + 1)).sort()

async function verifyStage() {
  const outPaths = await paths(out)
  if (JSON.stringify(outPaths) !== JSON.stringify(await paths(staged))) throw new Error('Staged file list differs from out')
  for (const file of outPaths) {
    if (!(await readFile(join(out, file))).equals(await readFile(join(staged, file)))) {
      throw new Error(`Staged file differs from out: ${file}`)
    }
  }
}

if (option === '--verify') {
  const selected = JSON.parse(await readFile(report, 'utf8'))
  await audit(out, selected)
  const { buildId } = await run(out, true, exportedRoutes(selected.paths))
  if (buildId !== selected.buildId) throw new Error('Exported build ID differs from the build report')
  await verifyStage()
  console.log(`Verified ${selected.paths.length} canonical pages, CSP and staged bytes.`)
} else {
  await build()
}

async function build() {
  const manifest = content()

  if (!process.env.ZEROHEAD_CONTENT_DIR) {
    const original = await import('../installer.ts')
    if (original.installPage !== manifest.installer.page || original.installWords !== manifest.installer.words) {
      throw new Error('Installer selection disagrees with site/installer.ts')
    }
  }

  await rm(out, { recursive: true, force: true })
  await rm(join(root, '.next'), { recursive: true, force: true })
  await rm(staged, { recursive: true, force: true })
  await rm(report, { force: true })
  execFileSync(process.execPath, ['node_modules/next/dist/bin/next', 'build'], {
    cwd: root,
    env: { ...process.env, NEXT_TELEMETRY_DISABLED: '1' },
    stdio: 'inherit',
  })

  // Next exports the same error document at both filenames. Keep its payloads
  // for the runtime and serve only Cloudflare's error document.
  const duplicate = join(out, '_not-found.html')
  const notFound = await readFile(join(out, '404.html'))
  if (!notFound.equals(await readFile(duplicate))) throw new Error('Next exported two different 404 documents')
  await rm(duplicate)

  for (const script of ['/install.sh', '/install.ps1']) {
    const path = join(out, script)
    if (!manifest.installer.scripts.includes(script)) await rm(path)
  }
  const copiedAssets = [
    '_redirects', '.assetsignore', 'appearance.js', 'favicon.svg', 'og.png', 'home-needs.png', 'home-needs-light.png',
    ...manifest.installer.scripts.map(script => script.slice(1)),
  ]
  for (const file of copiedAssets) {
    if (!(await readFile(join(out, file))).equals(await readFile(join(publicDir, file)))) {
      throw new Error(`Export changed public/${file}`)
    }
  }
  for (const file of ['search.json', 'sitemap.xml', 'robots.txt', 'llms.txt', 'llms-full.txt']) {
    if (!(await readFile(join(out, file))).length) throw new Error(`Empty endpoint: /${file}`)
  }

  const routes = exportedRoutes(manifest.paths)
  await externalizeFlight(out, routes)
  await audit(out, manifest)
  const { buildId, rules, longest } = await run(out, false, routes)
  if (buildId !== (await readFile(join(root, '.next/BUILD_ID'), 'utf8')).trim()) {
    throw new Error('Exported build ID differs from the Next.js build')
  }
  await run(out, true, routes)
  await cp(out, staged, { recursive: true })
  await verifyStage()
  await writeFile(report, JSON.stringify({
    paths: manifest.paths,
    repoUrl: manifest.repoUrl,
    siteUrl: manifest.siteUrl,
    installer: manifest.installer,
    buildId,
    csp: { rules, longest },
  }, null, 2) + '\n')
  console.log(`Verified and staged ${manifest.paths.length} pages and 404, ${rules} CSP rule, longest line ${longest}/2000.`)
}
