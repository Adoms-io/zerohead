import type { ComponentProps } from 'react'
import { Fragment, jsx, jsxs } from 'react/jsx-runtime'
import { toJsxRuntime, type Components } from 'hast-util-to-jsx-runtime'
import { type Page } from '../../lib/content/load'
import { textOf } from '../../lib/content/markdown'
import { CloneCommand } from './CloneCommand'
import { Note } from './Note'
import { ProsePre } from './ProsePre'

function heading(Tag: 'h2' | 'h3' | 'h4' | 'h5' | 'h6') {
  return function Heading({ id, children }: ComponentProps<typeof Tag>) {
    return <Tag id={id}><a href={'#' + id}>{children}</a></Tag>
  }
}

const components: Partial<Components> = {
  h2: heading('h2'),
  h3: heading('h3'),
  h4: heading('h4'),
  h5: heading('h5'),
  h6: heading('h6'),
  pre: ({ node, children }) => <ProsePre code={node ? textOf(node) : ''}>{children}</ProsePre>,
}
Object.assign(components, { note: Note, 'clone-command': CloneCommand })

export function Article({ page }: { page: Page }) {
  return <div className="prose">{toJsxRuntime(page.article, {
    Fragment, jsx, jsxs, components, passNode: true, tableCellAlignToStyle: false,
  })}</div>
}
