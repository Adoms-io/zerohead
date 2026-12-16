import { content } from '../../lib/content/load'
import { sitemap } from '../../lib/content/feeds'

export const dynamic = 'force-static'

export function GET() {
  return new Response(sitemap(content()), { headers: { 'Content-Type': 'application/xml; charset=utf-8' } })
}
