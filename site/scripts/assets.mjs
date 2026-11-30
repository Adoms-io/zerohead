// Makes public/favicon.svg and public/og.png (the social image) from the design package's tokens
// and fonts, so their colours are the tokens'. Run again after a token changes, and commit both:
//   node scripts/assets.mjs
import { readFile, writeFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright'

const design = fileURLToPath(new URL('../node_modules/@zerohead/design/', import.meta.url))
const pub = fileURLToPath(new URL('../public/', import.meta.url))
const css = await readFile(`${design}tokens.css`, 'utf8')

// The first block of tokens.css is dark; the block under data-theme="light" is light.
const block = (start) => css.slice(css.indexOf(start), css.indexOf('}', css.indexOf(start)))
const token = (text, name) => text.match(new RegExp(`--${name}:\\s*([^;]+);`))[1].trim()
const dark = block(':root {')
const light = block(':root[data-theme="light"]')

const mark = (stroke, dot) =>
  `<path d="M2 19 8.5 7.5l3.5 6 3.5-7.5L22 19" fill="none" stroke="${stroke}" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>` +
  `<circle cx="12" cy="7.2" r="1.7" fill="${dot}"/>`

// The favicon: the mark on a stone tile, light or dark with the visitor's system.
const favicon = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">
<style>
.tile{fill:${token(dark, 'working-page')}}.peaks{stroke:${token(dark, 'text')}}.dot{fill:${token(dark, 'water')}}
@media (prefers-color-scheme: light){.tile{fill:${token(light, 'working-page')}}.peaks{stroke:${token(light, 'text')}}.dot{fill:${token(light, 'water')}}}
</style>
<rect class="tile" width="24" height="24" rx="5"/>
<g transform="translate(2.4 2.6) scale(.8)"><path class="peaks" d="M2 19 8.5 7.5l3.5 6 3.5-7.5L22 19" fill="none" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/><circle class="dot" cx="12" cy="7.2" r="2"/></g>
</svg>
`
await writeFile(`${pub}favicon.svg`, favicon)

// The social image, 1200 x 630, dark. The fonts are inlined only in this throwaway page.
const font = async name => `data:font/woff2;base64,${(await readFile(`${design}fonts/${name}`)).toString('base64')}`
const html = `<!doctype html><html><head><style>
@font-face{font-family:Newsreader;src:url("${await font('newsreader-latin-wght-normal.woff2')}");font-weight:200 800}
@font-face{font-family:Figtree;src:url("${await font('figtree-latin-wght-normal.woff2')}");font-weight:300 900}
html,body{margin:0}
body{width:1200px;height:630px;box-sizing:border-box;padding:84px 96px;background:${token(dark, 'working-page')};color:${token(dark, 'text')};
  font-family:Figtree;display:flex;flex-direction:column;justify-content:space-between;border-left:1px solid ${token(dark, 'line')}}
.brand{display:flex;align-items:center;gap:16px;font-family:Newsreader;font-size:40px;font-weight:500;letter-spacing:-.01em}
h1{margin:0;font-family:Newsreader;font-weight:400;font-size:76px;line-height:1.04;letter-spacing:-.022em;max-width:15em}
p{margin:0;font-size:26px;color:${token(dark, 'text-muted')}}
</style></head><body>
<div class="brand"><svg width="44" height="44" viewBox="0 0 24 24">${mark(token(dark, 'text'), token(dark, 'water'))}</svg>zerohead</div>
<h1>Run a company of AI agents on your own computer.</h1>
<p>Free and open source under MIT. Early: you build it from source.</p>
</body></html>`

const browser = await chromium.launch()
const page = await browser.newPage({ viewport: { width: 1200, height: 630 } })
await page.setContent(html, { waitUntil: 'load' })
await page.evaluate(() => document.fonts.ready)
await page.screenshot({ path: `${pub}og.png` })
await browser.close()
console.log('Wrote public/favicon.svg and public/og.png')
