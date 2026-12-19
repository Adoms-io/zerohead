// Run after generate. The optional screenshot folder is outside the deployment.
import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright'
import { audit } from './audit.mjs'
import { exportedRoutes, run } from './csp.mjs'
import { localSite } from './local-site.mjs'

const root = fileURLToPath(new URL('../', import.meta.url))
const staged = process.env.ZEROHEAD_CHECK_DIR ? resolve(process.env.ZEROHEAD_CHECK_DIR) : join(root, '.output')
const output = join(staged, 'public')
const report = JSON.parse(await readFile(join(staged, 'build-report.json'), 'utf8'))
const { installer: flags, repoUrl } = report
const tokenNames = [...new Set([...(await readFile(join(root, 'node_modules/@zerohead/design/tokens.css'), 'utf8'))
  .matchAll(/(--[\w-]+)\s*:/g)].map(match => match[1]))]
const shots = process.argv[2] && resolve(process.argv[2])
if (shots) await mkdir(shots, { recursive: true })

const pagesOfBuild = report.paths
assert.equal(pagesOfBuild.length, 50)
const { policy, buildId, rules, longest } = await run(output, true, exportedRoutes(pagesOfBuild))
assert.equal(buildId, report.buildId)
assert.equal(rules, report.csp.rules)
assert.equal(longest, report.csp.longest)
const scanned = await audit(output, report)
const served = await localSite(output, { seed: true })
const { url } = served
const origin = new URL(url).origin
const browser = await chromium.launch().catch(async error => { await served.close(); throw error })
const failures = []
const fail = message => failures.push(message)
const INSTALL = '/docs/get-started/install'
const missing = '/no-such-page/deep'
const installer = flags.ready ? 'on' : 'off'
const everywhere = flags.macos_windows
const caseName = repoUrl ? 'public' : 'private'

// Set while the policy probe breaks the policy on purpose (its console error is expected).
const expectViolation = { on: false }
// Set while the beacon probe loads a stand-in for Cloudflare's script (a request to another address).
const expectBeacon = { on: false }

async function open(scheme, viewport = { width: 1440, height: 900 }, extra = {}) {
  const context = await browser.newContext({ colorScheme: scheme, viewport, ...extra })
  const page = await context.newPage()
  const label = `${scheme} ${viewport.width}`
  page.on('console', m => ['error', 'warning'].includes(m.type()) && !(m.text().includes('404') && new URL(page.url()).pathname === missing) && !expectViolation.on && fail(`[${label}] console error on ${page.url()}: ${m.text()}`))
  page.on('pageerror', e => fail(`[${label}] page error on ${page.url()}: ${e.message}`))
  page.on('request', r => {
    const u = new URL(r.url())
    if (!['data:', 'blob:'].includes(u.protocol) && u.origin !== origin && !(expectBeacon.on && u.hostname === 'static.cloudflareinsights.com')) fail(`[${label}] request to another address: ${r.url()}`)
    if (/sql_dump|\.wasm/.test(u.pathname)) fail(`[${label}] the browser loaded the content database: ${u.pathname}`)
  })
  page.on('response', r => {
    if (r.status() >= 400 && new URL(r.url()).pathname !== missing) fail(`[${label}] ${r.status()} for ${r.url()}`)
    // Every page the site answers, the 404 page included, carries both headers.
    if (new URL(r.url()).origin === origin && (r.headers()['content-type'] ?? '').startsWith('text/html')) {
      if (r.headers()['content-security-policy'] !== policy) fail(`[${label}] wrong Content-Security-Policy on ${r.url()}`)
      if (r.headers()['x-zerohead-build'] !== buildId) fail(`[${label}] wrong build ID on ${r.url()}`)
    }
  })
  // Any violation fails (the probe below sets __cspExpect while it breaks the policy on purpose).
  await context.exposeFunction('__cspViolation', d => fail(`[${label}] Content-Security-Policy violation on ${page.url()}: ${d}`))
  await context.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (e) => {
      if (!window.__cspExpect) window.__cspViolation(`${e.violatedDirective} blocked ${e.blockedURI}`)
    })
  })
  // A prefetch the browser drops when the page changes is not a failure.
  page.on('requestfailed', r => r.failure()?.errorText !== 'net::ERR_ABORTED' && !expectViolation.on && fail(`[${label}] request failed: ${r.url()} (${r.failure()?.errorText})`))
  return { context, page }
}

