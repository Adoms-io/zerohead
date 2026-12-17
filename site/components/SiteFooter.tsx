'use client'

import { usePathname } from 'next/navigation'
import { SiteLink } from './SiteLink'

export function SiteFooter({ repoUrl }: { repoUrl: string }) {
  const path = usePathname()
  return <footer className="foot">
    <div className="inner">
      <span className="brand">zerohead</span>
      {path !== '/' && <SiteLink href="/">Home</SiteLink>}
      <SiteLink href="/docs/get-started/install" aria-current={path === '/docs/get-started/install' ? 'page' : undefined}>Docs</SiteLink>
      <SiteLink href="/use-cases" aria-current={path === '/use-cases' ? 'page' : undefined}>Use cases</SiteLink>
      <SiteLink href="/compare" aria-current={path === '/compare' ? 'page' : undefined}>Compare</SiteLink>
      <SiteLink href="/changelog" aria-current={path === '/changelog' ? 'page' : undefined}>Changelog</SiteLink>
      <SiteLink href="/stats" aria-current={path === '/stats' ? 'page' : undefined}>Downloads</SiteLink>
      {repoUrl && <a href={repoUrl}>GitHub</a>}
      <SiteLink href="/privacy" aria-current={path === '/privacy' ? 'page' : undefined}>Privacy</SiteLink>
      <span>MIT license</span>
    </div>
  </footer>
}
