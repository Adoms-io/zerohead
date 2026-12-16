// The website and its docs. `pnpm generate` writes the whole site as static files to .output/public.
//
// Nuxt Studio (the in-browser editor) is loaded only by `nuxt dev`, or by a build with STUDIO=1
// for an editing deployment (README.md). The public static build never contains it.

import { readFileSync } from 'node:fs'
import { rm } from 'node:fs/promises'
import { join } from 'node:path'
import { installPage, installerReady, macosWindowsReady } from './installer'

const cargoToml = readFileSync(new URL('../Cargo.toml', import.meta.url), 'utf8')
const workspacePackage = cargoToml.match(/\[workspace\.package\]([\s\S]*?)(?:\n\[|$)/)?.[1] ?? ''
const appVersion = workspacePackage.match(/^\s*version\s*=\s*"([^"]+)"/m)?.[1]
if (!appVersion) throw new Error('Could not read [workspace.package] version from ../Cargo.toml')

const studio = process.env.NODE_ENV === 'development' || process.env.STUDIO === '1'

export default defineNuxtConfig({
  modules: ['@nuxt/ui', '@nuxt/content', ...(studio ? ['nuxt-studio'] : [])],

  compatibilityDate: '2026-11-01',
  telemetry: false,
  devtools: { enabled: false },

  css: ['~/assets/css/main.css'],

  app: {
    head: {
      htmlAttrs: { lang: 'en' },
      script: [{ src: '/appearance.js', tagPriority: 'critical' }],
      link: [{ rel: 'icon', type: 'image/svg+xml', href: '/favicon.svg' }]
    }
  },

  runtimeConfig: {
    installerReady,
    macosWindowsReady,
    installPage,
    public: {
      appVersion,
      // NUXT_PUBLIC_SITE_URL: the site's own address, for canonical links, the sitemap and social tags.
      siteUrl: 'https://zerohead.app',
      // NUXT_PUBLIC_REPO_URL: the GitHub repository, e.g. https://github.com/<owner>/<repo>.
      // Empty: no GitHub links and no "Edit this page" (the repository is private today).
      repoUrl: ''
    }
  },

  // Fonts come from @zerohead/design; the theme follows the system through design/tokens.css,
  // so neither @nuxt/fonts nor the colour-mode script is needed.
  // Prose components are the site's own (app/components/content), not Nuxt UI's.
  ui: {
    fonts: false,
    colorMode: false,
    prose: false
  },

  // Icons are bundled from the installed Lucide set; nothing is fetched from an icon service.
  // Rendered as inline <svg>, so no icon CSS is written into the pages.
  icon: {
    mode: 'svg',
    provider: 'none',
    fallbackToApi: false,
    serverBundle: { collections: ['lucide'] },
    clientBundle: {
      scan: true,
      // Icons Nuxt UI picks by name at run time (search, code blocks, callouts).
      icons: [
        'lucide:search', 'lucide:x', 'lucide:copy', 'lucide:copy-check', 'lucide:check',
        'lucide:chevron-right', 'lucide:chevron-left', 'lucide:chevron-down', 'lucide:arrow-left',
        'lucide:arrow-right', 'lucide:arrow-down', 'lucide:file', 'lucide:file-text', 'lucide:hash',
        'lucide:info', 'lucide:loader-circle', 'lucide:menu', 'lucide:corner-down-left',
        'lucide:terminal', 'lucide:square-terminal'
      ]
    }
  },

  content: {
    experimental: { sqliteConnector: 'native' },
    build: {
      markdown: {
        // Code stays plain text in the code colour: no syntax colours outside the tokens.
        highlight: false,
        toc: { depth: 2, searchDepth: 2 }
      }
    }
  },

  routeRules: {
    '/docs': { redirect: '/docs/get-started/install' }
  },

  // public/install.sh is served only once the installer switch is on, and public/install.ps1 only
  // once the macOS and Windows switch is on too (installer.ts).
  hooks: {
    'nitro:build:public-assets': async (nitro) => {
      if (!installerReady) await rm(join(nitro.options.output.publicDir, 'install.sh'), { force: true })
      if (!macosWindowsReady) await rm(join(nitro.options.output.publicDir, 'install.ps1'), { force: true })
    }
  },

  nitro: {
    hooks: {
      // The Lucide icons are rendered with an empty style="" attribute. A Content-Security-Policy
      // blocks any style attribute, empty ones included (scripts/csp.mjs), and it does nothing.
      'prerender:generate': (route) => {
        if (route.fileName?.endsWith('.html') && route.contents) route.contents = route.contents.replaceAll(' style=""', '')
      }
    },
    prerender: {
      crawlLinks: true,
      failOnError: true,
      // Write /docs/x as docs/x.html, so the address has no trailing slash.
      autoSubfolderIndex: false,
      routes: ['/', '/sitemap.xml', '/robots.txt', '/llms.txt', '/llms-full.txt', '/search.json', '/changelog', '/use-cases', '/compare', '/stats']
    }
  },

  // 404.html is app/error.vue rendered at build time, not an empty client-side shell.
  experimental: { prerenderErrorPages: true },

  vite: {
    server: {
      // design/ is linked from outside this folder (link:../design).
      fs: { allow: ['..'] }
    }
  }
})
