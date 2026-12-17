import { Article } from './content/Article'
import { JsonLd, SocialMetadata } from './PageMetadata'
import { SiteLink } from './SiteLink'
import { type Page } from '../lib/content/load'
import { articleGraph, articleMetadata, pageGraph } from '../lib/seo'

export function EditorialPage({ page, parent, kind }: {
  page: Page
  parent?: [string, string]
  kind?: 'collection' | 'release'
}) {
  const { path, title, description } = page
  const structured = parent ? articleGraph(page, parent)
    : kind ? pageGraph(path, title, description, kind === 'collection') : undefined
  const extraClass = kind === 'collection' ? ' guide-index' : kind === 'release' ? ' release-log' : ''
  return <>
    <SocialMetadata path={path} title={String(articleMetadata(page).title)} description={description} />
    {structured && <JsonLd value={structured} />}
    <main id="main" className={'inner article legal' + extraClass}>
      {parent && <p className="crumb"><SiteLink className="crumb-link" href={parent[1]}>{parent[0]}</SiteLink></p>}
      <h1>{title}</h1>
      <p className="lede">{description}</p>
      <Article page={page} />
    </main>
  </>
}
