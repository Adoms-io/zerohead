import assert from 'node:assert/strict'
import { readFile, readdir } from 'node:fs/promises'
import { join } from 'node:path'
import { parse as parseHTML } from 'parse5'
import { parse as parseYAML } from 'yaml'
import { siteRoot } from '../lib/build-config.ts'

function strings(value) {
  if (typeof value === 'string') return [value]
  if (value && typeof value === 'object') return Object.values(value).flatMap(strings)
  return []
}

function *textNodes(node) {
  if (['script', 'style', 'template'].includes(node.tagName)) return
  if (node.nodeName === '#text') yield node.value
  for (const child of node.childNodes ?? []) yield* textNodes(child)
}

export async function audit(dir, { installer, repoUrl }, contentDir = process.env.ZEROHEAD_CONTENT_DIR ?? join(siteRoot, 'content')) {
  const source = await readFile(join(contentDir, 'source', repoUrl ? 'private.yml' : 'public.yml'), 'utf8')
  const installVariants = ['coming.yml', 'ready.yml', 'ready-everywhere.yml']
  const active = new Set(strings(parseYAML(await readFile(join(contentDir, 'install', installer.words), 'utf8'))))
  const other = await Promise.all(installVariants.filter(file => file !== installer.words)
    .map(async file => strings(parseYAML(await readFile(join(contentDir, 'install', file), 'utf8')))))
  const banned = [
    ...strings(parseYAML(source)),
    ...other.flat().filter(value => !active.has(value)),
  ].filter(value => value.length > 20 && !value.startsWith('/') && !value.includes('{repo}'))
  if (!repoUrl) banned.push('Free and open source', 'git clone', 'https://github.com/Adoms-io/zerohead')
  else banned.push('not public yet')
  if (!installer.ready) banned.push('/install.sh', 'curl -fsSL')
  if (!installer.macos_windows) banned.push('/install.ps1', 'irm https://zerohead.app')

  let count = 0
  for (const entry of await readdir(dir, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue
    const path = join(entry.parentPath, entry.name)
    const relative = path.slice(dir.length + 1)
    const raw = await readFile(path, 'utf8')
    // Flight strings may encode content that is plain text in HTML.
    const decoded = raw.replace(/(?:\\)+u([\da-f]{4})/gi, (_, hex) => String.fromCharCode(parseInt(hex, 16)))
      .replace(/(?:\\)+"/g, '"').replace(/(?:\\)+\//g, '/')
    for (const phrase of banned) {
      assert.ok(!raw.includes(phrase) && !decoded.includes(phrase), `${relative}: inactive text "${phrase}"`)
    }
    if (relative.endsWith('.html')) {
      const shown = [...textNodes(parseHTML(raw))].join('')
      if (relative.startsWith('docs/')) {
        assert.equal(shown.includes('The source is not public yet.'), !repoUrl, `${relative}: source notice`)
        if (repoUrl) assert.ok(raw.includes(`href="${repoUrl}"`), `${relative}: missing GitHub link`)
      }
      if (!relative.startsWith('docs/contributing/')) {
        assert.doesNotMatch(shown, /\b(cargo |pnpm |git clone |rustup )/, `${relative}: build command outside Contributing`)
      }
    }
    count++
  }
  const installHtml = await readFile(join(dir, 'docs/get-started/install.html'), 'utf8')
  const home = await readFile(join(dir, 'index.html'), 'utf8')
  for (const [file, command] of [
    ['/install.sh', 'curl -fsSL https://zerohead.app/install.sh | sh'],
    ['/install.ps1', 'irm https://zerohead.app/install.ps1 | iex'],
  ]) {
    const enabled = installer.scripts.includes(file)
    assert.equal(home.includes(command), enabled, `Home: ${file} command`)
    assert.equal(installHtml.includes(command), enabled, `Install: ${file} command`)
    const exported = await readFile(join(dir, file)).catch(error => {
      if (error.code === 'ENOENT') return undefined
      throw error
    })
    assert.equal(Boolean(exported), enabled, file)
    if (exported) assert.deepEqual(exported, await readFile(join(siteRoot, 'public', file)))
  }
  if (repoUrl) {
    const contributing = await readFile(join(dir, 'docs/contributing/build-from-source.html'), 'utf8')
    assert.ok(contributing.includes(`git clone ${repoUrl.endsWith('.git') ? repoUrl : repoUrl + '.git'}`))
  }
  return count
}
