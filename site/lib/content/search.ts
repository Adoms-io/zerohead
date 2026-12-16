import type { RootContent } from 'hast'
import { type Manifest, type Page } from './load.ts'
import { textOf } from './markdown.ts'

export interface SearchSection {
  id: string
  title: string
  titles: string[]
  content: string
  level: number
}

const inline = new Set(['a', 'abbr', 'b', 'bdi', 'bdo', 'cite', 'code', 'data', 'del', 'dfn', 'em', 'i', 'img', 'ins',
  'kbd', 'mark', 'q', 's', 'samp', 'small', 'span', 'strong', 'sub', 'sup', 'time', 'u', 'var', 'wbr'])

function sectionText(root: RootContent) {
  let text = ''
  let boundary = false
  function visit(node: RootContent) {
    if (node.type === 'text') {
      if (!node.value) return
      if (boundary && text && !/\s$/.test(text) && !/^\s/.test(node.value)) text += ' '
      text += node.value
      boundary = false
    } else if (node.type === 'element') {
      const block = !inline.has(node.tagName)
      boundary ||= block
      node.children.forEach(visit)
      boundary ||= block
    }
  }
  visit(root)
  return text.trim()
}

function pageSections(page: Page): SearchSection[] {
  const sections: SearchSection[] = [{ id: page.path, title: page.title, titles: [], content: page.description.trim(), level: 1 }]
  const titles = [page.title]
  let previous = 0
  for (const node of page.searchTree.children) {
    const level = node.type === 'element' ? Number(node.tagName.match(/^h([1-6])$/)?.[1] ?? 0) : 0
    if (level && node.type === 'element') {
      const title = textOf(node).trim()
      if (level === 1) titles.length = 0
      else if (level < previous) titles.splice(level - 1, titles.length - 1)
      else if (level === previous) titles.pop()
      sections.push({ id: `${page.path}#${node.properties.id}`, title, titles: [...titles], content: '', level })
      titles.push(title)
      previous = level
    } else {
      const current = sections.at(-1)!
      const text = sectionText(node)
      if (sections.length > 1 || current.content !== text) current.content = `${current.content} ${text}`.trim()
    }
  }
  return sections
}

export function searchIndex(manifest: Manifest) {
  return manifest.docExportOrder.flatMap(pageSections)
}
