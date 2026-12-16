import { readFile, readdir } from 'node:fs/promises'
import { join, relative, resolve } from 'node:path'
import { parse, parseFragment } from 'parse5'
import { content } from '../lib/content/load.ts'
import { exportedRoutes } from './csp.mjs'

const root = resolve(process.argv[2] ?? 'out')
const manifest = content()
const routes = exportedRoutes(manifest.paths)
const origin = 'https://static.test'
const problems = []
const idsByPath = new Map()
const documents = new Map()
const files = new Set((await readdir(root, { recursive: true, withFileTypes: true }))
  .filter(entry => entry.isFile())
  .map(entry => relative(root, join(entry.parentPath, entry.name))))
const counts = { links: 0, assets: 0, framework: 0, sitemap: 0, redirects: 0, fragments: 0 }

function* elements(node) {
  if (node.tagName) yield [node.tagName, Object.fromEntries(node.attrs.map(attr => [attr.name, attr.value]))]
  for (const child of node.childNodes ?? []) yield* elements(child)
  if (node.content) yield* elements(node.content)
}

for (const [path, file] of routes) {
  const nodes = [...elements(parse(await readFile(join(root, file), 'utf8')))]
  documents.set(path, nodes)
  const ids = new Set()
  for (const [, attrs] of nodes) {
    if (!attrs.id) continue
    if (ids.has(attrs.id)) problems.push(`${path}: duplicate ID "${attrs.id}"`)
    ids.add(attrs.id)
  }
  idsByPath.set(path, ids)
}

const redirects = new Map()
for (const line of (await readFile(join(root, '_redirects'), 'utf8')).split('\n')) {
  if (!line.trim() || line.trimStart().startsWith('#')) continue
  const [from, to, status, extra] = line.trim().split(/\s+/)
  if (!from?.startsWith('/') || !to?.startsWith('/') || status !== '301' || extra || redirects.has(from) || routes.has(from)) {
    problems.push(`_redirects: invalid or conflicting rule ${line}`)
    continue
  }
  redirects.set(from, to)
}

function resolvePath(url, visited = new Set()) {
  const pathname = decodeURIComponent(url.pathname)
  if (visited.has(pathname)) throw new Error(`redirect cycle at ${pathname}`)
  if (redirects.has(pathname)) {
    visited.add(pathname)
    const target = new URL(redirects.get(pathname), origin)
    target.hash ||= url.hash
    return resolvePath(target, visited)
  }

  const canonical = pathname.length > 1 ? pathname.replace(/(?:\.html|\/)$/, '') : '/'
  if (routes.has(canonical)) {
    if (url.hash && !idsByPath.get(canonical).has(decodeURIComponent(url.hash.slice(1)))) {
      throw new Error(`missing fragment ${url.hash} on ${canonical}`)
    }
    if (url.hash) counts.fragments++
    return
  }
  if (!files.has(pathname.slice(1))) throw new Error(`missing file ${pathname}`)
}

for (const from of redirects.keys()) {
  try { resolvePath(new URL(from, origin)); counts.redirects++ }
  catch (error) { problems.push(`_redirects: ${from}: ${error.message}`) }
}

function check(path, tag, attr, value, meta) {
  try {
    const url = new URL(value, origin + path)
    const link = tag === 'a' && attr === 'href'
    const metadata = tag === 'link' && ['canonical', 'alternate'].includes(meta.rel)
    if (url.origin !== origin) {
      if ((link || metadata) && ['http:', 'https:', 'mailto:', 'tel:'].includes(url.protocol)) return
      throw new Error('external resource load')
    }
    if (link) counts.links++
    else if (url.pathname.startsWith('/_next/')) counts.framework++
    else counts.assets++
    resolvePath(url)
  } catch (error) {
    problems.push(`${path}: <${tag}> ${attr}="${value}": ${error.message}`)
  }
}

// Asset srcsets consist of URL tokens followed by optional width or density descriptors.
function srcsetURLs(value) {
  const urls = []
  let rest = value.trim()
  while (rest) {
    rest = rest.replace(/^[,\s]+/, '')
    if (!rest) break
    const url = rest.match(/^\S+/)[0]
    urls.push(url.replace(/,+$/, ''))
    rest = rest.slice(url.length)
    if (!url.endsWith(',')) {
      const separator = rest.indexOf(',')
      rest = separator < 0 ? '' : rest.slice(separator + 1)
    }
  }
  return urls
}

for (const [path, nodes] of documents) {
  for (const [tag, attrs] of nodes) {
    for (const name of ['href', 'src', 'poster', 'data', 'action', 'srcset', 'imagesrcset']) {
      if (!(name in attrs) || (name === 'data' && tag !== 'object')) continue
      const values = name.endsWith('srcset') ? srcsetURLs(attrs[name]) : [attrs[name]]
      for (const value of values) check(path, tag, name, value, attrs)
    }
  }
}

const headingIds = [
  ['/docs/using-zerohead/companies-and-agents', 'archive-restore-and-delete'],
  ['/docs/contributing/build-from-source', 'run-connect-yourself'],
  ['/docs/get-started/install', 'what-it-needs'],
  ['/docs/get-started/install', 'what-it-does'],
]
for (const [path, id] of headingIds) {
  // The pre-release Install page has no What it does section.
  if (id.startsWith('what-it-') && !idsByPath.get(path)?.has(id) && !files.has('install.sh')) continue
  if (!idsByPath.get(path)?.has(id)) problems.push(`${path}: missing published anchor #${id}`)
}

const sitemap = await readFile(join(root, 'sitemap.xml'), 'utf8')
const robots = await readFile(join(root, 'robots.txt'), 'utf8')
const site = robots.match(/^Sitemap: (.+)\/sitemap\.xml$/m)?.[1]
const actual = new Set()
for (const [, value] of sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)) {
  try {
    const text = parseFragment(value).childNodes.map(node => node.value ?? '').join('')
    const url = new URL(text)
    if (!site || text !== site + url.pathname || actual.has(url.pathname)) throw new Error('non-canonical or repeated URL')
    if (!manifest.paths.includes(url.pathname)) throw new Error('not in the canonical manifest')
    actual.add(url.pathname)
    counts.sitemap++
    resolvePath(url)
  } catch (error) { problems.push(`sitemap.xml: ${value}: ${error.message}`) }
}
for (const path of manifest.paths) {
  if (!actual.has(path)) problems.push(`sitemap.xml: missing ${path}`)
}

const search = JSON.parse(await readFile(join(root, 'search.json'), 'utf8'))
for (const section of search) {
  try {
    const url = new URL(section.id, origin)
    if (url.origin !== origin || !url.pathname.startsWith('/docs/')) throw new Error('not a local doc')
    resolvePath(url)
  } catch (error) { problems.push(`search.json: ${section.id}: ${error.message}`) }
}

if (problems.length) {
  console.error(problems.join('\n'))
  process.exitCode = 1
} else {
  const total = counts.links + counts.assets + counts.framework + counts.redirects + counts.sitemap + search.length
  console.log(`Verified ${total} targets across ${routes.size} documents, including ${counts.links} internal HTML links, ${counts.fragments} fragment references, ${counts.assets} site assets, ${counts.framework} Next asset references, ${counts.redirects} redirects, ${counts.sitemap} sitemap URLs and ${search.length} search entries.`)
}
