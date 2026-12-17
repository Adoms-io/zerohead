import { EditorialPage } from '../../../components/EditorialPage'
import { content } from '../../../lib/content/load'
import { articleMetadata } from '../../../lib/seo'

const page = () => content().pages.get('/changelog')!

export function generateMetadata() {
  return articleMetadata(page())
}

export default function Changelog() {
  return <EditorialPage page={page()} kind="release" />
}
