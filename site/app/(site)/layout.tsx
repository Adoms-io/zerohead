import type { ReactNode } from 'react'
import { SiteBar } from '../../components/SiteBar'
import { SiteFooter } from '../../components/SiteFooter'
import { content } from '../../lib/content/load'

export default function SiteLayout({ children }: { children: ReactNode }) {
  const { groups, repoUrl } = content()
  return <>
    <a className="skip" href="#main">Skip to content</a>
    <div className="site">
      <SiteBar groups={groups} repoUrl={repoUrl} />
      {children}
      <SiteFooter repoUrl={repoUrl} />
    </div>
  </>
}
