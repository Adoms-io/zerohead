import { queryCollectionSearchSections } from '@nuxt/content/nitro'

// The docs' search data, written as a static file at build time. The search box fetches it the
// first time it opens, so search works on the static site with no server.
export default defineEventHandler(event => queryCollectionSearchSections(event, 'docs'))
