import { content } from '../../lib/content/load'
import { robots } from '../../lib/content/feeds'

export const dynamic = 'force-static'

export function GET() {
  return new Response(robots(content()), { headers: { 'Content-Type': 'text/plain; charset=utf-8' } })
}
