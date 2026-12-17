// Compare the public contracts of two static exports.
import { createHash } from 'node:crypto'
import { readFile, readdir } from 'node:fs/promises'
import { join, sep } from 'node:path'
import { pathToFileURL } from 'node:url'
import { diff } from 'node:util'
import { parse } from 'parse5'

const feeds = ['llms.txt', 'llms-full.txt', 'sitemap.xml', 'robots.txt']
const ignoredHtml = new Set(['200.html', '_not-found.html'])
const excluded = new Set(['script', 'style', 'template', 'noscript', 'svg'])
const blocks = new Set(['article', 'blockquote', 'dd', 'div', 'dl', 'dt', 'figcaption',
  'figure', 'footer', 'header', 'hr', 'li', 'main', 'nav', 'ol', 'p', 'pre',
  'section', 'table', 'td', 'th', 'tr', 'ul', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6'])
const attrs = node => Object.fromEntries((node.attrs ?? []).map(a => [a.name, a.value]))
const children = node => node?.childNodes ?? []
const raw = node => node.nodeName === '#text' ? node.value : children(node).map(raw).join('')
const normalize = value => value.replace(/[\t\n\f\r ]+/g, ' ').trim()
function visible(node) {
  const a = attrs(node)
  return !excluded.has(node.tagName) && !Object.hasOwn(a, 'hidden') &&
    (node.tagName !== 'dialog' || Object.hasOwn(a, 'open'))
}

function* elements(node, filter = () => true) {
  if (!filter(node)) return
  if (node.tagName) yield node
  for (const child of children(node)) yield* elements(child, filter)
}

function visibleText(node) {
  if (!visible(node)) return ''
  if (node.nodeName === '#text') return node.value.replace(/[\t\n\f\r ]+/g, ' ')
  if (node.tagName === 'br') return '\n'
  const text = children(node).map(visibleText).join('')
  return blocks.has(node.tagName) ? `\n${text}\n` : text
}

function stable(value) {
  if (Array.isArray(value)) return value.map(stable)
  if (value && typeof value === 'object') {
    return Object.fromEntries(Object.keys(value).sort().map(key => [key, stable(value[key])]))
  }
  return value
}

function routeOf(file) {
  if (file === 'index.html') return '/'
  return '/' + file.replace(/(?:\/index)?\.html$/, '')
}

async function readOptional(dir, file) {
  try {
    return await readFile(join(dir, file), 'utf8')
  } catch (error) {
    if (error.code === 'ENOENT') return undefined
    throw error
  }
}

function redirectsFrom(source) {
  const redirects = new Map()
  for (const line of source.split(/\r?\n/)) {
    if (!line.trim() || line.trimStart().startsWith('#')) continue
    const [from, to, status = '302'] = line.trim().split(/\s+/)
    if (!from || !to || redirects.has(from)) throw new Error(`Invalid or repeated redirect: ${line}`)
    redirects.set(from, { to, status })
  }
  return redirects
}

function pageContract(document) {
  const nodes = [...elements(document)]
  const head = [...elements(nodes.find(node => node.tagName === 'head') ?? {})]
  const body = nodes.find(node => node.tagName === 'body')
  const shown = [...elements(body ?? {}, visible)]
  const main = shown.find(node => node.tagName === 'main') ?? body ?? {}
  const links = node => [...elements(node, visible)]
    .filter(link => link.tagName === 'a' && Object.hasOwn(attrs(link), 'href'))
    .map(link => {
      const a = attrs(link)
      return { href: a.href, text: normalize(visibleText(link)), label: a['aria-label'], current: a['aria-current'] }
    })

  return {
    headings: shown.filter(node => /^h[1-6]$/.test(node.tagName)).map(node => ({
      level: node.tagName, id: attrs(node).id, text: normalize(visibleText(node)),
    })),
    anchors: [...elements(main, visible)].map(node => attrs(node).id).filter(Boolean).sort(),
    navigation: shown.filter(node => ['nav', 'header', 'footer'].includes(node.tagName)).map(node => ({
      region: node.tagName, label: attrs(node)['aria-label'], links: links(node),
    })),
    contentLinks: links(main),
    text: visibleText(main).split('\n').map(normalize).filter(Boolean),
    code: [...elements(main, visible)].filter(node => node.tagName === 'pre').map(node => {
      const code = children(node).find(child => child.tagName === 'code')
      return { text: raw(code ?? node) }
    }),
    head: head.filter(node => ['title', 'meta'].includes(node.tagName) ||
      (node.tagName === 'link' && attrs(node).rel === 'canonical')).map(node => ({
      tag: node.tagName, ...attrs(node), ...(node.tagName === 'title' && { text: raw(node) }),
    })).map(stable).sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b))),
    jsonLd: nodes.filter(node => node.tagName === 'script' && attrs(node).type?.toLowerCase() === 'application/ld+json')
      .map(node => stable(JSON.parse(raw(node)))),
  }
}

