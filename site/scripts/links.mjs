// Checks every internal link in the generated site: each href and src in every HTML page, and
// each address in the sitemap, must resolve to a file in .output/public (as /a/b -> a/b.html),
// and a #fragment must name an id on the target page. Also fails on a link to another address
// that is not a plain <a href> (a script, style, font or image from elsewhere). No dependency.
// Run after `pnpm generate`: node scripts/links.mjs [folder]
import { readdir, readFile, stat } from 'node:fs/promises'
import { join, relative, posix } from 'node:path'

const root = process.argv[2] ?? '.output/public'
const exists = p => stat(p).then(s => s.isFile(), () => false)

async function walk(dir) {
  const out = []
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const p = join(dir, entry.name)
    if (entry.isDirectory()) out.push(...(await walk(p)))
    else out.push(p)
  }
  return out
}

const redirects = new Set()
try {
  for (const line of (await readFile(join(root, '_redirects'), 'utf8')).split('\n')) {
    const from = line.trim().split(/\s+/)[0]
    if (from) redirects.add(from)
  }
} catch {}

async function resolve(path) {
  if (redirects.has(path)) return true
  const base = join(root, path)
  for (const candidate of [base, `${base}.html`, join(base, 'index.html')]) {
    if (await exists(candidate)) return candidate
  }
  return null
}

const ids = new Map()
async function idsOf(file) {
  if (!ids.has(file)) {
    const html = await readFile(file, 'utf8')
    ids.set(file, new Set([...html.matchAll(/\sid="([^"]+)"/g)].map(m => m[1])))
  }
  return ids.get(file)
}

const files = await walk(root)
const pages = files.filter(f => f.endsWith('.html'))
const problems = []
let checked = 0

for (const page of pages) {
  const html = await readFile(page, 'utf8')
  const pagePath = '/' + relative(root, page).split('\\').join('/').replace(/(index)?\.html$/, '')
  // Tags and their link attributes; <a href> to another address is allowed (it is a plain link).
  for (const m of html.matchAll(/<(a|link|script|img|source|iframe|use)\b[^>]*?\s(href|src|srcset)="([^"]*)"/g)) {
    const [, tag, , raw] = m
    const value = raw.replaceAll('&amp;', '&')
    if (/^(https?:)?\/\//.test(value)) {
      const isMeta = tag === 'link' && /rel="(canonical|alternate)"/.test(m[0])
      if (tag !== 'a' && !isMeta) problems.push(`${pagePath}: <${tag}> loads from another address: ${value}`)
      continue
    }
    if (/^(mailto:|tel:|data:|javascript:)/.test(value)) {
      if (value.startsWith('data:')) problems.push(`${pagePath}: <${tag}> uses a data: address`)
      continue
    }
    checked++
    const [pathPart, fragment] = value.split('#')
    const target = pathPart === '' ? page : await resolve(posix.resolve(posix.dirname(pagePath + 'x'), pathPart.split('?')[0]))
    if (!target) {
      problems.push(`${pagePath}: broken link ${value}`)
    } else if (fragment && target !== true && target.endsWith('.html') && !(await idsOf(target)).has(fragment)) {
      problems.push(`${pagePath}: ${value} has no element with id "${fragment}"`)
    }
  }
}

// The sitemap's addresses, without the site's own address.
const sitemap = await readFile(join(root, 'sitemap.xml'), 'utf8').catch(() => '')
for (const [, loc] of sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)) {
  checked++
  const path = new URL(loc).pathname
  if (!(await resolve(path))) problems.push(`sitemap.xml: ${loc} has no page`)
}

if (problems.length) {
  console.error(problems.join('\n'))
  console.error(`\n${problems.length} problem(s) in ${checked} links across ${pages.length} pages.`)
  process.exit(1)
}
console.log(`All ${checked} internal links across ${pages.length} pages resolve.`)
