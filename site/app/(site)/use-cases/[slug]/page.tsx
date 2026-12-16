import { notFound } from 'next/navigation'
import { EditorialPage } from '../../../../components/EditorialPage'
import { content } from '../../../../lib/content/load'
import { articleMetadata } from '../../../../lib/seo'

export const dynamicParams = false

export function generateStaticParams() {
  return content().guides[0].details.map(page => ({ slug: page.path.split('/').at(-1)! }))
}

type Props = { params: Promise<{ slug: string }> }

async function guide(params: Props['params']) {
  const { slug } = await params
  const page = content().pages.get('/use-cases/' + slug)
  if (!page) notFound()
  return page
}

export async function generateMetadata({ params }: Props) {
  return articleMetadata(await guide(params))
}

export default async function Guide({ params }: Props) {
  return <EditorialPage page={await guide(params)} parent={['Use cases', '/use-cases']} />
}
