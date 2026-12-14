import { queryCollection } from '@nuxt/content/nitro'

export default defineEventHandler(async (event) => {
  const site = useRuntimeConfig(event).public.siteUrl.replace(/\/$/, '')
  const [docs, useCases, compare] = await Promise.all([
    queryCollection(event, 'docs').where('extension', '=', 'md').select('path').all(),
    queryCollection(event, 'useCases').where('extension', '=', 'md').select('path').all(),
    queryCollection(event, 'compare').where('extension', '=', 'md').select('path').all()
  ])
  const paths = [
    '/',
    '/changelog',
    '/stats',
    '/use-cases',
    ...useCases.map(p => p.path).filter(p => p !== '/use-cases'),
    '/compare',
    ...compare.map(p => p.path).filter(p => p !== '/compare'),
    '/privacy',
    ...docs.map(p => p.path)
  ]
  const unique = [...new Set(paths)]
  const urls = unique.map(p => `  <url><loc>${site}${p}</loc></url>`)
  setHeader(event, 'content-type', 'application/xml; charset=utf-8')
  return `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${urls.join('\n')}\n</urlset>\n`
})
