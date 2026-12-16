// Capture equivalent Chromium frames from Nuxt and Next with the same D1 data.
import assert from 'node:assert/strict'
import { mkdir, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { chromium } from 'playwright'
import { PNG } from 'pngjs'
import { localSite } from './local-site.mjs'

const [baselineDir, candidateDir, destination] = process.argv.slice(2)
if (!baselineDir || !candidateDir || !destination) {
  throw new Error('Usage: node scripts/visual.mjs baselineDir candidateDir screenshotFolder')
}
const output = resolve(destination)
const scenarios = [
  ['home', '/'],
  ['install', '/docs/get-started/install'],
  ['table', '/docs/reference/settings'],
  ['guide', '/use-cases/solo-founders'],
  ['search', '/docs/get-started/pair-a-browser'],
  ['menu', '/docs/get-started/install'],
  ['stats', '/stats'],
  ['404', '/missing/deep'],
]

function compareImages(before, after) {
  const a = PNG.sync.read(before)
  const b = PNG.sync.read(after)
  assert.equal(a.width, b.width)
  assert.equal(a.height, b.height)
  let changed = 0
  let delta = 0
  for (let index = 0; index < a.data.length; index += 4) {
    const distance = Math.abs(a.data[index] - b.data[index]) +
      Math.abs(a.data[index + 1] - b.data[index + 1]) +
      Math.abs(a.data[index + 2] - b.data[index + 2])
    if (distance > 0) changed++
    delta += distance
  }
  const pixels = a.width * a.height
  return { changedPercent: +(100 * changed / pixels).toFixed(3), meanChannelDifference: +(delta / (3 * pixels)).toFixed(3) }
}

const baseline = await localSite(baselineDir, { seed: true })
let candidate
let browser
const differences = []
try {
  candidate = await localSite(candidateDir, { seed: true })
  browser = await chromium.launch()
  const stats = await fetch(baseline.url + '/api/stats').then(response => response.json())
  assert.equal(stats.total, 45)
  for (const target of ['nuxt', 'next']) await mkdir(join(output, target), { recursive: true })
  for (const width of [1440, 360]) {
    for (const design of ['classic', 'alpine']) {
      for (const scheme of ['dark', 'light']) {
        const mobile = width === 360
        const contexts = await Promise.all([baseline, candidate].map(async ({ url }) => {
          const context = await browser.newContext({
            viewport: { width, height: mobile ? 780 : 900 },
            hasTouch: mobile, isMobile: mobile, colorScheme: scheme, reducedMotion: 'reduce', locale: 'en-US',
          })
          await context.addInitScript(({ design, scheme }) => {
            localStorage.setItem('zerohead.theme', scheme)
            if (design === 'alpine') localStorage.setItem('zerohead.design', design)
          }, { design, scheme })
          await context.route('**/api/stats', route => route.fulfill({ json: stats }))
          return { context, url, page: await context.newPage() }
        }))
        try {
          for (const [name, path] of scenarios) {
            if (name === 'menu' && !mobile) continue
            const file = `${name}-${width}-${design}-${scheme}.png`
            const screenshots = await Promise.all(contexts.map(async ({ page, url }, index) => {
              await page.goto(url + path, { waitUntil: 'networkidle' })
              if (name === 'menu') {
                await page.getByRole('button', { name: 'Menu', exact: true }).click()
                await page.locator('#site-menu').waitFor()
                await page.locator('.menu-btn svg').waitFor()
              }
              if (name === 'search') {
                await page.keyboard.press('Control+k')
                await page.getByPlaceholder('Search the docs').fill('budget')
                await page.locator('[role="option"]').filter({ hasText: 'Budgets and approvals' }).first().waitFor()
                await page.waitForFunction(() => Array.from(document.querySelectorAll('[role="option"]')).some(
                  option => option.textContent.includes('Monthly budgets'),
                ))
              }
              if (name === 'stats') await page.getByRole('heading', { name: 'Recent activity' }).waitFor()
              await page.evaluate(() => document.fonts.ready)
              return page.screenshot({
                path: join(output, index === 0 ? 'nuxt' : 'next', file),
                animations: 'disabled',
              })
            }))
            differences.push({ file, ...compareImages(...screenshots) })
          }
        } finally {
          await Promise.all(contexts.map(({ context }) => context.close()))
        }
      }
    }
  }
  await writeFile(join(output, 'visual-diff.json'), JSON.stringify(differences, null, 2) + '\n')
  console.table(differences)
} finally {
  await browser?.close()
  await candidate?.close()
  await baseline.close()
}
