'use client'

import type Fuse from 'fuse.js'
import { File, Hash, Search, X } from 'lucide-react'
import { useEffect, useRef, useState, type KeyboardEvent } from 'react'
import type { DocGroup } from '../lib/content/load'
import type { SearchSection } from '../lib/content/search'
import { SiteLink } from './SiteLink'

type SearchData = { sections: SearchSection[]; index: Fuse<SearchSection> }
let cached: Promise<SearchData> | undefined

function searchData() {
  return cached ??= Promise.all([
    fetch('/search.json').then(async response => {
      if (!response.ok) throw new Error('Search index is unavailable')
      return await response.json() as SearchSection[]
    }),
    import('fuse.js').then(module => module.default),
  ]).then(([sections, FuseIndex]) => ({
    sections,
    index: new FuseIndex(sections, {
      ignoreLocation: true,
      threshold: 0.35,
      keys: [
        { name: 'title', weight: 5 },
        { name: 'titles', weight: 2 },
        { name: 'content', weight: 1 },
      ],
    }),
  })).catch(error => {
    cached = undefined
    throw error
  })
}

function snippets(text: string, term: string) {
  if (!term) return text
  const needle = term.toLowerCase()
  const index = text.toLowerCase().indexOf(needle)
  if (index < 0) return text
  const begin = Math.max(0, index - 25)
  return <>{begin > 0 && '…'}{text.slice(begin, index)}<mark>{text.slice(index, index + term.length)}</mark>
    {text.slice(index + term.length)}</>
}

function rank(section: SearchSection, term: string) {
  if (!section.title.toLowerCase().includes(term.toLowerCase())) return 2
  return section.level === 1 ? 0 : 1
}

export function SearchDialog({ close, groups }: { close: () => void; groups: DocGroup[] }) {
  const dialog = useRef<HTMLDialogElement>(null)
  const input = useRef<HTMLInputElement>(null)
  const closeRef = useRef(close)
  useEffect(() => { closeRef.current = close }, [close])
  const [data, setData] = useState<SearchData>()
  const [failed, setFailed] = useState(false)
  const [query, setQuery] = useState('')
  const [active, setActive] = useState(0)
  const [attempt, setAttempt] = useState(0)

  useEffect(() => {
    const modal = dialog.current!
    modal.showModal()
    input.current?.focus()
    function onHashChange() { modal.close(); closeRef.current() }
    window.addEventListener('hashchange', onHashChange)
    return () => {
      modal.close()
      window.removeEventListener('hashchange', onHashChange)
    }
  }, [])

  useEffect(() => {
    let mounted = true
    searchData().then(result => { if (mounted) setData(result) }, () => { if (mounted) setFailed(true) })
    return () => { mounted = false }
  }, [attempt])

  const term = query.trim()
  const matches = term
    ? (data?.index.search(term).map(result => result.item).sort((a, b) => rank(a, term) - rank(b, term)).slice(0, 20) ?? [])
    : (data?.sections.filter(section => section.level === 1).slice(0, 20) ?? [])
  const byGroup = new Map<string, SearchSection[]>()
  for (const result of matches) {
    const groupPath = result.id.split('/').slice(0, 3).join('/')
    const label = groups.find(group => group.path === groupPath)?.title ?? 'Docs'
    const group = byGroup.get(label) ?? []
    group.push(result)
    byGroup.set(label, group)
  }
  const results = [...byGroup.values()].flat()

  function dismiss() {
    dialog.current?.close()
    close()
  }

  function optionId(index: number) { return `search-option-${index}` }

  function handleKey(event: KeyboardEvent<HTMLInputElement>) {
    if (!results.length) return
    if (event.key === 'Enter') {
      event.preventDefault()
      document.getElementById(optionId(active))?.click()
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      const offset = event.key === 'ArrowDown' ? 1 : -1
      const index = (active + offset + results.length) % results.length
      setActive(index)
      document.getElementById(optionId(index))?.scrollIntoView({ block: 'nearest' })
    }
  }

  return <dialog ref={dialog} className="search-dialog" aria-label="Search the docs"
    onCancel={event => { event.preventDefault(); dismiss() }}
    onClick={event => { if (event.target === dialog.current) dismiss() }}>
    <div className="search-panel">
      <div className="search-input-row">
        <Search className="i" aria-hidden="true" />
        <input ref={input} type="search" placeholder="Search the docs" aria-label="Search the docs"
          role="combobox" aria-expanded={true} aria-autocomplete="list" aria-controls="search-results"
          aria-activedescendant={results.length ? optionId(active) : undefined} value={query}
          onChange={event => { setQuery(event.target.value); setActive(0) }} onKeyDown={handleKey} />
        <button className="search-close" type="button" aria-label="Close search" onClick={dismiss}>
          <X className="i" aria-hidden="true" />
        </button>
      </div>
      {failed && <p className="search-status" role="status">Search is unavailable.{' '}
        <button type="button" onClick={() => { setFailed(false); setAttempt(attempt + 1) }}>Try again</button>
      </p>}
      {!data && !failed && <p className="search-status" role="status">Loading…</p>}
      {data && !results.length && <p className="search-status" role="status">No results found.</p>}
      <div id="search-results" className="search-results" role="listbox" aria-label="Search results">
        {[...byGroup].map(([label, sections]) => (
          <div className="search-group" role="group" aria-label={label} key={label}>
            <p className="search-group-title">{label}</p>
            {sections.map(section => {
              const index = results.indexOf(section)
              const Icon = section.level === 1 ? File : Hash
              const activeResult = index === active
              const Element = section.id.includes('#') ? 'a' : SiteLink
              return <Element key={section.id} href={section.id} id={optionId(index)} role="option"
                tabIndex={-1} aria-selected={activeResult} onMouseMove={() => setActive(index)} onClick={dismiss}>
                <Icon className="i" aria-hidden="true" />
                <span className="search-result-label">
                  {section.titles.length > 0 && <span className="search-result-context">{section.titles.join(' > ')} {'> '}</span>}
                  <span className="search-result-title">{snippets(section.title, term)}</span>
                  {term && section.content && <span className="search-result-context"> {snippets(section.content, term)}</span>}
                </span>
              </Element>
            })}
          </div>
        ))}
      </div>
    </div>
  </dialog>
}
