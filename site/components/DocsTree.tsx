import { Fragment } from 'react'
import type { DocGroup } from '../lib/content/load'

export function DocsTree({ groups, path, idPrefix = 'tree' }: { groups: DocGroup[]; path: string; idPrefix?: string }) {
  return <nav className="tree" aria-label="Docs">
    {groups.map(group => {
      const id = `${idPrefix}-${group.path.split('/').at(-1)}`
      return <Fragment key={group.path}>
        <p id={id} className="group">{group.title}</p>
        <ul aria-labelledby={id}>
          {group.children.map(item => <li key={item.path}>
            <a href={item.path} aria-current={path === item.path ? 'page' : undefined}>{item.title}</a>
          </li>)}
        </ul>
      </Fragment>
    })}
  </nav>
}
