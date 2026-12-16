// Browser checks of the generated site, run locally after `pnpm generate` (not in CI: it needs
// Playwright's Chromium, `pnpm exec playwright install chromium`).
//
//   node scripts/check.mjs [screenshot folder]
//
// Serves .output/public as Cloudflare would, headers included (`wrangler dev --local`, which reads
// wrangler.jsonc, _redirects and the _headers that `pnpm generate` wrote) and, in dark and light:
// - opens the home page and two docs pages, follows a link, opens search (Ctrl K), types, follows a
//   result, closes it with Escape, presses a copy button and opens the phone menu; fails on any
//   request to another address, any same-origin request that fails, any console error and any
//   Content-Security-Policy violation (a securitypolicyviolation event); opens every generated page
//   with that listener on; checks every page that answers has the policy header, the one _headers
//   holds, that the policy blocks an inline script it has no hash for, lets through a script tag shaped
//   like the one Cloudflare injects (beacon.min.js/v<version>, answered by a stand-in) and blocks
//   any other script of that host;
// - checks the three fonts loaded from the site itself (the code font where code is shown);
// - checks every colour on screen (search open too) is one of the design tokens;
// - tabs through the home page and a docs page: every link and button is reached, with a ring;
// - checks the workspace demo stands still under reduced motion, an unknown address answers 404,
//   /docs opens Install, and nothing scrolls sideways at 360 px;
// - checks every corner on screen is a corner token;
// - checks the words follow NUXT_PUBLIC_REPO_URL, read from the build: no file of the build (pages,
//   payloads, content dumps, scripts) holds the sentences of the words file not in use; empty, a
//   notice on every docs page and no clone command or GitHub link; set, the GitHub links and the
//   clone command on Build from source;
// - checks the words follow the installer switch (content/installer.yml), read from the build: off,
//   no file of the build mentions /install.sh or curl -fsSL, or holds the words of content/install/ready.yml, and
//   /install.sh is not served; on, the command is on the home page and the Install page, and
//   /install.sh is served as public/install.sh; either way, no page outside Contributing shows a
//   build command (cargo, pnpm, git clone);
// - checks the words follow the macOS and Windows switch (macos_windows in content/installer.yml):
//   off, no file of the build mentions /install.ps1 or irm, or holds the words of the install files
//   not in use, and /install.ps1 is not served; on, the Windows command is on the home page and the
//   Install page, and /install.ps1 is served as public/install.ps1;
// - on the phone, Escape and a search opened from the menu return focus to the menu button;
// - with a folder given, saves screenshots of the home page (full) and Install at
//   1440x900 and 360x780, and of the top of both, dark, ending -private or -public.
import { mkdir, readFile, readdir } from 'node:fs/promises'
import { join } from 'node:path'
import { gunzipSync } from 'node:zlib'
import { spawn } from 'node:child_process'
import { createServer } from 'node:net'
import { chromium } from 'playwright'

// The only colours allowed on screen: the values of the custom properties design/tokens.css declares.
const tokenNames = [...new Set([...(await readFile('node_modules/@zerohead/design/tokens.css', 'utf8'))
  .matchAll(/(--[\w-]+)\s*:/g)].map(m => m[1]))]
const shots = process.argv[2]
if (shots) await mkdir(shots, { recursive: true })

// wrangler dev --local in its own process group, stopped by that group's id (never by name).
const freePort = () => new Promise((resolve, reject) => {
  const s = createServer().listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)) })
  s.on('error', reject)
})
const port = await freePort()
const wrangler = spawn('node_modules/.bin/wrangler', ['dev', '--local', '--ip', '127.0.0.1', '--port', String(port)], { detached: true, stdio: ['ignore', 'pipe', 'pipe'] })
let wranglerLog = ''
wrangler.stdout.on('data', d => { wranglerLog += d })
wrangler.stderr.on('data', d => { wranglerLog += d })
const stopWrangler = () => { try { process.kill(-wrangler.pid) } catch {} }
process.on('exit', stopWrangler)
const url = `http://127.0.0.1:${port}`
for (let i = 0; ; i++) {
  if (i === 120) { stopWrangler(); console.error(`wrangler dev did not answer:\n${wranglerLog}`); process.exit(1) }
  if (await fetch(url + '/favicon.svg').then(r => r.ok, () => false)) break
  await new Promise(r => setTimeout(r, 500))
}
const origin = new URL(url).origin
const headersFile = await readFile('.output/public/_headers', 'utf8')
const expectedPolicy = (headersFile.match(/^\s*Content-Security-Policy:\s*(.+)$/m) ?? [])[1]
if (!expectedPolicy) { stopWrangler(); console.error('.output/public/_headers has no Content-Security-Policy (pnpm generate writes it)'); process.exit(1) }
const browser = await chromium.launch()
const failures = []
const fail = msg => failures.push(msg)
const INSTALL = '/docs/get-started/install'
const COMMAND = 'curl -fsSL https://zerohead.app/install.sh | sh'
const WINDOWS_COMMAND = 'irm https://zerohead.app/install.ps1 | iex'

