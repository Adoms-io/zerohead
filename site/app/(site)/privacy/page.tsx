import { EditorialPage } from '../../../components/EditorialPage'
import { content } from '../../../lib/content/load'
import { articleMetadata } from '../../../lib/seo'

const page = () => content().pages.get('/privacy')!

export function generateMetadata() {
  return articleMetadata(page())
}

export default function Privacy() {
  return <EditorialPage page={page()} />
}
