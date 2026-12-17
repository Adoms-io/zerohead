import { readFileSync, readdirSync } from 'node:fs'
import { join, posix } from 'node:path'
import matter from 'gray-matter'
import { parse } from 'yaml'
import { buildConfig, siteRoot } from '../build-config.ts'
import { compileMarkdown } from './markdown.ts'
import { groupSchema, homeSchema, installSchema, markdownSchema, sourceSchema, switchesSchema, validate } from './schema.ts'

export const installPath = '/docs/get-started/install'
const variants = [
  { page: '1.install-coming.md', words: 'coming.yml', scripts: [] },
  { page: '1.install.md', words: 'ready.yml', scripts: ['/install.sh'] },
  { page: '1.install-everywhere.md', words: 'ready-everywhere.yml', scripts: ['/install.sh', '/install.ps1'] },
]
const stripNumber = (name: string) => name.replace(/^\d+\./, '')
const numericPrefix = (name: string) => Number(name.match(/^(\d+)\./)?.[1] ?? Number.MAX_SAFE_INTEGER)
export const numericOrder = (a: string, b: string) => numericPrefix(a) - numericPrefix(b) || a.localeCompare(b)

export function installerSelection(raw: string) {
  const flags = validate(switchesSchema, parseYaml(raw, 'installer.yml'), 'installer.yml')
  return { ...flags, ...variants[Number(flags.ready) + Number(flags.macos_windows)] }
}

function parseYaml(raw: string, file: string): unknown {
  try {
    return parse(raw)
  } catch (error) {
    throw new Error(`${file}: ${String(error)}`)
  }
}

export function expandClone(repo: string, template?: string) {
  const url = repo.replace(/\/+$/, '')
  return url && template
    ? template.replaceAll('{repo}.git', url.endsWith('.git') ? url : url + '.git').replaceAll('{repo}', url).replaceAll('{folder}', url.split('/').at(-1)!.replace(/\.git$/, ''))
    : ''
}

export function readMarkdown(raw: string, file: string, clone = '') {
  const frontmatter = matter(raw.replace(/\r\n?/g, '\n'), {
    engines: { yaml: value => parseYaml(value, file) as object },
  })
  const data = validate(markdownSchema, frontmatter.data, file)
  const segments = file.replace(/\.md$/, '').split('/').map(stripNumber)
  if (segments.at(-1) === 'index') segments.pop()
  const path = data.path ?? '/' + segments.join('/')
  const body = frontmatter.content.trim()
  return { ...data, path, file, body, ...compileMarkdown(body, file, clone) }
}

export type Page = ReturnType<typeof readMarkdown>
export type PageLink = Pick<Page, 'path' | 'title'>
export interface DocGroup extends PageLink { children: PageLink[] }

export function registerPage(pages: Map<string, Page>, page: Page) {
  const { path, file } = page
  const directory = file.split('/')[0]
  const legal = file === 'privacy.md' || file === 'changelog.md'
  if (!/^\/(?:[a-z0-9-]+\/)*[a-z0-9-]+$/.test(path) ||
    (legal ? path !== '/' + file.slice(0, -3) :
      directory === 'docs' ? path.split('/').length !== 4 || !path.startsWith('/docs/') :
        path !== '/' + directory && !new RegExp(`^/${directory}/[a-z0-9-]+$`).test(path))) {
    throw new Error(`${file}: reserved or invalid path ${path}`)
  }
  const previous = pages.get(path)
  if (previous) throw new Error(`${file}: duplicate path ${path} (also used by ${previous.file})`)
  pages.set(path, page)
}

export function loadManifest(contentDir = process.env.ZEROHEAD_CONTENT_DIR ?? join(siteRoot, 'content'), env = process.env) {
  const config = buildConfig(env)
  const read = (file: string) => readFileSync(join(contentDir, file), 'utf8')
  const yaml = (file: string) => parseYaml(read(file), file)
  const installer = installerSelection(read('installer.yml'))
  const home = validate(homeSchema, yaml('home.yml'), 'home.yml')
  const installFile = `install/${installer.words}`
  const install = validate(installSchema, yaml(installFile), installFile)
  if (Boolean(install.start.code || install.start.commands) !== installer.ready ||
      (install.start.scripts ?? []).map(script => script.href).join() !== installer.scripts.join()) {
    throw new Error(`${installFile}: commands and scripts must match installer.yml`)
  }

  const sourceFile = `source/${config.repoUrl ? 'public' : 'private'}.yml`
  const source = validate(sourceSchema, yaml(sourceFile), sourceFile)
  const clone = expandClone(config.repoUrl, source.clone)
  const pages = new Map<string, Page>()
  const add = (file: string) => {
    const page = readMarkdown(read(file), file, clone)
    registerPage(pages, page)
    return page
  }
  const markdownFiles = (dir: string) => readdirSync(join(contentDir, dir), { withFileTypes: true })
    .filter(entry => entry.isFile() && entry.name.endsWith('.md')).map(entry => entry.name)

  const docs: Page[] = []
  const groups: DocGroup[] = []
  const groupDirs = readdirSync(join(contentDir, 'docs'), { withFileTypes: true })
    .filter(entry => entry.isDirectory()).map(entry => entry.name).sort(numericOrder)
  for (const groupDir of groupDirs) {
    const dir = `docs/${groupDir}`
    const file = `${dir}/.navigation.yml`
    const { title } = validate(groupSchema, yaml(file), file)
    const children = markdownFiles(dir).sort(numericOrder)
      .filter(name => groupDir !== '1.get-started' || name === installer.page || !variants.some(variant => variant.page === name))
      .map(name => add(posix.join(dir, name)))
    docs.push(...children)
    // The public tree and pager historically follow the content index's filename order.
    const navigation = [...children].sort((a, b) => a.file.localeCompare(b.file))
    groups.push({ title, path: `/docs/${stripNumber(groupDir)}`, children: navigation.map(pageLink) })
  }

  const guides = (['use-cases', 'compare'] as const).map(dir => {
    const entries = markdownFiles(dir).sort().map(file => add(`${dir}/${file}`))
    const index = pages.get('/' + dir)
    if (!index) throw new Error(`Missing ${dir}/index.md`)
    return { index, details: entries.filter(page => page !== index) }
  })
  const changelog = add('changelog.md')
  const privacy = add('privacy.md')
  if (!pages.has(installPath) || pages.get(installPath)?.file !== `docs/1.get-started/${installer.page}`) {
    throw new Error(`Missing selected Install page ${installer.page} at ${installPath}`)
  }
  const docExportOrder = [...docs].sort((a, b) => a.file.localeCompare(b.file))
  const paths = ['/', changelog.path, '/stats',
    ...guides.flatMap(({ index, details }) => [index.path, ...details.map(page => page.path)]),
    privacy.path, ...docExportOrder.map(page => page.path),
  ]
  return { ...config, installer, home, install, source, clone, pages, docs, groups, guides, docExportOrder, paths }
}

export function pageLink({ path, title }: Page): PageLink {
  return { path, title }
}

export type Manifest = ReturnType<typeof loadManifest>
let manifest: Manifest | undefined
export function content() {
  return manifest ??= loadManifest()
}
