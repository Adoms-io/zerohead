// The site's Content-Security-Policy, written after `nuxt generate` (`pnpm generate` runs this):
//
//   node scripts/csp.mjs [folder]      (default .output/public)
//
// Nuxt writes a few inline scripts into every page, and their text changes with each build, so
// the policy cannot be written by hand. This reads every page of the build, takes the SHA-256 of
// each inline script (and each <style> element), and writes them into `_headers`, the file
// Cloudflare reads to add response headers to the static files (README.md, "The Content-Security-Policy").
// A page with an inline event handler (onclick="..."), a javascript: address or a style="..."
// attribute (even an empty one: a browser blocks it too) cannot be covered by a hash, so it fails
// the build and the message names the page.
import { createHash } from 'node:crypto'
import { readFile, readdir, writeFile } from 'node:fs/promises'
import { join, relative } from 'node:path'

// The one script from another address: Cloudflare's analytics beacon, which the zone's Web
// Analytics setting adds to the live pages (the owner decided to keep it on 2026-12-01). A source
// with a path matches that exact path, and the tag Cloudflare injects is
// .../beacon.min.js/v<version> (seen on the live page on 2026-12-01), so the path with a trailing
// slash is allowed as well: it matches that and nothing else on the host.
export const BEACON = ['https://static.cloudflareinsights.com/beacon.min.js', 'https://static.cloudflareinsights.com/beacon.min.js/']

// Cloudflare reads at most 2,000 characters on one line of `_headers`.
export const LINE_LIMIT = 2000

// Script types the browser runs (and a CSP governs). Others, such as application/json, are data.
const RUNS = new Set(['', 'module', 'text/javascript', 'application/javascript', 'importmap'])

const hash = text => `'sha256-${createHash('sha256').update(text, 'utf8').digest('base64')}'`

// Everything in one page that the policy needs to know about: the hashes of its inline scripts and
// style elements, and a list of what a hash cannot cover.
export function inspect(html) {
  const scripts = []
  const styles = []
  const problems = []
  const attrs = text => [...text.matchAll(/\s([^\s"'<>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?/g)]
    .map(m => [m[1].toLowerCase(), m[2] ?? m[3] ?? m[4] ?? ''])
  const rest = html
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/<(script|style)\b([^>]*)>([\s\S]*?)<\/\1\s*>/gi, (_, tag, open, body) => {
      const a = Object.fromEntries(attrs(open))
      if (tag.toLowerCase() === 'style') {
        if (body.trim()) styles.push(hash(body))
      } else if (!('src' in a) && body && RUNS.has((a.type ?? '').toLowerCase())) {
        scripts.push(hash(body))
      }
      return `<${tag}${open}>`
    })
  for (const [, name, open] of rest.matchAll(/<([a-zA-Z][^\s/>]*)([^>]*)>/g)) {
    for (const [attr, value] of attrs(open)) {
      if (/^on/.test(attr)) problems.push(`an inline event handler (${attr}) on <${name}>`)
      else if (attr === 'style') problems.push(`a style attribute on <${name}>`)
      else if (/^\s*javascript:/i.test(value)) problems.push(`a javascript: address (${attr}) on <${name}>`)
    }
  }
  return { scripts, styles, problems }
}

// The policy for a set of pages, as {name: html}. Throws, naming the page, on anything a hash cannot cover.
export function policy(pages) {
  const scripts = new Set()
  const styles = new Set()
  const problems = []
  for (const [name, html] of Object.entries(pages)) {
    const found = inspect(html)
    found.scripts.forEach(h => scripts.add(h))
    found.styles.forEach(h => styles.add(h))
    problems.push(...found.problems.map(p => `${name}: ${p}`))
  }
  if (problems.length) {
    throw new Error(`The Content-Security-Policy cannot cover these:\n  ${[...new Set(problems)].join('\n  ')}`)
  }
  const value = [
    `default-src 'self'`,
    `script-src 'self' ${[...scripts].sort().join(' ')} ${BEACON.join(' ')}`,
    `style-src 'self' ${[...styles].sort().join(' ')}`.trimEnd(),
    `connect-src 'self'`,
    `object-src 'none'`,
    `base-uri 'self'`,
    `form-action 'self'`,
    `frame-ancestors 'none'`
  ].join('; ')
  const line = `  Content-Security-Policy: ${value}`
  if (line.length > LINE_LIMIT) {
    throw new Error(`The policy is ${line.length} characters, over the ${LINE_LIMIT} Cloudflare reads on one line, `
      + `with ${scripts.size} script hashes and ${styles.size} style hashes. Find out why the pages differ before changing the policy.`)
  }
  return { value, scripts: scripts.size, styles: styles.size }
}

async function pagesOf(dir) {
  const pages = {}
  const walk = async (d) => {
    for (const e of await readdir(d, { withFileTypes: true })) {
      const p = join(d, e.name)
      if (e.isDirectory()) await walk(p)
      else if (e.name.endsWith('.html')) pages[relative(dir, p)] = await readFile(p, 'utf8')
    }
  }
  await walk(dir)
  return pages
}

// Writes <dir>/_headers. Every address gets the header, so the 404 page and the files do too.
export async function build(dir) {
  const result = policy(await pagesOf(dir))
  await writeFile(join(dir, '_headers'), `# Written by scripts/csp.mjs after \`nuxt generate\`. Do not edit.\n/*\n  Content-Security-Policy: ${result.value}\n`)
  return result
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    const r = await build(process.argv[2] ?? '.output/public')
    console.log(`Content-Security-Policy written to _headers: ${r.scripts} script and ${r.styles} style hash(es).`)
  } catch (e) {
    console.error(e.message)
    process.exit(1)
  }
}