export async function capture(dir) {
  const redirects = redirectsFrom(await readOptional(dir, '_redirects') ?? '')
  const pages = new Map()
  const files = (await readdir(dir, { recursive: true })).sort()
  for (const file of files) {
    const path = file.split(sep).join('/')
    if (!path.endsWith('.html') || ignoredHtml.has(path)) continue
    const route = routeOf(path)
    let document
    try {
      document = parse(await readFile(join(dir, file), 'utf8'))
      const refresh = [...elements(document)].find(node => node.tagName === 'meta' &&
        attrs(node)['http-equiv']?.toLowerCase() === 'refresh')
      if (refresh) {
        const to = attrs(refresh).content?.match(/^\s*\d+\s*;\s*url\s*=\s*(.+)$/i)?.[1]
        if (!to) throw new Error('Invalid HTML refresh redirect')
        if (!redirects.has(route)) redirects.set(route, { to, status: 'html-refresh' })
        else if (redirects.get(route).to !== to) throw new Error('HTML refresh and _redirects disagree')
      } else {
        if (pages.has(route)) throw new Error(`Duplicate route ${route}`)
        pages.set(route, pageContract(document))
      }
    } catch (error) {
      throw new Error(`${join(dir, file)}: ${error.message}`, { cause: error })
    }
  }

  const search = await readOptional(dir, 'search.json')
  const textFeeds = new Map(await Promise.all(feeds.map(async file => [
    `/${file}`, (await readOptional(dir, file))?.split('\n'),
  ])))
  return { pages, redirects, search: search === undefined ? undefined : stable(JSON.parse(search)), textFeeds }
}

// Browser captures live beside the static export, so measurements and
// screenshots never enter the deployable directory.
export async function captureBrowserArtifacts(dir) {
  const metrics = JSON.parse(await readFile(join(dir, 'browser-metrics.json'), 'utf8'))
  const screenshots = new Map()
  for (const file of (await readdir(join(dir, 'screenshots'))).sort()) {
    if (!file.endsWith('.png')) continue
    const bytes = await readFile(join(dir, 'screenshots', file))
    screenshots.set(file, createHash('sha256').update(bytes).digest('hex'))
  }
  return { screenshots, metrics: stable(metrics) }
}

export function compare(baseline, candidate) {
  const changes = []
  function compareValue(label, before, after) {
    if (before === undefined || after === undefined) {
      if (before !== after) changes.push(`${label}: ${before === undefined ? 'added in candidate' : 'missing from candidate'}`)
      return
    }
    const lines = value => Array.isArray(value) ? value.map(row => JSON.stringify(row)) : [JSON.stringify(value)]
    const oldLines = lines(before)
    const newLines = lines(after)
    if (!oldLines.length && !newLines.length) return
    const edits = diff(oldLines, newLines)
    if (edits.every(([op]) => op === 0)) return
    changes.push(label)
    let oldLine = 1
    let newLine = 1
    for (const [op, line] of edits) {
      if (op === 1) changes.push(`  - [${oldLine}] ${line}`)
      if (op === -1) changes.push(`  + [${newLine}] ${line}`)
      if (op !== -1) oldLine++
      if (op !== 1) newLine++
    }
  }

  for (const route of [...new Set([...baseline.pages.keys(), ...candidate.pages.keys()])].sort()) {
    const before = baseline.pages.get(route)
    const after = candidate.pages.get(route)
    if (!before || !after) compareValue(`page ${route}`, before, after)
    else for (const field of Object.keys(before)) compareValue(`${route} ${field}`, before[field], after[field])
  }
  for (const field of ['redirects', 'textFeeds']) {
    const before = baseline[field]
    const after = candidate[field]
    for (const route of [...new Set([...before.keys(), ...after.keys()])].sort()) {
      compareValue(`${route} ${field === 'redirects' ? 'redirect' : 'feed'}`, before.get(route), after.get(route))
    }
  }
  compareValue('/search.json', baseline.search, candidate.search)
  if (baseline.browser && candidate.browser) {
    compareValue('browser requests and JavaScript bytes', baseline.browser.metrics, candidate.browser.metrics)
    const left = baseline.browser.screenshots
    const right = candidate.browser.screenshots
    for (const file of [...new Set([...left.keys(), ...right.keys()])].sort()) {
      compareValue(`screenshot ${file} SHA-256`, left.get(file), right.get(file))
    }
  }
  return changes
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const [baselineDir, candidateDir, flag, leftBrowser, rightBrowser, ...extra] = process.argv.slice(2)
    if (!baselineDir || !candidateDir || extra.length ||
        (flag !== undefined && (flag !== '--browser-artifacts' || !leftBrowser || !rightBrowser))) {
      throw new Error('Usage: node site/scripts/parity.mjs baselineDir candidateDir [--browser-artifacts baselineCapture candidateCapture]')
    }
    const [baseline, candidate] = await Promise.all([capture(baselineDir), capture(candidateDir)])
    if (!baseline.pages.has('/')) throw new Error(`Baseline has no home page: ${baselineDir}`)
    if (flag) {
      const [left, right] = await Promise.all([captureBrowserArtifacts(leftBrowser), captureBrowserArtifacts(rightBrowser)])
      baseline.browser = left
      candidate.browser = right
    }
    const changes = compare(baseline, candidate)
    if (changes.length) {
      console.error(changes.join('\n'))
      process.exitCode = 1
    } else {
      console.log(`Parity passed: ${baseline.pages.size - Number(baseline.pages.has('/404'))} canonical pages, ${baseline.pages.has('/404') ? '404 document, ' : ''}${baseline.redirects.size} redirects, search and text feeds.`)
    }
  } catch (error) {
    console.error(error.message)
    process.exitCode = 1
  }
}
