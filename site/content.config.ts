import { defineCollection, defineContentConfig, z } from '@nuxt/content'

const row = z.object({
  title: z.string(),
  text: z.string(),
  note: z.string().optional()
})

export default defineContentConfig({
  collections: {
    // The docs: every Markdown file under content/docs is a page at /docs/...; each folder's
    // .navigation.yml names its group in the tree.
    docs: defineCollection({
      type: 'page',
      source: 'docs/**'
    }),
    // The words of the home page. Edit content/home.yml; the page's layout is in app/pages/index.vue.
    // Every sentence must be true of the code today (PRODUCT.md, "Evidence on Hand"). The file holds
    // no comments, because saving it from Nuxt Studio's form rewrites it and would drop them.
    // `private` holds the words used while NUXT_PUBLIC_REPO_URL is empty (the source is not public):
    // they replace the description and status line, add a line above "Start it." commands, and add a
    // notice to every docs page.
    home: defineCollection({
      type: 'data',
      source: 'home.yml',
      schema: z.object({
        title: z.string(),
        description: z.string(),
        headline: z.string(),
        lede: z.string(),
        primary: z.object({ label: z.string(), to: z.string() }),
        secondary: z.object({ label: z.string(), to: z.string() }),
        status: z.object({ lead: z.string(), text: z.string() }),
        shot: z.object({ src: z.string(), alt: z.string(), caption: z.string() }),
        sections: z.array(z.object({
          title: z.string(),
          intro: z.string().optional(),
          rows: z.array(row)
        })),
        start: z.object({
          title: z.string(),
          code: z.string(),
          text: z.string(),
          link: z.object({ label: z.string(), to: z.string() })
        }),
        private: z.object({
          description: z.string(),
          status: z.object({ lead: z.string(), text: z.string() }),
          start: z.string(),
          docsNotice: z.string()
        })
      })
    })
  }
})
