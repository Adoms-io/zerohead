import { queryCollection } from '@nuxt/content/nitro'

export default defineEventHandler(async (event) => {
  const site = useRuntimeConfig(event).public.siteUrl.replace(/\/$/, '')
  const pages = await queryCollection(event, 'docs').where('extension', '=', 'md').select('path').all()
  const urls = ['/', '/privacy', ...pages.map(p => p.path)].map(p => `  <url><loc>${site}${p}</loc></url>`)
  setHeader(event, 'content-type', 'application/xml; charset=utf-8')
  return `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${urls.join('\n')}\n</urlset>\n`
})
