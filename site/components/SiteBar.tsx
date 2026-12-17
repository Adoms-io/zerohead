'use client'

import { Menu, Search, X } from 'lucide-react'
import { usePathname } from 'next/navigation'
import { useEffect, useRef, useState } from 'react'
import type { DocGroup } from '../lib/content/load'
import { DocsTree } from './DocsTree'
import { SearchDialog } from './SearchDialog'
import { SiteAppearance } from './SiteAppearance'
import { SiteLink } from './SiteLink'
import { SiteMark } from './SiteMark'

const install = '/docs/get-started/install'
const links = [
  ['Docs', install, '/docs'],
  ['Use cases', '/use-cases', '/use-cases'],
  ['Compare', '/compare', '/compare'],
  ['Changelog', '/changelog', '/changelog'],
]

export function SiteBar({ groups, repoUrl }: { groups: DocGroup[]; repoUrl: string }) {
  const path = usePathname()
  const [menuPath, setMenuPath] = useState<string | null>(null)
  const [search, setSearch] = useState<{ path: string; opener: HTMLElement | null } | null>(null)
  const menuButton = useRef<HTMLButtonElement>(null)
  const searchButton = useRef<HTMLButtonElement>(null)
  const menuOpen = menuPath === path
  const searchOpen = search?.path === path

  useEffect(() => {
    setMenuPath(null)
    setSearch(null)
  }, [path])

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault()
        const active = document.activeElement
        const opener = menuOpen ? menuButton.current : active instanceof HTMLElement && active !== document.body
          ? active : searchButton.current?.getClientRects().length ? searchButton.current : menuButton.current
        setMenuPath(null)
        setSearch(current => current?.path === path ? current : { path, opener })
      } else if (event.key === 'Escape' && menuOpen && !searchOpen) {
        const inside = document.getElementById('site-menu')?.contains(document.activeElement)
        setMenuPath(null)
        if (inside) menuButton.current?.focus()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [menuOpen, path, searchOpen])

  function openSearch(opener: HTMLElement | null) {
    setMenuPath(null)
    setSearch({ path, opener })
  }

  function closeSearch() {
    setSearch(null)
    if (search?.opener?.isConnected) search.opener.focus()
  }

  const MenuIcon = menuOpen ? X : Menu
  return <>
    <header className="bar">
      <div className="inner">
        <SiteLink className="brand" href="/" aria-current={path === '/' ? 'page' : undefined}><SiteMark />zerohead</SiteLink>
        <nav className="links" aria-label="Site">
          {links.map(([title, href, section]) => <SiteLink key={href} href={href}
            aria-current={path === section || path.startsWith(section + '/') ? 'page' : undefined}>{title}</SiteLink>)}
          {repoUrl && <a href={repoUrl}>GitHub</a>}
        </nav>
        <div className="bar-end">
          <SiteAppearance />
          <button ref={searchButton} className="search" type="button" aria-label="Search the docs"
            onClick={event => openSearch(event.currentTarget)}>
            <Search className="i" aria-hidden="true" /><span>Search</span><kbd>Ctrl K</kbd>
          </button>
          <SiteLink className="btn main small" href={install} aria-current={path === install ? 'page' : undefined}>Get started</SiteLink>
          <button ref={menuButton} className="menu-btn" type="button" aria-label={menuOpen ? 'Close menu' : 'Menu'}
            aria-expanded={menuOpen} aria-controls="site-menu" onClick={() => setMenuPath(menuOpen ? null : path)}>
            <MenuIcon className="i" aria-hidden="true" />
          </button>
        </div>
      </div>
    </header>
    {menuOpen && <div id="site-menu" className="sheet">
      <div className="inner">
        <button className="row-link" type="button" onClick={() => openSearch(menuButton.current)}>Search the docs</button>
        <SiteLink href={install} aria-current={path === install ? 'page' : undefined}
          onClick={() => setMenuPath(null)}>Get started</SiteLink>
        {links.slice(1).map(([title, href]) =>
          <SiteLink key={href} href={href} aria-current={path === href ? 'page' : undefined}
            onClick={() => setMenuPath(null)}>{title}</SiteLink>)}
        {repoUrl && <a href={repoUrl}>GitHub</a>}
        <DocsTree groups={groups} path={path} idPrefix="menu" />
      </div>
    </div>}
    {searchOpen && <SearchDialog close={closeSearch} groups={groups} />}
  </>
}