// Every colour on screen must be a token value (or transparent).
async function colours(page, where) {
  const bad = await page.evaluate((tokenNames) => {
    const probe = document.createElement('i')
    document.body.append(probe)
    const norm = (v) => {
      probe.style.color = ''
      probe.style.color = v
      return getComputedStyle(probe).color
    }
    const root = getComputedStyle(document.documentElement)
    const tokens = new Set()
    for (const name of tokenNames) {
      const v = root.getPropertyValue(name).trim()
      if (v && /^(#|rgb)/.test(v)) tokens.add(norm(v))
    }
    const allowed = new Set([...tokens, 'rgba(0, 0, 0, 0)'])
    const radii = new Set(['0px', '50%'])
    for (const name of tokenNames.filter(n => n.startsWith('--rounded-'))) radii.add(root.getPropertyValue(name).trim())
    const out = new Set()
    for (const el of document.querySelectorAll('body *')) {
      if (el === probe) continue
      const cs = getComputedStyle(el)
      if (cs.display === 'none' || cs.visibility === 'hidden') continue
      const r = el.getBoundingClientRect()
      if (!r.width || !r.height) continue
      const check = (prop, value) => {
        if (value && value !== 'none' && !allowed.has(value) && !value.startsWith('url(')) {
          out.add(`${prop} ${value} on <${el.tagName.toLowerCase()} class="${el.getAttribute('class') ?? ''}">`)
        }
      }
      if ([...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())) check('color', cs.color)
      check('background-color', cs.backgroundColor)
      for (const corner of ['TopLeft', 'TopRight', 'BottomRight', 'BottomLeft']) {
        const r = cs[`border${corner}Radius`]
        if (!radii.has(r)) out.add(`corner ${r} on <${el.tagName.toLowerCase()} class="${el.getAttribute('class') ?? ''}">`)
      }
      for (const side of ['Top', 'Right', 'Bottom', 'Left']) {
        if (parseFloat(cs[`border${side}Width`]) > 0 && cs[`border${side}Style`] !== 'none') check('border-color', cs[`border${side}Color`])
      }
      if (cs.outlineStyle !== 'none' && parseFloat(cs.outlineWidth) > 0) check('outline-color', cs.outlineColor)
      if (el instanceof SVGElement) {
        if (cs.fill !== 'none' && !cs.fill.startsWith('url')) check('fill', cs.fill)
        if (cs.stroke !== 'none') check('stroke', cs.stroke)
      }
      for (const pseudo of ['::before', '::after']) {
        const ps = getComputedStyle(el, pseudo)
        if (ps.content === 'none' || ps.display === 'none') continue
        check(`${pseudo} background-color`, ps.backgroundColor)
        if (parseFloat(ps.borderTopWidth) > 0) check(`${pseudo} border-color`, ps.borderTopColor)
      }
      if (cs.boxShadow !== 'none') {
        for (const c of cs.boxShadow.match(/rgba?\([^)]*\)|oklab\([^)]*\)|#\w+/g) ?? []) check('box-shadow', c)
      }
    }
    probe.remove()
    return [...out].slice(0, 15)
  }, tokenNames)
  for (const b of bad) fail(`${where}: not a token: ${b}`)
}

async function fonts(page, where) {
  const ok = await page.evaluate(async () => {
    await document.fonts.ready
    const loaded = [...document.fonts].filter(f => f.status === 'loaded').map(f => f.family.replaceAll('"', ''))
    // The code font loads only on a page that shows code.
    const used = ['Figtree', 'Newsreader', ...(document.querySelector('pre, code') ? ['IBM Plex Mono'] : [])]
    return used.filter(f => !loaded.includes(f))
  })
  if (ok.length) fail(`${where}: fonts not loaded: ${ok.join(', ')}`)
}

// Tab through the page: every visible link and button gets focus, with a visible ring.
async function keyboard(page, where) {
  await page.evaluate(() => {
    document.activeElement?.blur()
    document.body.focus()
    document.querySelectorAll('[data-tabbed]').forEach(element => delete element.dataset.tabbed)
  })
  const targets = await page.evaluate(() => [...document.querySelectorAll('a[href], button')]
    .filter((el) => {
      const r = el.getBoundingClientRect()
      return r.width && r.height && getComputedStyle(el).visibility !== 'hidden' && !el.closest('[aria-hidden="true"]')
    }).length)
  const reached = new Set()
  for (let i = 0; i < targets + 10; i++) {
    await page.keyboard.press('Tab')
    const info = await page.evaluate(() => {
      const el = document.activeElement
      if (!el || el === document.body) return null
      const cs = getComputedStyle(el)
      const ring = (cs.outlineStyle !== 'none' && parseFloat(cs.outlineWidth) >= 2) || cs.boxShadow !== 'none'
      if (!el.dataset.tabbed) el.dataset.tabbed = String(Math.random())
      return { id: el.dataset.tabbed, ring, text: (el.textContent || el.getAttribute('aria-label') || '').trim().slice(0, 40) }
    })
    if (!info) continue
    if (!info.ring) fail(`${where}: no visible focus ring on "${info.text}"`)
    reached.add(info.id)
  }
  const missed = await page.evaluate(() => [...document.querySelectorAll('a[href], button')]
    .filter((el) => {
      const r = el.getBoundingClientRect()
      return r.width && r.height && getComputedStyle(el).visibility !== 'hidden' && !el.dataset.tabbed
    }).map(el => (el.textContent || el.getAttribute('aria-label') || '').trim().slice(0, 40)))
  if (missed.length) fail(`${where}: Tab never reached: ${missed.join(' | ')}`)
}

async function noSideScroll(page, where) {
  const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)
  if (over > 0) fail(`${where}: the page scrolls sideways by ${over}px`)
}

// Compare the hit boxes and visible icons, including those next to the changing label.
async function headerLayout(page) {
  return page.locator('header.bar :is(a, button, .i, .mark)').evaluateAll(elements =>
    elements.filter(el => el.getClientRects().length).map(el => {
      const { x, y, width, height } = el.getBoundingClientRect()
      return [x, y, width, height]
    }))
}

async function chooseAlpine(page, where) {
  await page.evaluate(() => document.fonts.ready)
  const layout = await headerLayout(page)
  if (!await page.locator('.hero').evaluate(el => getComputedStyle(el, '::before').backgroundImage.includes('ridge'))) {
    fail(where + ': Classic is missing its mountain')
  }
  const bar = page.locator('header.bar')
  const initial = await page.evaluate(() => getComputedStyle(document.documentElement).colorScheme)
  const opposite = initial === 'light' ? 'dark' : 'light'
  async function toggle(name) {
    const button = bar.getByRole('button', { name })
    await button.click({ timeout: 5000 })
    if (where === 'reduced motion' && await page.evaluate(() => document.documentElement.hasAttribute('data-appearance-reveal'))) {
      fail('reduced motion: appearance change should be instant')
    }
    await page.waitForFunction(() => !document.documentElement.hasAttribute('data-appearance-reveal'))
    const next = await headerLayout(page)
    if (JSON.stringify(next) !== JSON.stringify(layout)) {
      fail(where + ': header shifted after ' + name + ' ' + JSON.stringify({ layout, next }))
    }
  }
  await toggle('Use ' + opposite + ' theme')
  await colours(page, where + ' classic ' + opposite)
  await toggle('Switch to Alpine')
  await page.reload({ waitUntil: 'networkidle' })
  if (!await page.evaluate(mode => document.documentElement.dataset.design === 'alpine' &&
    document.documentElement.dataset.theme === mode && getComputedStyle(document.documentElement).colorScheme === mode, opposite)) {
    fail(where + ': preferences did not persist')
  }
  await toggle('Use ' + initial + ' theme')
  await page.evaluate(() => window.scrollTo({ top: 0, behavior: 'instant' }))
}

try {
await checkHttp()
for (const scheme of ['dark', 'light']) {
  // Computer width.
  {
    const { context, page } = await open(scheme, { width: 1440, height: 900 }, { permissions: ['clipboard-read', 'clipboard-write'] })
    await page.goto(url + '/', { waitUntil: 'networkidle' })
    await colours(page, `${scheme} classic home`)
    if (shots) await page.screenshot({ path: `${shots}/classic-1440-${scheme}.png` })
    await chooseAlpine(page, scheme)
    await fonts(page, `${scheme} home`)
    await colours(page, `${scheme} home`)
    if (shots) await page.screenshot({ path: `${shots}/home-1440-${scheme}.png`, fullPage: true })
    if (shots && scheme === 'dark') await page.screenshot({ path: `${shots}/home-top-1440-${caseName}-${installer}.png` })
    await keyboard(page, `${scheme} home`)

    // Follow "Get started" (client-side navigation).
    await page.locator('header.bar').getByRole('link', { name: 'Get started', exact: true }).click()
    await page.waitForURL(url + INSTALL)
    await page.getByRole('heading', { level: 1, name: 'Install' }).waitFor()
    await page.goto(url + INSTALL, { waitUntil: 'networkidle' })
    await fonts(page, `${scheme} install`)
    await colours(page, `${scheme} install`)
    if (shots) await page.screenshot({ path: `${shots}/install-1440-${scheme}.png`, fullPage: true })
    if (shots && scheme === 'dark') await page.screenshot({ path: `${shots}/install-top-1440-${caseName}-${installer}.png` })
    await keyboard(page, `${scheme} install`)

    // /install.sh is served once the installer is on, and is not before.
    const script = await page.request.get(url + '/install.sh')
    if (installer === 'on' && script.status() !== 200) fail(`${scheme}: /install.sh answered ${script.status()}`)
    if (installer === 'off' && script.status() !== 404) fail(`${scheme}: /install.sh answered ${script.status()} with the installer off`)
    // /install.ps1 likewise with the macOS and Windows switch. `irm` reads it as text whatever its
    // content type (scripts/test-install.ps1 serves it as application/octet-stream).
    const ps1 = await page.request.get(url + '/install.ps1')
    if (everywhere && ps1.status() !== 200) fail(`${scheme}: /install.ps1 answered ${ps1.status()}`)
    if (!everywhere && ps1.status() !== 404) fail(`${scheme}: /install.ps1 answered ${ps1.status()} with macOS and Windows off`)

    // Copy button (a code block on Pair a browser, there in both positions).
    await page.goto(url + '/docs/get-started/pair-a-browser', { waitUntil: 'networkidle' })
    await page.locator('.code-block', { hasText: 'zerohead pair' }).first().locator('.copy').click()
    const copied = await page.evaluate(() => navigator.clipboard.readText())
    if (!copied.includes('zerohead pair')) fail(`${scheme}: the copy button copied ${JSON.stringify(copied)}`)

    // Search: Ctrl K opens it, typing finds pages, Enter follows a result, Escape closes it.
    await page.keyboard.press('Control+k')
    const input = page.getByPlaceholder('Search the docs')
    await input.waitFor()
    await input.fill('budget')
    const result = page.locator('[role="option"][href="/docs/using-zerohead/budgets-and-approvals"]')
    await result.waitFor()
    await page.waitForTimeout(600) // let the list settle (it re-sorts as results come in) and the box finish opening
    await colours(page, `${scheme} search open`)
    if (shots && scheme === 'dark') await page.screenshot({ path: `${shots}/search-1440-${scheme}.png` })
    await input.press('ArrowDown')
    await input.press('ArrowUp')
    await input.press('Enter')
    await page.waitForFunction(() => location.pathname === '/docs/using-zerohead/budgets-and-approvals')
    await page.goBack({ waitUntil: 'load' })
    await page.waitForURL(url + '/docs/get-started/pair-a-browser')
    await page.goForward({ waitUntil: 'load' })
    await page.getByRole('heading', { level: 1, name: 'Budgets and approvals' }).waitFor()
    await page.reload({ waitUntil: 'networkidle' })
    await page.keyboard.press('Control+k')
    await input.waitFor()
    await page.keyboard.press('Escape')
    await input.waitFor({ state: 'hidden' })

    // A second docs page through the tree.
    await page.goto(url + '/docs/using-zerohead/connectors', { waitUntil: 'networkidle' })
    await page.locator('.tree a', { hasText: 'Codex' }).click()
    await page.waitForURL(url + '/docs/agents/codex')
    await page.getByRole('heading', { level: 1, name: 'Codex' }).waitFor()
    await colours(page, `${scheme} codex`)
    await page.locator('.tree a', { hasText: 'Cursor' }).click()
    await page.waitForURL(url + '/docs/agents/cursor')
    await page.getByRole('heading', { level: 1, name: 'Cursor' }).waitFor()

    // The policy is enforced: an inline script it has no hash for does not run.
    await page.goto(url + '/', { waitUntil: 'networkidle' })
    expectViolation.on = true
    const probe = await page.evaluate(async () => {
      window.__cspExpect = true
      const blocked = new Promise(resolve => document.addEventListener('securitypolicyviolation', () => resolve(true), { once: true }))
      const script = document.createElement('script')
      script.textContent = 'window.__cspRan = true'
      document.head.append(script)
      const sawViolation = await Promise.race([blocked, new Promise(r => setTimeout(() => r(false), 1000))])
      window.__cspExpect = false
      return { ran: window.__cspRan === true, sawViolation }
    })
    expectViolation.on = false
    if (probe.ran || !probe.sawViolation) fail(`${scheme}: the policy did not block an inline script (ran ${probe.ran}, violation seen ${probe.sawViolation})`)

    // Cloudflare's analytics tag (seen on the live page) is allowed, and nothing else of its host is.
    // The scripts are stand-ins served by the browser's own route, with no real request.
    await page.route('https://static.cloudflareinsights.com/**', r => r.fulfill({ contentType: 'text/javascript', headers: { 'Access-Control-Allow-Origin': '*' }, body: 'window.beaconStandInRan = true' }))
    const loadScript = src => page.evaluate(src => new Promise((resolve) => {
      const script = document.createElement('script')
      script.type = 'module'
      script.crossOrigin = 'anonymous'
      script.src = src
      script.onload = () => resolve(true)
      script.onerror = () => resolve(false)
      document.head.append(script)
    }), src)
    expectBeacon.on = true
    if (!(await loadScript('https://static.cloudflareinsights.com/beacon.min.js/vTEST')) || !(await page.evaluate(() => window.beaconStandInRan))) fail(`${scheme}: the policy blocks Cloudflare's analytics script`)
    expectViolation.on = true
    await page.evaluate(() => { window.__cspExpect = true })
    if (await loadScript('https://static.cloudflareinsights.com/other.js')) fail(`${scheme}: the policy lets another script of Cloudflare's analytics host run`)
    await page.evaluate(() => { window.__cspExpect = false })
    expectViolation.on = false
    expectBeacon.on = false



    // /docs opens Install; an unknown address answers 404 with the 404 page.
    await page.goto(url + '/docs', { waitUntil: 'networkidle' })
    if (new URL(page.url()).pathname !== INSTALL) fail(`${scheme}: /docs went to ${page.url()}`)
    const res = await page.goto(url + missing, { waitUntil: 'networkidle' })
    if (res.status() !== 404) fail(`${scheme}: unknown address answered ${res.status()}`)
    if (!(await page.getByText('There is no page here.').isVisible())) fail(`${scheme}: the 404 page is missing its words`)
    await context.close()
  }

  // Phone width.
  {
    const { context, page } = await open(scheme, { width: 360, height: 780 }, { hasTouch: true, isMobile: true })
    await page.goto(url + '/', { waitUntil: 'networkidle' })
    await noSideScroll(page, `${scheme} 360 classic home`)
    if (shots) await page.screenshot({ path: `${shots}/classic-360-${scheme}.png` })
    await chooseAlpine(page, scheme + ' phone')
    await noSideScroll(page, `${scheme} 360 home`)
    if (shots) await page.screenshot({ path: `${shots}/home-360-${scheme}.png`, fullPage: true })
    if (shots && scheme === 'dark') await page.screenshot({ path: `${shots}/home-top-360-${caseName}-${installer}.png` })
    await page.goto(url + INSTALL, { waitUntil: 'networkidle' })
    await noSideScroll(page, `${scheme} 360 install`)
    if (shots) await page.screenshot({ path: `${shots}/install-360-${scheme}.png`, fullPage: true })
    if (shots && scheme === 'dark') await page.screenshot({ path: `${shots}/install-top-360-${caseName}-${installer}.png` })

    // Focus returns to the menu button: after Escape, and after a search opened from the menu.
    const menuButton = page.locator('.menu-btn')
    const focusedIsMenu = () => page.evaluate(() => document.activeElement?.classList.contains('menu-btn'))
    await menuButton.click()
    await page.locator('#site-menu a').first().focus()
    await page.keyboard.press('Escape')
    await page.locator('#site-menu').waitFor({ state: 'hidden' })
    if (!(await focusedIsMenu())) fail(`${scheme} 360: Escape on the menu did not return focus to the menu button`)
    await menuButton.click()
    await page.locator('#site-menu').getByRole('button', { name: 'Search the docs' }).click()
    await page.getByPlaceholder('Search the docs').waitFor()
    await page.keyboard.press('Escape')
    await page.getByPlaceholder('Search the docs').waitFor({ state: 'hidden' })
    await page.waitForTimeout(300)
    if (!(await focusedIsMenu())) fail(`${scheme} 360: closing search opened from the menu did not return focus to the menu button`)
    await page.getByRole('button', { name: 'Menu' }).click()
    await page.locator('#site-menu .tree a', { hasText: 'Pair a browser' }).click()
    await page.waitForURL(url + '/docs/get-started/pair-a-browser')
    await page.locator('#site-menu').waitFor({ state: 'hidden', timeout: 3000 }).catch(() => fail(`${scheme} 360: the menu stayed open after a link`))
    await noSideScroll(page, `${scheme} 360 pair`)
    await context.close()
  }
}

// The ridge stays local, and demo activity indicators respect reduced motion.
{
  const { context, page } = await open('dark', { width: 1440, height: 900 }, { reducedMotion: 'reduce' })
  await page.goto(url + '/', { waitUntil: 'networkidle' })
  const uiLayout = async () => ({
    header: await headerLayout(page),
    hero: await page.locator('.hero, .hero h1, .hero .acts, .hero .acts a').evaluateAll(elements =>
      elements.map(element => {
        const { x, y, width, height } = element.getBoundingClientRect()
        return [x, y, width, height]
      })),
  })
  for (const width of [320, 360, 375, 380, 381, 640, 641, 700, 701, 768, 1140, 1141, 1240, 1241, 1280, 1440]) {
    await page.setViewportSize({ width, height: 900 })
    await page.evaluate(() => document.fonts.ready)
    const classic = await uiLayout()
    if (classic.header.some(([x, , w]) => x < 0 || x + w > width)) fail('header overflows at ' + width)
    for (const name of ['Switch to Alpine', 'Use light theme', 'Switch to Classic', 'Use dark theme']) {
      await page.getByRole('button', { name }).click()
      const after = await uiLayout()
      if (JSON.stringify(after) !== JSON.stringify(classic)) {
        fail(`geometry changed at ${width}px after ${name}: ${JSON.stringify({ classic, after })}`)
      }
      await noSideScroll(page, `${width}px after ${name}`)
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 })
  await chooseAlpine(page, 'reduced motion')
  const hero = page.locator('.hero')
  const landscape = () => hero.evaluate(el => {
    const style = getComputedStyle(el, '::before')
    return { image: style.backgroundImage, filter: style.filter }
  })
  const alpine = await landscape()
  if (!alpine.image.includes('ridge') || alpine.filter !== 'none') fail('missing full-colour Alpine artwork')
  if (await hero.getByRole('link', { name: 'Try the sample inbox' }).getAttribute('href') !== '#stage') fail('missing workspace link')
  if (await page.locator('.platforms a').count() !== 6) fail('expected six agent guides')
  const moving = await page.evaluate(() => document.getAnimations().some(a => a.playState === 'running'))
  if (moving) fail('reduced motion: the home page still animates')
  await page.getByRole('button', { name: 'Switch to Classic' }).click()
  const classic = await landscape()
  if (classic.image !== alpine.image || !classic.filter.includes('grayscale')) fail('missing Classic stone artwork')
  await context.close()
}

await checkCanonicalPages()
await checkFirstPaint()
await checkDemos()
await checkInstallControls()
await checkSearchStates()
await measureBundle()
} catch (e) {
  fail(`stopped: ${e.message.split('\n')[0]} at ${e.stack.split('\n').find(l => l.includes('check.mjs'))?.trim()}`)
}

await browser.close()
await served.close()
if (failures.length) {
  console.error([...new Set(failures)].join('\n'))
  console.error(`\n${new Set(failures).size} failure(s).`)
  process.exitCode = 1
} else {
  console.log(`Browser checks passed (${caseName}, installer ${installer}, macOS and Windows ${everywhere ? 'on' : 'off'}). 50 canonical pages and 404 in four design/theme pairs, 16 header widths, ${scanned} files audited.`)
}

async function checkHttp() {
  for (const [path, location, code] of [
    ['/docs', INSTALL, 301], ['/docs/', INSTALL, 301],
    ['/docs/get-started/quickstart', INSTALL, 301],
    ['/docs/get-started/build-from-source', '/docs/contributing/build-from-source', 301],
    [INSTALL + '/', INSTALL, 307], [INSTALL + '.html', INSTALL, 307],
    ['/stats/', '/stats', 307], ['/404.html', '/404', 307],
  ]) {
    const response = await fetch(url + path, { redirect: 'manual' })
    assert.equal(response.status, code, path)
    assert.equal(response.headers.get('location'), location, path)
    await response.body?.cancel()
  }

  for (const [path, type] of [['/llms.txt', 'text/plain'], ['/llms-full.txt', 'text/plain'],
    ['/sitemap.xml', 'application/xml'], ['/robots.txt', 'text/plain'], ['/search.json', 'application/json']]) {
    const response = await fetch(url + path)
    assert.equal(response.status, 200, path)
    assert.match(response.headers.get('content-type'), new RegExp('^' + type), path)
    assert.ok((await response.text()).length, path)
  }

  for (const [path, status] of [['/?probe=1', 200], [INSTALL + '?probe=1', 200], ['/stats', 200], [missing, 404]]) {
    const response = await fetch(url + path)
    assert.equal(response.status, status, path)
    assert.equal(response.headers.get('content-security-policy'), policy, path)
    assert.equal(response.headers.get('x-zerohead-build'), buildId, path)
    if (status === 404) assert.equal(await response.text(), await readFile(join(output, '404.html'), 'utf8'))
    else await response.body?.cancel()
  }

  for (const path of ['/install.sh', '/install.ps1']) {
    const response = await fetch(url + path)
    const enabled = flags.scripts.includes(path)
    assert.equal(response.status, enabled ? 200 : 404, path)
    if (enabled) assert.deepEqual(Buffer.from(await response.arrayBuffer()), await readFile(join(output, path)))
    else await response.body?.cancel()
  }

  const latest = await fetch(url + '/download/latest/linux-x86_64', { method: 'HEAD' })
  assert.equal(latest.status, 200)
  assert.equal(latest.headers.get('cache-control'), 'public, max-age=300')
  const archive = url + '/download/releases/0.0.0/zerohead-0.0.0-linux-x86_64.tar.gz'
  const head = await fetch(archive, { method: 'HEAD' })
  assert.equal(head.status, 200)
  assert.equal(head.headers.get('cache-control'), 'public, max-age=31536000, immutable')
  const range = await fetch(archive, { headers: { range: 'bytes=2-5', 'x-zerohead-check': '1' } })
  assert.equal(range.status, 206)
  assert.equal(range.headers.get('content-range'), 'bytes 2-5/10')
  assert.equal(await range.text(), '2345')
  assert.equal((await fetch(archive, { method: 'POST' })).status, 405)
  assert.equal((await fetch(url + '/download/missing')).status, 404)
  const stats = async () => {
    const response = await fetch(url + '/api/stats')
    assert.equal(response.status, 200)
    assert.notEqual(response.headers.get('cache-control'), 'no-store', 'D1 fallback')
    const { total, installs, updates } = await response.json()
    return [total, installs, updates]
  }
  assert.deepEqual(await stats(), [45, 21, 24])
  const download = await fetch(archive)
  assert.equal(download.status, 200)
  assert.equal(await download.text(), '0123456789')
  for (let i = 0; ; i++) {
    const totals = await stats()
    if (totals[0] === 46 || i === 15) { assert.deepEqual(totals, [46, 22, 24]); break }
    await new Promise(resolve => setTimeout(resolve, 100))
  }
  console.log('Wrangler: redirects, file MIME types, CSP, installer bytes, R2 range and D1 45 → 46 downloads verified.')
}

async function checkCanonicalPages() {
  for (const scheme of ['dark', 'light']) {
    for (const design of ['classic', 'alpine']) {
      const { context, page } = await open(scheme, { width: 1440, height: 900 }, { reducedMotion: 'reduce' })
      await context.addInitScript(({ design, scheme }) => {
        localStorage.setItem('zerohead.theme', scheme)
        if (design === 'alpine') localStorage.setItem('zerohead.design', design)
      }, { design, scheme })
      for (const path of [...pagesOfBuild, '/404']) {
        const response = await page.goto(url + path, { waitUntil: 'load' })
        assert.equal(response.status(), 200, path)
        assert.equal(response.headers()['content-security-policy'], policy, path)
        assert.equal(await page.getByRole('heading', { level: 1 }).count(), 1, path)
        await page.waitForFunction(() => Boolean(window.next))
      }
      await context.close()
    }
  }

  const context = await browser.newContext({ javaScriptEnabled: false })
  const page = await context.newPage()
  const fragment = '/docs/using-zerohead/companies-and-agents#archive-restore-and-delete'
  await page.goto(url + fragment)
  assert.equal(await page.locator('#archive-restore-and-delete').innerText(), 'Archive, restore and delete')
  assert.equal(await page.getByRole('navigation', { name: 'Docs' }).isVisible(), true)
  await context.close()
}

async function checkFirstPaint() {
  for (const scheme of ['dark', 'light']) {
    const saved = scheme === 'dark' ? 'light' : 'dark'
    const { context, page } = await open(scheme, { width: 360, height: 780 }, { reducedMotion: 'reduce' })
    await context.addInitScript(saved => {
      localStorage.setItem('zerohead.design', 'alpine')
      localStorage.setItem('zerohead.theme', saved)
    }, saved)
    let resume
    const bundles = new Promise(resolve => { resume = resolve })
    await page.route('**/_next/**/*.js', async route => {
      await bundles
      await route.continue()
    })
    try {
      for (const path of ['/', INSTALL, '/changelog', missing]) {
        await page.goto(url + path, { waitUntil: 'commit' })
        await page.getByRole('heading', { level: 1 }).waitFor()
        await page.waitForFunction(saved => document.documentElement.dataset.design === 'alpine' &&
          getComputedStyle(document.documentElement).colorScheme === saved &&
          performance.getEntriesByName('first-contentful-paint').length === 1, saved)
      }
    } finally {
      resume()
      await page.unrouteAll({ behavior: 'wait' })
      await context.close()
    }
  }

  const { context, page } = await open('light', { width: 360, height: 780 }, { reducedMotion: 'reduce' })
  await context.addInitScript(() => {
    Object.defineProperty(window, 'localStorage', { get: () => { throw new DOMException('Blocked', 'SecurityError') } })
  })
  await page.goto(url + '/', { waitUntil: 'networkidle' })
  const appearance = () => page.evaluate(() => [
    document.documentElement.dataset.design ?? 'classic', getComputedStyle(document.documentElement).colorScheme,
  ])
  assert.deepEqual(await appearance(), ['classic', 'light'])
  await page.getByRole('button', { name: 'Switch to Alpine' }).click()
  await page.getByRole('button', { name: 'Use dark theme' }).click()
  assert.deepEqual(await appearance(), ['alpine', 'dark'])
  await page.reload({ waitUntil: 'networkidle' })
  assert.deepEqual(await appearance(), ['classic', 'light'])
  await context.close()
}

async function checkDemos() {
  const { context, page } = await open('dark', { width: 1440, height: 900 }, { reducedMotion: 'reduce' })
  await page.goto(url + '/', { waitUntil: 'networkidle' })
  const click = (selector, name) => page.locator(selector).getByRole('button', { name, exact: true }).click()
  const visible = async (selector, text) => assert.ok(await page.locator(selector).getByText(text).first().isVisible(), text)
  const stage = '#stage'
  await click(stage, 'Approve & send')
  await visible(stage, 'Approved — sent via Gmail connector.')
  await click(stage, '7 days (ship in v2.4)')
  await visible(stage, '0 items waiting on you')
  await click(stage, 'Reset demo')
  await click(stage, 'Reject')
  await visible(stage, 'Rejected — Nadia stopped without sending.')
  await click(stage, '30 days (add migration)')
  await visible(stage, 'Mira resumed Task #48.')
  await page.locator(stage).getByRole('button', { name: /Running now/ }).click()
  await visible(stage, 'Running webhook retry integration tests')
  await click(stage, 'Team & Delegation')
  await visible(stage, 'Shared git memory')
  await page.locator(stage).getByRole('button', { name: /Needs you/ }).click()
  await click(stage, 'Reset demo')
  await visible(stage, '2 items waiting on you')

  for (const [selector, steps] of [
    ['#teams', [
      ['Mark #48 and 2 subtasks as done', 'Marked #48, #49, and #50 done'],
      ['Reset', '1 decision reported up'],
      ['Git memory', 'memory.git'],
      ['Undo', 'Ready to restore'],
      ['Restore', '7-day payload retention policy'],
      ['Not helpful', 'Flagged for next weekly reflection'],
      ['Helpful', 'Kept in Engineering prompt context'],
      ['Delegation', 'Ship v2.4 webhook retry queue'],
    ]],
    ['#guardrails', [
      ['Fallback chain', 'Fallback #1: Antigravity'],
      ['No auto-retry', 'Stopped — 0 automatic retries'],
      ['Fail-closed budget', 'Cap check simulation'],
    ]],
    ['#local', [
      ['zerohead tui', '[a] Approve [r] Reject'],
      ['Standalone Chat', 'Zero companies required'],
      ['Phone Connect', 'End-to-end encrypted'],
      ['Approve & send', 'Approved from phone — sent via Gmail.'],
      ['Reset', 'Send reply to acme-ops@customer.example'],
      ['Reject', 'Rejected from phone'],
      ['Web app', '127.0.0.1'],
    ]],
    ['#integrations', [
      ['Scheduled Routine', 'Weekdays 08:30'],
      ['Chat Bridge', '@Mira add 7-day payload retention'],
      ['Event Trigger', 'Issue #312 opened'],
    ]],
  ]) {
    for (const [label, text] of steps) {
      await click(selector, label)
      await visible(selector, text)
    }
  }
  const faq = page.locator('#faq details').first()
  await faq.locator('summary').click()
  assert.equal(await faq.evaluate(element => element.open), true)
  await faq.locator('summary').click()
  assert.equal(await faq.evaluate(element => element.open), false)
  if (flags.ready) await visible('.trust-strip', '46 downloads')
  await page.goto(url + '/stats', { waitUntil: 'networkidle' })
  await visible('.stats-summary', '46')
  await visible('.stats-summary', '22')
  assert.ok(await page.locator('.stats-chart rect').count())
  await context.close()
}

async function checkInstallControls() {
  if (!flags.ready) return
  const linux = 'curl -fsSL https://zerohead.app/install.sh | sh'
  const windows = 'irm https://zerohead.app/install.ps1 | iex'
  for (const [platform, clientPlatform, expected] of [
    ['Windows', 'Windows', everywhere ? windows : linux],
    ['Macintosh', 'macOS', linux], ['Android', 'Android', linux], ['X11; Linux x86_64', 'Linux', linux],
  ]) {
    const { context, page } = await open('dark', { width: 360, height: 780 }, {
      permissions: ['clipboard-read', 'clipboard-write'],
      userAgent: `Mozilla/5.0 (${platform})`,
    })
    await context.addInitScript(clientPlatform => {
      Object.defineProperty(navigator, 'userAgentData', { value: { platform: clientPlatform } })
    }, clientPlatform)
    try {
      await page.goto(url + '/', { waitUntil: 'networkidle' })
      const leading = page.locator('.hero-install > .hero-code-block')
      assert.equal(await leading.locator('pre').textContent(), expected, platform)
      if (everywhere) {
        const fold = page.locator('.other-systems')
        assert.equal(await fold.evaluate(details => details.open), false, platform)
        await fold.locator('summary').click()
        assert.equal(await fold.locator('pre').textContent(), expected === windows ? linux : windows)
        assert.ok(await page.locator('.trust-strip a[href="/install.ps1"]').isVisible())
      }
      assert.ok(await page.locator('.trust-strip a[href="/install.sh"]').isVisible())
      if (platform === 'Windows') {
        const copy = leading.getByRole('button', { name: /^Copy .*install command$/ })
        await copy.click()
        assert.equal(await page.evaluate(() => navigator.clipboard.readText()), expected)
        await leading.getByRole('button', { name: /^Copied / }).waitFor()
        await copy.waitFor({ timeout: 3000 })
      }
    } finally {
      await context.close()
    }
  }
}

async function checkSearchStates() {
  const { context, page } = await open('light', { width: 1440, height: 900 }, { reducedMotion: 'reduce' })
  try {
    let requests = 0
    await page.route('**/search.json', route => {
      requests++
      return requests === 1 ? route.fulfill({ status: 200, body: 'unavailable' }) : route.continue()
    })
    await page.goto(url + '/docs/get-started/pair-a-browser', { waitUntil: 'networkidle' })
    assert.equal(requests, 0)
    const opener = page.getByRole('button', { name: 'Search the docs', exact: true })
    await opener.click()
    await page.getByRole('button', { name: 'Try again' }).click()
    const input = page.getByPlaceholder('Search the docs')
    await input.fill('zzzznomatchingsectionzzzz')
    await page.getByText('No results found.').waitFor()
    await input.fill('pair the first browser')
    const section = page.locator('[role="option"][href="/docs/get-started/pair-a-browser#pair-the-first-browser"]')
    await section.click()
    await page.waitForURL('**/pair-a-browser#pair-the-first-browser')
    await page.getByRole('dialog').waitFor({ state: 'hidden' })
    await page.keyboard.press('Meta+k')
    await input.waitFor()
    assert.equal(requests, 2)
    await page.keyboard.press('Escape')
    await page.getByRole('dialog').waitFor({ state: 'hidden' })
    assert.equal(await opener.evaluate(button => document.activeElement === button), true)
  } finally {
    await context.close()
  }
}

async function measureBundle() {
  const results = []
  for (const path of ['/', '/docs/using-zerohead/composio', '/changelog', '/404']) {
    const context = await browser.newContext()
    const page = await context.newPage()
    let requests = 0
    page.on('request', () => { requests++ })
    await page.goto(url + path, { waitUntil: 'networkidle' })
    const sizes = await page.evaluate(() => {
      const js = performance.getEntriesByType('resource').filter(entry => new URL(entry.name).pathname.endsWith('.js'))
      return {
        jsRequests: js.length,
        jsEncodedBodyBytes: js.reduce((total, entry) => total + entry.encodedBodySize, 0),
        jsTransferBytes: js.reduce((total, entry) => total + entry.transferSize, 0),
      }
    })
    results.push({ path, requests, ...sizes })
    await context.close()
  }
  if (shots) await writeFile(join(shots, 'browser-metrics.json'), JSON.stringify(results, null, 2) + '\n')
  console.table(results)
}
