import { content } from '../../lib/content/load'
import { searchIndex } from '../../lib/content/search'

export const dynamic = 'force-static'

export function GET() {
  return Response.json(searchIndex(content()))
}
