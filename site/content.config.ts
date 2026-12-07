import { defineCollection, defineContentConfig, z } from '@nuxt/content'
import { installerReady } from './installer'

const row = z.object({
  title: z.string(),
  text: z.string(),
  note: z.string().optional()
})

export default defineContentConfig({
  collections: {
    // The docs: every Markdown file under content/docs is a page at /docs/...; each folder's
    // .navigation.yml names its group in the tree. The Install page has two versions, picked by the
    // installer switch (installer.ts); both live at /docs/get-started/install.
    docs: defineCollection({
      type: 'page',
      source: {
        include: 'docs/**',
        exclude: [installerReady ? 'docs/1.get-started/1.install-coming.md' : 'docs/1.get-started/1.install.md']
      }
    }),
    // The privacy policy at /privacy (app/pages/privacy.vue). Every sentence must be true of the code.
    privacy: defineCollection({ type: 'page', source: 'privacy.md' }),
    // The words of the home page that do not depend on whether the source is public. Edit
    // content/home.yml; the page's layout is in app/pages/index.vue. Every sentence must be true of
    // the code today (PRODUCT.md, "Evidence on Hand"). The file holds no comments, because saving it
    // from Nuxt Studio's form rewrites it and would drop them.
    home: defineCollection({
      type: 'data',
      source: 'home.yml',
      schema: z.object({
        title: z.string(),
        headline: z.string(),
        lede: z.string(),
        primary: z.object({ label: z.string(), to: z.string() }),
        secondary: z.object({ label: z.string(), to: z.string() }),
        shot: z.object({ src: z.string(), alt: z.string(), caption: z.string() }),
        sections: z.array(z.object({
          title: z.string(),
          intro: z.string().optional(),
          rows: z.array(row)
        }))
      })
    }),
    // The words that depend on whether the installer is out: the end of the status line and the
    // install section of the home page. Only one file is loaded, picked by the installer switch
    // (installer.ts): content/install/ready.yml (the command) or content/install/coming.yml (no
    // command). The other file's words never reach the build.
    install: defineCollection({
      type: 'data',
      source: installerReady ? 'install/ready.yml' : 'install/coming.yml',
      schema: z.object({
        status: z.string(),
        start: z.object({
          title: z.string(),
          code: z.string().optional(),
          text: z.string(),
          note: z.string().optional(),
          link: z.object({ label: z.string(), to: z.string() })
        })
      })
    }),
    // The words that depend on whether the source is public. Only one of the two files is loaded,
    // chosen when the site is built: content/source/public.yml when NUXT_PUBLIC_REPO_URL is set,
    // content/source/private.yml when it is empty. The other file's words never reach the build.
    source: defineCollection({
      type: 'data',
      source: process.env.NUXT_PUBLIC_REPO_URL ? 'source/public.yml' : 'source/private.yml',
      schema: z.object({
        // The page's description and the start of the status line under the buttons.
        description: z.string(),
        status: z.object({ lead: z.string(), text: z.string() }),
        // A notice at the top of every docs page (private only).
        docsNotice: z.string().optional(),
        // `::clone-command` in the docs: {repo} is the repository address, {folder} its last part (public only).
        clone: z.string().optional()
      })
    })
  }
})
