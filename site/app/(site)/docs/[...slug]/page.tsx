import { notFound } from 'next/navigation'
import { Article } from '../../../../components/content/Article'
import { DocsToc } from '../../../../components/DocsToc'
import { DocsTree } from '../../../../components/DocsTree'
import { JsonLd, SocialMetadata } from '../../../../components/PageMetadata'
import { SiteLink } from '../../../../components/SiteLink'
import { content, installPath } from '../../../../lib/content/load'
import { articleGraph, articleMetadata } from '../../../../lib/seo'

export const dynamicParams = false

export function generateStaticParams() {
  return content().docs.map(({ path }) => ({ slug: path.split('/').slice(2) }))
}

type Props = { params: Promise<{ slug: string[] }> }

async function docPage(params: Props['params']) {
  const { slug } = await params
  const page = content().pages.get('/docs/' + slug.join('/'))
  if (!page) notFound()
  return page
}

export async function generateMetadata({ params }: Props) {
  return articleMetadata(await docPage(params))
}

export default async function Documentation({ params }: Props) {
  const page = await docPage(params)
  const { docExportOrder, groups, source, repoUrl } = content()
  const index = docExportOrder.indexOf(page)
  const previous = docExportOrder[index - 1]
  const next = docExportOrder[index + 1]
  const group = groups.find(group => group.children.some(item => item.path === page.path))!
  const parent = page.path === installPath ? undefined : ['Docs', installPath] as [string, string]
  const { title } = articleMetadata(page)

  return <>
    <SocialMetadata path={page.path} title={String(title)} description={page.description} />
    <JsonLd value={articleGraph(page, parent, group.title)} />
    <div className="inner docs">
      <div className="tree-wrap"><DocsTree groups={groups} path={page.path} /></div>
      <main id="main" className="article">
        <p className="crumb">{group.title}</p>
        <h1>{page.title}</h1>
        <p className="lede">{page.description}</p>
        {source.docsNotice && <div className="prose"><div className="note source-note">{source.docsNotice}</div></div>}
        <Article page={page} />
        <nav className="pager" aria-label="Pages">
          {previous && <SiteLink className="prev" href={previous.path}>Previous<b>{previous.title}</b></SiteLink>}
          {next && <SiteLink className="next" href={next.path}>Next<b>{next.title}</b></SiteLink>}
        </nav>
        {repoUrl && <p className="edit"><a href={`${repoUrl}/edit/main/site/content/${page.file}`}>Edit this page</a></p>}
      </main>
      <DocsToc key={page.path} headings={page.toc} />
    </div>
  </>
}
