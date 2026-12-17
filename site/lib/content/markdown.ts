import type { Element, Root, RootContent } from 'hast'
import type { Root as MarkdownRoot } from 'mdast'
import type { ContainerDirective, Directives } from 'mdast-util-directive'
import GithubSlugger from 'github-slugger'
import directive from 'remark-directive'
import gfm from 'remark-gfm'
import parse from 'remark-parse'
import rehype from 'remark-rehype'
import { unified } from 'unified'

interface Block {
  name: 'note' | 'clone-command'
  start: number
  end: number
}

// Use Markdown's own code nodes to recognize fences in lists and blockquotes.
function mdcBlocks(body: string, file: string) {
  const lines = body.split('\n')
  const literal = new Set<number>()
  function markCode(node: MarkdownRoot | MarkdownRoot['children'][number] | { type: string; children?: unknown[] }) {
    if (node.type === 'code' && 'position' in node && node.position) {
      for (let line = node.position.start.line; line <= node.position.end.line; line++) literal.add(line - 1)
    }
    if ('children' in node) node.children?.forEach(child => markCode(child as MarkdownRoot['children'][number]))
  }
  markCode(unified().use(parse).parse(body))
  const blocks: Block[] = []
  let open: Omit<Block, 'end'> | undefined
  const fail = (line: number, reason: string): never => { throw new Error(`${file}:${line + 1}: ${reason}`) }
  lines.forEach((line, index) => {
    if (literal.has(index)) return
    const match = /^ {0,3}::(.*)$/.exec(line)
    if (!match) return
    const name = match[1].trimEnd()
    if (!name) {
      if (!open) return fail(index, 'Unexpected MDC closing marker')
      if (open.name === 'clone-command' && lines.slice(open.start + 1, index).some(value => value.trim())) {
        fail(open.start, 'clone-command must be empty')
      }
      blocks.push({ ...open, end: index })
      open = undefined
    } else {
      if (open) fail(index, 'MDC blocks cannot be nested')
      if (name !== 'note' && name !== 'clone-command') return fail(index, `Unknown MDC directive ${name}`)
      open = { name, start: index }
    }
  })
  if (open) fail(open.start, `Unclosed MDC directive ${open.name}`)
  return { lines, blocks }
}

export function formatFeedMarkdown(body: string, file: string, clone: string) {
  const { lines, blocks } = mdcBlocks(body, file)
  for (const { start, end, name } of blocks.reverse()) {
    const replacement = name === 'clone-command'
      ? (clone ? [`\`\`\`sh\n${clone}\n\`\`\``] : [])
      : lines.slice(start + 1, end).join('\n').trim().split('\n')
        .map((line, index) => index === 0 ? `> Note: ${line}` : line ? `> ${line}` : '>')
    // The original feed consumes blank lines immediately after an MDC block.
    let next = end + 1
    while (next < lines.length && !lines[next].trim()) next++
    lines.splice(start, next - start, ...replacement)
  }
  return lines.join('\n').replace(/\n{3,}/g, '\n\n').trim()
}

export interface Heading { id: string; text: string }

const codeBlock = (code: string): Element => ({
  type: 'element', tagName: 'pre', properties: {}, children: [{
    type: 'element', tagName: 'code', properties: { className: ['language-sh'] },
    children: [{ type: 'text', value: code }],
  }],
})

export function textOf(node: Root | RootContent): string {
  if (node.type === 'text') return node.value
  return 'children' in node ? node.children.map(textOf).join('') : ''
}

export function compileMarkdown(body: string, file: string, clone = '') {
  const { lines, blocks } = mdcBlocks(body, file)
  for (const { start, end, name } of blocks) {
    lines[start] = `:::${name}`
    lines[end] = ':::'
  }
  const processor = unified().use(parse).use(gfm).use(directive).use(rehype, {
    handlers: {
      containerDirective(state, node: ContainerDirective) {
        return { type: 'element', tagName: node.name, properties: {}, children: state.all(node) }
      },
      // Inline colon syntax is ordinary text on this site.
      textDirective(_state, node: Directives) {
        const { start, end } = node.position!
        return { type: 'text', value: lines.join('\n').slice(start.offset, end.offset) }
      },
    },
  })
  const input = lines.join('\n')
  const tree = processor.runSync(processor.parse(input)) as Root
  const slugger = new GithubSlugger()

  function normalize(parent: Root | Element) {
    parent.children = parent.children.filter((node, index, siblings) => node.type !== 'text' || !/^\n+$/.test(node.value) ||
      (parent.type === 'element' && parent.tagName === 'li' && siblings[index + 1]?.type === 'element' &&
        ['ol', 'ul'].includes((siblings[index + 1] as Element).tagName))) as typeof parent.children
    for (const node of parent.children) {
      if (node.type !== 'element') continue
      delete node.properties.align
      if (node.tagName === 'li') {
        node.children = node.children.filter((child, index, siblings) => child.type !== 'text' ||
          !/^\n+$/.test(child.value) || (index > 0 && siblings[index + 1]?.type === 'element' &&
            ['ol', 'ul'].includes((siblings[index + 1] as Element).tagName)))
        let hadParagraph = false
        node.children = node.children.flatMap(child => {
          if (child.type !== 'element' || child.tagName !== 'p') return [child]
          const prefix: Element[] = hadParagraph ? [{ type: 'element', tagName: 'br', properties: {}, children: [] }] : []
          hadParagraph = true
          return [...prefix, ...child.children]
        })
      }
      if (/^h[1-6]$/.test(node.tagName)) {
        node.properties.id = slugger.slug(textOf(node)).replace(/-+/g, '-').replace(/^-|-$/g, '').replace(/^(\d)/, '_$1')
      }
      for (const attr of ['href', 'src']) {
        const url = node.properties[attr]
        if (typeof url === 'string' && (/^\s*\/\//.test(url) ||
          (/^[a-z][a-z\d+.-]*:/i.test(url.trim()) && !/^(https?|mailto):/i.test(url.trim())))) {
          throw new Error(`${file}: unsupported ${attr} ${url}`)
        }
      }
      normalize(node)
    }
  }
  normalize(tree)
  const toc = tree.children.flatMap(node =>
    node.type === 'element' && node.tagName === 'h2'
      ? [{ id: String(node.properties.id), text: textOf(node).trim() }]
      : [],
  )

  // The search endpoint describes the Markdown, before public clone expansion.
  const searchTree = tree
  const article: Root = {
    type: 'root',
    children: tree.children.flatMap(node => node.type === 'element' && node.tagName === 'clone-command'
      ? clone ? [{ ...node, children: [codeBlock(clone)] }] : []
      : [node]),
  }
  return { article, toc, searchTree }
}
