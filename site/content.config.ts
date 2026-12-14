import { defineCollection, defineContentConfig, z } from '@nuxt/content'
import { installPage, installWords } from './installer'

const link = z.object({
  label: z.string(),
  to: z.string()
})

const chapter = z.object({
  id: z.enum(['teams', 'guardrails', 'local', 'integrations']),
  headline: z.string(),
  copy: z.string(),
  links: z.array(link)
})

const faqItem = z.object({
  question: z.string(),
  answer: z.string()
})

export default defineContentConfig({
  collections: {
    // The docs: every Markdown file under content/docs is a page at /docs/...; each folder's
    // .navigation.yml names its group in the tree. The Install page has three versions, picked by
    // the installer switches (installer.ts); all live at /docs/get-started/install.
    docs: defineCollection({
      type: 'page',
      source: {
        include: 'docs/**',
        exclude: ['1.install-coming.md', '1.install.md', '1.install-everywhere.md']
          .filter(page => page !== installPage)
          .map(page => `docs/1.get-started/${page}`)
      }
    }),
    // The privacy policy at /privacy (app/pages/privacy.vue). Every sentence must be true of the code.
    privacy: defineCollection({ type: 'page', source: 'privacy.md' }),
    changelog: defineCollection({ type: 'page', source: 'changelog.md' }),
    useCases: defineCollection({ type: 'page', source: 'use-cases/**' }),
    compare: defineCollection({ type: 'page', source: 'compare/**' }),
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
        primary: link,
        secondary: link,
        explore: link,
        installGuide: link,
        stageCaption: z.string(),
        chapters: z.array(chapter),
        faq: z.object({
          title: z.string(),
          items: z.array(faqItem),
          licenseQuestion: z.string()
        }),
        momentum: z.object({
          summary: z.string(),
          useCases: z.array(link),
          comparisons: z.array(link)
        }),
        closing: z.object({
          headline: z.string(),
          subcopy: z.string(),
          primary: link,
          secondary: link
        })
      })
    }),
    // The words that depend on whether the installer is out: the end of the status line and the
    // install section of the home page. Only one file is loaded, picked by the installer switches
    // (installer.ts): content/install/ready.yml (the Linux command), ready-everywhere.yml (the
    // commands for Linux, macOS and Windows) or coming.yml (no command). The other files' words
    // never reach the build.
    install: defineCollection({
      type: 'data',
      source: `install/${installWords}`,
      schema: z.object({
        status: z.string(),
        start: z.object({
          title: z.string(),
          code: z.string().optional(),
          // Commands with a line naming where each runs, in place of `code`.
          commands: z.array(z.object({ label: z.string(), code: z.string(), note: z.string().optional(), systems: z.array(z.enum(['linux', 'macos', 'windows'])).optional() })).optional(),
          // The words of the fold that holds the other systems' commands.
          others: z.string().optional(),
          scripts: z.array(z.object({ label: z.string(), href: z.string() })).optional(),
          requires: z.string().optional(),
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
        trustSource: z.string(),
        faqLicense: z.string(),
        // A notice at the top of every docs page (private only).
        docsNotice: z.string().optional(),
        // `::clone-command` in the docs: {repo} is the repository address, {folder} its last part (public only).
        clone: z.string().optional()
      })
    })
  }
})
