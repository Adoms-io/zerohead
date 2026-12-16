import { createHash } from 'node:crypto'
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import { parse } from 'parse5'
import { content } from '../lib/content/load.ts'

// The trailing slash also permits the versioned beacon that Cloudflare injects.
const BEACON = ['https://static.cloudflareinsights.com/beacon.min.js', 'https://static.cloudflareinsights.com/beacon.min.js/']
const STATIC = '_next/static'
const FLIGHT = `/${STATIC}/flight/`
const HTML = 'http://www.w3.org/1999/xhtml'
const FLIGHT_INIT = '(self.__next_f=self.__next_f||[]).push([0])'
const FLIGHT_PUSH = 'self.__next_f.push('
const TURBOPACK_PUSH = '(globalThis["TURBOPACK"] || (globalThis["TURBOPACK"] = [])).push('
const sha256 = (body, encoding) => createHash('sha256').update(body).digest(encoding)
const flightSrc = body => `${FLIGHT}${sha256(body, 'hex')}.js`
const externalScript = src => `<script src="${src}"></script>`

export function exportedRoutes(paths = content().paths) {
  return new Map([...paths, '/404'].map(path =>
    [path, path === '/' ? 'index.html' : path.slice(1) + '.html']))
}

function pushArgument(body, prefix, suffix) {
  if (!body.startsWith(prefix) || !body.endsWith(suffix)) return
  try {
    return JSON.parse(body.slice(prefix.length, -suffix.length))
  } catch {
    return
  }
}

function isFlightPush(body) {
  const data = pushArgument(body, FLIGHT_PUSH, ')')
  return Array.isArray(data) && data.length === 2 && typeof data[1] === 'string' &&
    (data[0] === 1 || (data[0] === 3 && /^[A-Za-z0-9+/]*={0,2}$/.test(data[1])))
}

function isTurbopackPush(body) {
  const data = pushArgument(body, TURBOPACK_PUSH, ');')
  return data && Object.keys(data).length === 2 &&
    Array.isArray(data.otherChunks) && data.otherChunks.every(chunk =>
      typeof chunk === 'string' && /^static\/chunks\/[\w-]+\.js$/.test(chunk)) &&
    Array.isArray(data.runtimeModuleIds) && data.runtimeModuleIds.every(Number.isSafeInteger)
}

function inspect(html, file, extracting = false) {
  const flight = []
  let initialized = false
  let turbopack

  function visit(node, inTemplate = false) {
    const attrs = new Map(node.attrs?.map(attr => [attr.name, attr.value]))
    for (const [name, value] of attrs) {
      const url = value.replace(/[\t\n\r]/g, '').replace(/^[\x00-\x20]+/, '')
      if (name === 'style' || name.startsWith('on') || name === 'srcdoc' || /^javascript:/i.test(url)) {
        throw new Error(`${file}: disallowed ${name} on <${node.tagName}>`)
      }
    }

    if (node.tagName === 'style' && node.childNodes.some(child => child.value?.trim())) {
      throw new Error(`${file}: inline styles must be in a stylesheet`)
    }

    if (node.tagName === 'script') {
      const body = node.childNodes.map(child => child.value ?? '').join('')
      const type = (attrs.get('type') ?? '').trim().toLowerCase()
      const src = attrs.get('src')
      const location = node.sourceCodeLocation
      const tag = html.slice(location.startOffset, location.endOffset)
      const classic = node.namespaceURI === HTML && !inTemplate
      if (src?.startsWith(FLIGHT)) {
        if (extracting || !initialized || !classic || !/^([\da-f]{64})\.js$/.test(src.slice(FLIGHT.length)) ||
          tag !== externalScript(src)) {
          throw new Error(`${file}: unexpected Flight script tag`)
        }
        flight.push({ src })
      } else if (!attrs.has('src') && !(node.namespaceURI !== HTML && attrs.has('href'))) {
        if (classic && !initialized && tag === `<script>${FLIGHT_INIT}</script>`) {
          initialized = true
        } else if (classic && !turbopack && tag === `<script id="_R_">${body}</script>` && isTurbopackPush(body)) {
          turbopack = body
        } else if (classic && extracting && initialized && tag === `<script>${body}</script>` && isFlightPush(body)) {
          flight.push({ src: flightSrc(body), body, start: location.startOffset, end: location.endOffset })
        } else if (node.namespaceURI !== HTML || !['application/json', 'application/ld+json'].includes(type)) {
          throw new Error(`${file}: unrecognized inline script`)
        }
      }
    }
    for (const child of node.childNodes ?? []) visit(child, inTemplate)
    if (node.content) visit(node.content, true)
  }

  visit(parse(html, { sourceCodeLocationInfo: true }))
  if (!turbopack || !initialized || !flight.length) throw new Error(`${file}: missing Next.js bootstrap or Flight scripts`)
  return { flight, turbopack }
}

