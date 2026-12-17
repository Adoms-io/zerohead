import { content } from '../../lib/content/load'
import { fullFeed } from '../../lib/content/feeds'

export const dynamic = 'force-static'

export function GET() {
  return new Response(fullFeed(content()), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } })
}
