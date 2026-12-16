import { content } from '../../lib/content/load'
import { conciseFeed } from '../../lib/content/feeds'

export const dynamic = 'force-static'

export function GET() {
  return new Response(conciseFeed(content()), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } })
}