async function readDocuments(dir, expected) {
  const files = new Set(expected.values())
  const documents = new Map()
  for (const file of (await readdir(dir, { recursive: true })).filter(path => path.endsWith('.html')).sort()) {
    if (!files.has(file)) throw new Error(`Unexpected HTML: ${file}`)
    documents.set(file, await readFile(join(dir, file), 'utf8'))
  }
  for (const file of files) {
    if (!documents.has(file)) throw new Error(`Missing HTML: ${file}`)
  }
  return documents
}

export async function externalizeFlight(dir, expected = exportedRoutes()) {
  const pages = []
  const assets = new Map()
  for (const [file, html] of await readDocuments(dir, expected)) {
    const { flight } = inspect(html, file, true)
    let start = 0
    let rewritten = ''
    for (const script of flight) {
      rewritten += html.slice(start, script.start) + externalScript(script.src)
      start = script.end
      assets.set(script.src, script.body)
    }
    pages.push([file, rewritten + html.slice(start)])
  }

  // Reserve this directory so existing assets cannot be silently overwritten.
  await mkdir(join(dir, FLIGHT))
  for (const [src, body] of assets) await writeFile(join(dir, src), body)
  for (const [file, html] of pages) await writeFile(join(dir, file), html)
}

async function headersFor(dir, expected) {
  const manifests = (await readdir(join(dir, STATIC), { recursive: true }))
    .map(path => /^([\w-]+)\/_buildManifest\.js$/.exec(path)).filter(Boolean)
  if (manifests.length !== 1) throw new Error('Expected one exported Next.js build manifest')
  const buildId = manifests[0][1]

  const runtimes = new Set()
  const assets = new Set()
  for (const [file, html] of await readDocuments(dir, expected)) {
    const { flight, turbopack } = inspect(html, file)
    runtimes.add(turbopack)
    for (const { src } of flight) assets.add(src)
  }
  if (runtimes.size !== 1) throw new Error('Expected the same Turbopack bootstrap in every page')

  const directory = join(dir, FLIGHT)
  const filenames = await readdir(directory)
  if (filenames.length !== assets.size || filenames.some(file => !assets.has(FLIGHT + file))) {
    throw new Error('Flight asset list differs from the HTML references')
  }
  for (const filename of filenames) {
    const src = FLIGHT + filename
    const body = await readFile(join(dir, src))
    if (flightSrc(body) !== src || !isFlightPush(body.toString('utf8'))) {
      throw new Error(`${src}: invalid Flight asset or digest`)
    }
  }

  const hashes = [FLIGHT_INIT, ...runtimes].map(body => `'sha256-${sha256(body, 'base64')}'`)
  const policy = [
    "default-src 'self'",
    ["script-src 'self'", ...hashes, ...BEACON].join(' '),
    "style-src 'self'",
    "connect-src 'self'",
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join('; ')
  const lines = ['/*', `  Content-Security-Policy: ${policy}`, `  X-Zerohead-Build: ${buildId}`]
  const longest = Math.max(...lines.map(line => line.length))
  if (longest > 2000) throw new Error(`_headers: ${longest} characters exceeds the 2000-character limit`)
  return { contents: lines.join('\n') + '\n', policy, buildId, rules: 1, longest }
}

export async function run(dir, verify = false, expected = exportedRoutes()) {
  const result = await headersFor(dir, expected)
  const file = join(dir, '_headers')
  if (verify) {
    if (await readFile(file, 'utf8') !== result.contents) throw new Error(`${file} differs from the HTML policy or build ID`)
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
    const { rules, longest } = await run(dir, verify)
    console.log(`${verify ? 'Verified' : 'Wrote'} ${rules} CSP rule. Longest line: ${longest}/2000 characters.`)
  } catch (error) {
    console.error(error.message)
    process.exitCode = 1
  }
}