// The address of every generated page (the 404 page is opened separately, by an unknown address).
const pagesOfBuild = []
{
  const walk = async (dir) => {
    for (const e of await readdir(dir, { withFileTypes: true })) {
      const p = join(dir, e.name)
      if (e.isDirectory()) await walk(p)
      else if (e.name.endsWith('.html') && !['200.html', '404.html', 'docs.html'].includes(p.replace('.output/public/', ''))) {
        pagesOfBuild.push('/' + p.replace('.output/public/', '').replace(/(^|\/)index\.html$/, '').replace(/\.html$/, ''))
      }
    }
  }
  await walk('.output/public')
  pagesOfBuild.sort()
}

// Which build this is: the public repository address as the pages carry it.
const indexHtml = await readFile('.output/public/index.html', 'utf8')
const repoUrl = (indexHtml.match(/repoUrl:"([^"]*)"/) ?? [, ''])[1]
const caseName = repoUrl ? 'public' : 'private'
{
  // Every file of the build, not only the pages: the payloads and content dumps the browser downloads
  // would carry the words of the case not in use if they ever reached the build.
  const files = []
  const walk = async (dir) => {
    for (const e of await readdir(dir, { withFileTypes: true })) {
      const p = join(dir, e.name)
      if (e.isDirectory()) await walk(p)
      else files.push(p)
    }
  }
  await walk('.output/public')
  // The sentences of the words file this build must not contain: every value of the other file
  // (content/source/), plus the clone command and a link to a repository in a private build.
  const unused = await readFile(`content/source/${repoUrl ? 'private' : 'public'}.yml`, 'utf8')
  const banned = [...unused.matchAll(/^\s*\w+:\s*(.+)$/gm)]
    .map(m => m[1].trim().replace(/^["']|["']$/g, ''))
    .filter(v => v.length > 20)
  if (!repoUrl) banned.push('Free and open source', 'git clone', 'https://github.com/')
  else banned.push('not public yet')
  // Skipped: the SQLite WASM helper Nuxt Content ships (_nuxt/sqlite3-opfs-async-proxy.*.js) is
  // third-party code that names its own project's address on GitHub; it holds none of our words.
  const thirdParty = name => /^_nuxt\/sqlite3-opfs-async-proxy\.[\w-]+\.js$/.test(name)
  for (const p of files) {
    const name = p.replace('.output/public/', '')
    let text = await readFile(p, 'latin1')
    // Nuxt Content's dumps (__nuxt_content/<collection>/sql_dump.txt) are gzip in base64: search
    // what they hold, not their encoding.
    if (text.startsWith('H4sI')) text = gunzipSync(Buffer.from(text.trim(), 'base64')).toString('utf8')
    for (const phrase of banned) {
      if (phrase === 'https://github.com/' && thirdParty(name)) continue
      if (text.includes(phrase)) fail(`${caseName}: ${name} contains "${phrase}"`)
    }
  }

  // What each case must show.
  const NOTICE = 'The source is not public yet. It will be published under MIT. The pages under Contributing'
  for (const p of files.filter(f => f.endsWith('.html') && f.startsWith('.output/public/docs/'))) {
    const html = await readFile(p, 'utf8')
    const name = p.replace('.output/public/', '')
    if (!repoUrl && !html.includes(NOTICE)) fail(`private: ${name} has no notice`)
    if (repoUrl && !html.includes(`href="${repoUrl}"`)) fail(`public: ${name} has no GitHub link`)
  }
  // With the installer out, the closing section includes the install commands;
  // the docs' notice above still says the source is not public.
  const homeHasCommand = indexHtml.includes('https://zerohead.app/install.sh')
  if (!repoUrl && !homeHasCommand && !indexHtml.includes('The source is not public yet. It will be published under MIT.')) fail('private: the home page has no "not public yet" status')
  if (repoUrl && !indexHtml.includes('Free and open source under MIT.')) fail('public: the home page has no "Free and open source" status')
  if (repoUrl) {
    for (const page of ['docs/contributing/build-from-source.html']) {
      if (!(await readFile(`.output/public/${page}`, 'utf8')).includes(`git clone ${repoUrl.replace(/\/$/, '')}.git`)) fail(`public: ${page} has no clone command with the address`)
    }
  }
}

// Which installer position this build is in: the command on the home page means on, and the
// Windows command there means macOS and Windows are on too (content/installer.yml).
const installer = indexHtml.includes(COMMAND) ? 'on' : 'off'
const everywhere = indexHtml.includes(WINDOWS_COMMAND)
const inUse = installer === 'off' ? 'coming' : everywhere ? 'ready-everywhere' : 'ready'
{
  const files = []
  const walk = async (dir) => {
    for (const e of await readdir(dir, { withFileTypes: true })) {
      const p = join(dir, e.name)
      if (e.isDirectory()) await walk(p)
      else files.push(p)
    }
  }
  await walk('.output/public')
  // The sentences of the install words not in use (not their link addresses, which they share,
  // nor a sentence the words in use say too).
  const sentences = text => [...text.matchAll(/^[\s-]*\w+:\s*(.+)$/gm)]
    .map(m => m[1].trim().replace(/^["']|["']$/g, ''))
    .filter(v => v.length > 20 && !v.startsWith('/'))
  const used = new Set(sentences(await readFile(`content/install/${inUse}.yml`, 'utf8')))
  const banned = []
  for (const other of ['coming', 'ready', 'ready-everywhere'].filter(f => f !== inUse)) {
    banned.push(...sentences(await readFile(`content/install/${other}.yml`, 'utf8')).filter(v => !used.has(v)))
  }
  if (installer === 'off') banned.push('/install.sh', 'curl -fsSL')
  if (!everywhere) banned.push('/install.ps1', 'irm https://zerohead.app')
  for (const p of files) {
    const name = p.replace('.output/public/', '')
    let text = await readFile(p, 'latin1')
    if (text.startsWith('H4sI')) text = gunzipSync(Buffer.from(text.trim(), 'base64')).toString('utf8')
    for (const phrase of banned) {
      if (text.includes(phrase)) fail(`installer ${installer}: ${name} contains "${phrase}"`)
    }
    // No build command on the user's path: every page outside Contributing.
    if (name.endsWith('.html') && !name.startsWith('docs/contributing/')) {
      const shown = text.replace(/<script[\s\S]*?<\/script>/g, '')
      for (const command of ['cargo ', 'pnpm ', 'git clone', 'rustup ']) {
        if (shown.includes(command)) fail(`installer ${installer}: ${name} shows a build command ("${command.trim()}")`)
      }
    }
  }
  const served = files.includes('.output/public/install.sh')
  if (installer === 'off' && served) fail('installer off: the build serves /install.sh')
  if (installer === 'on') {
    if (!served) fail('installer on: the build does not serve /install.sh')
    else if (await readFile('.output/public/install.sh', 'utf8') !== await readFile('public/install.sh', 'utf8')) fail('installer on: /install.sh is not public/install.sh')
    if (!(await readFile('.output/public/docs/get-started/install.html', 'utf8')).includes(COMMAND)) fail('installer on: the Install page has no install command')
  }
  const servedPs1 = files.includes('.output/public/install.ps1')
  if (!everywhere && servedPs1) fail('macOS and Windows off: the build serves /install.ps1')
  if (everywhere) {
    if (!servedPs1) fail('macOS and Windows on: the build does not serve /install.ps1')
    else if (await readFile('.output/public/install.ps1', 'utf8') !== await readFile('public/install.ps1', 'utf8')) fail('macOS and Windows on: /install.ps1 is not public/install.ps1')
    if (!(await readFile('.output/public/docs/get-started/install.html', 'utf8')).includes(WINDOWS_COMMAND)) fail('macOS and Windows on: the Install page has no Windows command')
  }
}

// Set while the policy probe breaks the policy on purpose (its console error is expected).
const expectViolation = { on: false }
// Set while the beacon probe loads a stand-in for Cloudflare's script (a request to another address).
const expectBeacon = { on: false }

async function open(scheme, viewport = { width: 1440, height: 900 }, extra = {}) {
  const context = await browser.newContext({ colorScheme: scheme, viewport, ...extra })
  const page = await context.newPage()
  const label = `${scheme} ${viewport.width}`
  page.on('console', m => m.type() === 'error' && !page.url().includes('/no-such-page') && !expectViolation.on && fail(`[${label}] console error on ${page.url()}: ${m.text()}`))
  page.on('pageerror', e => fail(`[${label}] page error on ${page.url()}: ${e.message}`))
  page.on('request', r => {
    const u = new URL(r.url())
    if (!['data:', 'blob:'].includes(u.protocol) && u.origin !== origin && !(expectBeacon.on && u.hostname === 'static.cloudflareinsights.com')) fail(`[${label}] request to another address: ${r.url()}`)
    if (/sql_dump|\.wasm/.test(u.pathname)) fail(`[${label}] the browser loaded the content database: ${u.pathname}`)
  })
  page.on('response', r => {
    if (r.status() >= 400 && !r.url().includes('/no-such-page')) fail(`[${label}] ${r.status()} for ${r.url()}`)
    // Every page the site answers, the 404 page included, carries the policy.
    if (new URL(r.url()).origin === origin && (r.headers()['content-type'] ?? '').startsWith('text/html')
      && r.headers()['content-security-policy'] !== expectedPolicy) {
      fail(`[${label}] ${r.status()} for ${r.url()} has the wrong Content-Security-Policy: ${r.headers()['content-security-policy']}`)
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
    await page.getByRole('link', { name: 'Get started' }).first().click()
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
    const result = page.locator('[role="option"]', { hasText: /^Budgets and approvals/ }).first()
    await result.waitFor()
    await page.waitForTimeout(600) // let the list settle (it re-sorts as results come in) and the box finish opening
    await colours(page, `${scheme} search open`)
    if (shots && scheme === 'dark') await page.screenshot({ path: `${shots}/search-1440-${scheme}.png` })
    await result.click()
    await page.waitForFunction(() => location.pathname === '/docs/using-zerohead/budgets-and-approvals')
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
    await page.route('https://static.cloudflareinsights.com/**', r => r.fulfill({ contentType: 'text/javascript', body: '' }))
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
    if (!(await loadScript('https://static.cloudflareinsights.com/beacon.min.js/vTEST'))) fail(`${scheme}: the policy blocks Cloudflare's analytics script`)
    expectViolation.on = true
    await page.evaluate(() => { window.__cspExpect = true })
    if (await loadScript('https://static.cloudflareinsights.com/other.js')) fail(`${scheme}: the policy lets another script of Cloudflare's analytics host run`)
    await page.evaluate(() => { window.__cspExpect = false })
    expectViolation.on = false
    expectBeacon.on = false

    // Every generated page, with the violation listener on (the pages above are only a sample).
    for (const route of pagesOfBuild) {
      const res = await page.goto(url + route, { waitUntil: 'networkidle' })
      if (res.status() !== 200) fail(`${scheme}: ${route} answered ${res.status()}`)
    }

    // /docs opens Install; an unknown address answers 404 with the 404 page.
    await page.goto(url + '/docs', { waitUntil: 'networkidle' })
    if (new URL(page.url()).pathname !== INSTALL) fail(`${scheme}: /docs went to ${page.url()}`)
    const res = await page.goto(url + '/no-such-page', { waitUntil: 'networkidle' })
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
  for (const width of [320, 375, 768, 1141, 1280]) {
    await page.setViewportSize({ width, height: width === 375 ? 812 : 900 })
    const classic = await headerLayout(page)
    if (classic.some(([x, , w]) => x < 0 || x + w > width)) fail('header overflows at ' + width)
    if (shots) await page.screenshot({ path: `${shots}/classic-${width}.png` })
    await page.getByRole('button', { name: 'Switch to Alpine' }).click()
    if (JSON.stringify(await headerLayout(page)) !== JSON.stringify(classic)) fail('header moved at ' + width)
    if (shots) await page.screenshot({ path: `${shots}/alpine-${width}.png` })
    await page.getByRole('button', { name: 'Switch to Classic' }).click()
    if (JSON.stringify(await headerLayout(page)) !== JSON.stringify(classic)) fail('header moved on return at ' + width)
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

} catch (e) {
  fail(`stopped: ${e.message.split('\n')[0]} at ${e.stack.split('\n').find(l => l.includes('check.mjs'))?.trim()}`)
}

await browser.close()
stopWrangler()
if (failures.length) {
  console.error([...new Set(failures)].join('\n'))
  console.error(`\n${new Set(failures).size} failure(s).`)
  process.exit(1)
}
console.log(`Browser checks passed (${caseName} build, installer ${installer}, macOS and Windows ${everywhere ? 'on' : 'off'}): no other address, no console errors, tokens only, keyboard, search, 404, phone, wording, install.sh, install.ps1.`)
