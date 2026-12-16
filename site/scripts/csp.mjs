import { createHash } from 'node:crypto'
import { readFile, readdir, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import { parse } from 'parse5'
import { content } from '../lib/content/load.ts'

// The trailing slash also permits the versioned beacon that Cloudflare injects.
const BEACON = ['https://static.cloudflareinsights.com/beacon.min.js', 'https://static.cloudflareinsights.com/beacon.min.js/']

export function exportedRoutes(paths = content().paths) {
  return new Map([...paths, '/404'].map(path =>
    [path, path === '/' ? 'index.html' : path.slice(1) + '.html']))
}

const header = 'Content-Security-Policy'
const hash = body => `'sha256-${createHash('sha256').update(body, 'utf8').digest('base64')}'`
const javascriptMime = /^(?:(?:application|text)\/(?:x-)?(?:java|ecma)script|text\/(?:javascript1\.[0-5]|jscript|livescript))$/

export function inspect(html, file) {
  const scripts = new Set()
  const styles = new Set()

  function visit(node) {
    const attrs = new Map(node.attrs?.map(attr => [attr.name, attr.value]))
    for (const [name, value] of attrs) {
      const url = value.replace(/[\t\n\r]/g, '').replace(/^[\x00-\x20]+/, '')
      if (name === 'style' || name.startsWith('on') || name === 'srcdoc' || /^javascript:/i.test(url)) {
        throw new Error(`${file}: disallowed ${name} on <${node.tagName}>`)
      }
    }

    if (node.tagName === 'script' || node.tagName === 'style') {
      const body = node.childNodes.map(child => child.value ?? '').join('')
      const type = (attrs.get('type') ?? '').trim().toLowerCase()
      if (node.tagName === 'style') {
        if (body.trim()) styles.add(hash(body))
      } else if (!attrs.has('src') && !(node.namespaceURI === 'http://www.w3.org/2000/svg' && attrs.has('href'))) {
        if (['', 'module', 'importmap'].includes(type) || javascriptMime.test(type.split(';')[0].trim())) {
          if (body) scripts.add(hash(body))
        } else if (!['application/json', 'application/ld+json'].includes(type)) {
          throw new Error(`${file}: unsupported inline script type ${JSON.stringify(type)}`)
        }
      }
    }
    for (const child of node.childNodes ?? []) visit(child)
    if (node.content) visit(node.content)
  }

  visit(parse(html))
  return { scripts, styles }
}

function policy(...documents) {
  const scripts = [...new Set(documents.flatMap(doc => [...doc.scripts]))].sort()
  const styles = [...new Set(documents.flatMap(doc => [...doc.styles]))].sort()
  const value = [
    "default-src 'self'",
    ["script-src 'self'", ...scripts, ...BEACON].join(' '),
    ["style-src 'self'", ...styles].join(' '),
    "connect-src 'self'",
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join('; ')
  return { value, scripts: scripts.length, styles: styles.length }
}

export async function headersFor(dir, expected = exportedRoutes()) {
  const documents = new Map()
  for (const path of (await readdir(dir, { recursive: true })).filter(path => path.endsWith('.html')).sort()) {
    if (![...expected.values()].includes(path)) throw new Error(`Unexpected HTML: ${path}`)
    documents.set(path, inspect(await readFile(join(dir, path), 'utf8'), path))
  }
  for (const path of expected.values()) {
    if (!documents.has(path)) throw new Error(`Missing HTML: ${path}`)
  }

  const policies = new Map([
    ['/*', policy(documents.get(expected.get('/')), documents.get(expected.get('/404')))],
  ])
  for (const [route, path] of expected) {
    if (route !== '/' && route !== '/404') policies.set(route, policy(documents.get(path)))
  }
  if (policies.size > 100) throw new Error(`${policies.size} rules exceeds Cloudflare's 100-rule limit`)

  let longest = 0
  let longestPath = ''
  const exactPolicies = new Set()
  const blocks = [...policies].map(([route, { value, scripts, styles }]) => {
    const line = `  ${header}: ${value}`
    if (route !== '/*' && exactPolicies.has(value)) throw new Error(`${route}: duplicate exact policy`)
    exactPolicies.add(value)
    if (Math.max(route.length, line.length) > longest) {
      longest = Math.max(route.length, line.length)
      longestPath = route
    }
    if (Math.max(route.length, line.length) > 2000) {
      throw new Error(`${route}: ${Math.max(route.length, line.length)} characters exceeds the 2000-character limit (${scripts} script and ${styles} style hashes)`)
    }
    const detach = route === '/*' ? '' : `  ! ${header}\n`
    return `${route}\n${detach}${line}\n`
  })
  return { contents: blocks.join('\n'), policies, longest, longestPath }
}

export async function run(dir, verify = false, expected) {
  const result = await headersFor(dir, expected)
  const file = join(dir, '_headers')
  if (verify) {
    if (await readFile(file, 'utf8') !== result.contents) throw new Error(`${file} differs from the HTML policies`)
  } else {
    await writeFile(file, result.contents)
  }
  return result
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [first, second, ...extra] = process.argv.slice(2)
  const verify = first === '--verify'
  const dir = verify ? second : first
  try {
    if (!dir || dir.startsWith('-') || extra.length || (!verify && second)) {
      throw new Error('Usage: node scripts/csp.mjs [--verify] out')
    }
    const { policies, longest, longestPath } = await run(dir, verify)
    console.log(`${verify ? 'Verified' : 'Wrote'} ${policies.size} rules. Longest line: ${longest}/2000 characters (${longestPath}).`)
    for (const [route, { scripts, styles }] of policies) {
      console.log(`${route}: ${scripts} script and ${styles} style hashes`)
    }
  } catch (error) {
    console.error(error.message)
    process.exitCode = 1
  }
}
