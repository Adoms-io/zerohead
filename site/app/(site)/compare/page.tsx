import { EditorialPage } from '../../../components/EditorialPage'
import { content } from '../../../lib/content/load'
import { articleMetadata } from '../../../lib/seo'

const page = () => content().guides[1].index

export function generateMetadata() {
  return articleMetadata(page())
}

export default function Index() {
  return <EditorialPage page={page()} kind="collection" />
}
