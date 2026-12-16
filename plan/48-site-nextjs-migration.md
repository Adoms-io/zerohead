# 48. Move zerohead.app to Next.js

> **Status** — Milestones 1–5 are complete on `feat/site-nextjs-migration`. Next.js builds from `site/`. Milestone 6 covers the production cutover. Owner decisions are in §9.

## 1. Why and what stays fixed

Build `site/` with the Next.js App Router and `output: "export"`. Keep the public site a directory of files. React lets the homepage and a future `/demo` use the same presentational components as `web/`. The first deliverable is the existing site, including its interactive Fieldnotes examples.

- **Every public address survives.** At this revision 49 Markdown files yield 47 published pages after choosing one of three Install files. Add Home and Downloads for **49 canonical pages**, plus a rendered `404.html`. Preserve fragments, query handling, status codes, canonicals, metadata, structured data, feeds, files and installer bytes. Capture the actual Nuxt export before porting (§7). Framework chunks may change names.
- **Same appearance and interaction.** Follow `DESIGN.md`, the linked `@zerohead/design` and the shipped CSS. Classic and Alpine each work in system, dark and light mode. Preserve the geometry from PR #194 (`1ad5fba7`), the first paint, keyboard navigation, reduced motion and phone menu.
- **Same host.** Reserve `/download/*` for the private R2 bucket `zerohead-downloads` and `/api/stats` for D1 `zerohead-site-stats`. These are the only `run_worker_first` paths. Leave `site/worker/download.js`, `site/wrangler.jsonc`, both SQL migrations, bindings, domain, analytics setting and release workflow untouched. Keep the strict HTTP CSP on every static page including unknown URLs. No extra runtime, cookies, hosted search, CDN assets or live company connections.
- **Outside this change** are redesign, copy edits, a CMS deployment, building `/demo`, converting `web/` to Next, changing the repo workspace or installing a Next adapter on Cloudflare. Supersede only the website implementation choices in `plan/07` §§4–5 when this ships.

Paths below are relative to `site/` unless they name another repo folder.

## 2. Routing and file map

Use one root `app/layout.tsx` for the HTML document. Put the normal bar, skip link, content and footer in `app/(site)/layout.tsx` so the error page can keep its small header. In this table `routes/` means `app/(site)/`, and component targets live in `components/`. Render content at build time. Mark only interactive boundaries with `'use client'`.

| Current file | Destination | Contract |
|---|---|---|
| `app/app.vue` | Both layouts, `SiteFooter.tsx`, `lib/seo.ts` | English, favicon, skip to `#main`, shared navigation, footer Home omission on `/`, optional GitHub |
| `app/app.config.ts` | `SearchDialog.tsx` and existing stylesheet | Token overlay, line, input radius, flat modal |
| `app/error.vue` | `app/not-found.tsx`, `app/error.tsx` | Static noindex 404 with mark, appearance controls and short footer. Client boundary for render failures. Build errors fail generation |
| `app/pages/index.vue` | `routes/page.tsx`, `InstallCommands.tsx`, `DownloadCount.tsx` | `/`, version, hero, six adapter links, stage, chapters, FAQ, guides, closing install section |
| `app/pages/docs/[...slug].vue` | `routes/docs/[...slug]/page.tsx`, `DocsToc.tsx` | 37 docs, crumb, private notice, tree, article, previous/next across groups, edit link, active h2 outline |
| `app/pages/use-cases/index.vue` | `routes/use-cases/page.tsx` | `/use-cases`, guide index |
| `app/pages/use-cases/[slug].vue` | `routes/use-cases/[slug]/page.tsx` | `solo-founders`, `coding-teams-with-git-worktrees`, `phone-and-telegram-approvals`, `budget-safe-agent-runs` |
| `app/pages/compare/index.vue` | `routes/compare/page.tsx` | `/compare`, guide index |
| `app/pages/compare/[slug].vue` | `routes/compare/[slug]/page.tsx` | `local-control-plane-vs-cloud-agent-platforms`, `zerohead-vs-terminal-tabs-and-cron-scripts` |
| `app/pages/changelog.vue` | `routes/changelog/page.tsx` | `/changelog`, release-log class, repeated heading IDs |
| `app/pages/privacy.vue` | `routes/privacy/page.tsx` | `/privacy`, legal article, effective date and email link |
| `app/pages/stats.vue` | `routes/stats/page.tsx`, `DownloadStats.tsx` | `/stats`, static Downloads heading, explanation and metadata, live totals and SVGs |
| `app/composables/useDownloadStats.ts` | `hooks/useDownloadStats.ts` | Typed shared client fetch for Home and Downloads (§5) |
| `app/components/NotFound.vue` | `NotFound.tsx` | Both messages and Docs/Home actions |
| `app/components/SiteBar.vue` | `SiteBar.tsx`, `SearchDialog.tsx` | Active links, menu, shortcuts, Escape and focus return |
| `app/components/SiteAppearance.vue` | `SiteAppearance.tsx` | Both toggles, same labels, storage and reveal |
| `app/components/SiteMark.vue` | `SiteMark.tsx` | Same 24-unit SVG path and dot |
| `app/components/DocsTree.vue` | `DocsTree.tsx` | Group labels, `aria-current`, distinct `tree-` and `menu-` IDs |
| `app/components/HomeWorkspaceStage.vue` | `HomeWorkspaceStage.tsx` | Needs you, Running now, Team & Delegation, decisions, pending count, reset |
| `app/components/HomeChapterDemo.vue` | `HomeChapterDemo.tsx` | Four independent examples, local state and accessible pressed buttons |
| `app/components/content/CloneCommand.vue` | `content/CloneCommand.tsx` | Public-only shell block using the shared clone formatter |
| `app/components/content/Note.vue` | `content/Note.tsx` | Raised `.note` with parsed children |
| `app/components/content/ProsePre.vue` | `content/ProsePre.tsx`, `CopyButton.tsx` | Plain `pre > code`, exact clipboard text, live Copied feedback for two seconds |
| `app/assets/css/main.css` | Same path, imported once in the root layout | Retain selectors and order. Replace the Nuxt UI bridge and search styles (§5) |

In `next.config.ts` set `trailingSlash: false`, disable default image optimization, and keep Cache Components off. Each dynamic route exports `generateStaticParams` from the selected manifest and `dynamicParams = false`. Docs take a segment array, guide details a single slug. Exclude each index from detail params. Fail if any expected record is missing. Serve `index.html` and flat `path.html` via Wrangler's `drop-trailing-slash` and `404-page` (`wrangler.jsonc:12–19`). Keep all generated `_next/` chunks and route payloads. Use `usePathname()` in the interactive bar and footer link to update active state and dismiss the menu on navigation. Use ordinary anchors for downloads, fragments and external URLs. Test Next links with prefetch disabled against Wrangler, including back/forward and direct reload. Use document links for any route whose exported payload cannot resolve. [Next static export constraints](https://nextjs.org/docs/app/guides/static-exports) rule out request-dependent handlers, server redirects, headers, proxy and ISR.

Copy `public/_redirects` verbatim. Leave `/docs` unclaimed by Next. Verify **301** from `/docs`, `/docs/` and `/docs/get-started/quickstart` to `/docs/get-started/install`, and from `/docs/get-started/build-from-source` to `/docs/contributing/build-from-source`. Keep `.assetsignore` and its `200.html` exclusion. Preserve `/appearance.js`, `/favicon.svg`, `/og.png` (1200 × 630), `/home-needs.png` and `/home-needs-light.png` (1280 × 800). Assert hidden files survive both export and artifact transfer.

## 3. Build and dependency changes

| Current input | Final replacement or retained role |
|---|---|
| `nuxt` 4.7.0, transitive Vue/Nitro, `nuxt.config.ts` | Pin a stable Next release with React 19 support after the §6 trial. Use `next.config.ts`, `lib/build-config.ts` and `scripts/export.mjs`. Read `../Cargo.toml`'s `[workspace.package].version` exactly as today (`nuxt.config.ts:11–14`). Fail if absent |
| `@nuxt/content` 3.17.0, `content.config.ts` | `lib/content/{schema,load,markdown,feeds}.ts` and `components/content/Article.tsx` (§4). Remove SQLite, WASM, dumps and content client |
| `@nuxt/ui` 4.13.1 | `react` and `react-dom` 19, `@radix-ui/react-dialog` and local search with `fuse.js`. Match the compatible `web/package.json` ranges and lock one React pair. No dropdown dependency for the existing disclosure menu |
| `@iconify-json/lucide` 1.2.161 | Named `lucide-react` imports matching `web/`, rendered as local SVG |
| `tailwindcss` 4.3.5, `@zerohead/design` | Keep both and `link:../design`. Add matching `@tailwindcss/postcss` and `postcss` in `postcss.config.mjs`. Set [Turbopack root](https://nextjs.org/docs/app/api-reference/config/next-config-js/turbopack) to the repo and `transpilePackages` to include the design package for `appearance.ts`. Verify CSS URLs resolve to local WOFF2 and WebP files |
| `nuxt-studio` 1.8.2, `STUDIO=1` | Retire local visual editing subject to §9. Keep file editing, dev preview and public GitHub edit links. No online editor exists to migrate |
| `vue-tsc`, Nuxt references in `tsconfig.json` | Strict Next TypeScript config, `@types/react`, `@types/react-dom`, retain `typescript` and `@types/node` 24. Ignore generated `next-env.d.ts`, `.next/`, `out/`, build info and local reports in `.gitignore` |
| `playwright` 1.65.1, `wrangler` 4.169.1 | Keep pins. Add `parse5` for HTML inspection. Regenerate `pnpm-lock.yaml` with pnpm 12, prune Nuxt-only `pnpm-workspace.yaml` build entries, keep the existing workerd allowance. No root workspace |

Keep the package commands in `package.json`. `dev` runs `next dev`, `typecheck` runs [`next typegen && tsc --noEmit`](https://nextjs.org/docs/app/api-reference/cli/next), `build` aliases `generate`, and `generate` runs the complete export below. Drop `postinstall: nuxt prepare`. Keep `preview` as local Wrangler on 8788. `test`, `check`, `links` and `assets` retain their interfaces (§7). Disable Next telemetry in build and development. Use Wrangler for production headers, redirects, installer gating and API checks.

## 4. One content manifest

**Recommendation.** Keep all Markdown, YAML, numbered names and MDC spelling. [Fumadocs MDX](https://fumadocs.dev/docs/mdx) supplies typed collections, compilation and TOCs, but this site still needs its own switch filtering, numeric tree, anchor compatibility, two MDC blocks, feed formatting and exact UI. A small build-only reader gives every output the same selected records. Skip MDX execution, a second content database and Shiki. Highlighting is explicitly off in `nuxt.config.ts`.

1. Read `NUXT_PUBLIC_SITE_URL` (default `https://zerohead.app`) and `NUXT_PUBLIC_REPO_URL` (default empty) at build time. Keep these names for compatibility, trim trailing slashes and pass only required values to clients. Reuse `installer.ts` for selection. Read exactly one `content/source/{public,private}.yml`. Public builds use repo links, `/edit/main/site/content/<original numbered path>` and clone text. Private builds keep Contributing reachable and show the notice on every doc.
2. Use `yaml` and `zod` to port the schemas from `content.config.ts` for `home.yml` (links, ordered four chapter IDs, FAQ, momentum and closing), source and install (single code or labelled commands, systems, notes, script links and requirements). Use `gray-matter` with the same YAML parser for leading frontmatter only. Require title and description, accept `seo.title` and `path`. Report source file and field on failure.
3. Select files **before** compiling or serializing. Start from clean output. After Next copies `public/`, remove disabled scripts, compare enabled files byte for byte, then audit all of `out/`, including JS, Flight payloads, JSON-LD, search and text files. No inactive words or commands may ship. Reject `false/true`.

| `ready / macos_windows` | `content/install/` | `content/docs/1.get-started/` at the same Install URL | Public scripts |
|---|---|---|---|
| false / false | `coming.yml` | `1.install-coming.md` | Neither |
| true / false | `ready.yml` | `1.install.md` | `/install.sh` |
| true / true (today) | `ready-everywhere.yml` | `1.install-everywhere.md` | `/install.sh`, `/install.ps1` |

4. Sort groups and pages by integer prefix, then filename. Read each hidden `.navigation.yml`. The order is Get started (3), Using zerohead (23), Agents (8), Reference (2), Contributing (1). Strip the leading number and dot from each URL segment, honor explicit Install paths and collapse guide `index.md` to its parent. Reject duplicates and reserved paths. Keep source path, canonical path, title, group, neighbors, body and sections together.
5. Recognize standalone `::note` and empty `::clone-command` through their closing `::` outside fenced code. Normalize to triple-colon containers for `remark-directive`. Reject unknown or unclosed blocks with file and line. Run `unified`, `remark-parse`, `remark-gfm`, the directive transform and `remark-rehype`. Map the resulting tree to React with `hast-util-to-jsx-runtime` and explicit element overrides. Disable raw HTML, restrict URL schemes and render tables without inline alignment styles. Preserve nested Markdown in notes. Expand `{repo}` and `{folder}` from the normalized repo URL and final segment without `.git`. Omit the private clone block entirely. Test the fenced YAML example in `18.skills.md` and PowerShell `::Create` literally.
6. Give h2/h3 the same self-links and IDs as Nuxt. Compare against captured IDs including punctuation, inline code and repeated “Added”/“Fixed” headings in `changelog.md`. Use a per-document slugger with tested compatibility overrides. Derive depth-two TOC and search fragments from these IDs. Preserve `#archive-restore-and-delete`, `#run-connect-yourself`, `#what-it-needs` and `#what-it-does`. Keep the TOC observer's lower margin of −70% and disconnect on route changes.

### Static routes and metadata

Replace each Nitro handler with a build-only GET using `dynamic = 'force-static'` and the same manifest. Assert exact filenames and MIME types under Wrangler, which serves files by extension. Never create an `app/api/stats` route.

| `server/routes/` | App Router file | Required output |
|---|---|---|
| `search.json.ts` | `app/search.json/route.ts` | Docs-only sections. Preserve the captured field names, section URLs, hierarchy and text |
| `sitemap.xml.ts` | `app/sitemap.xml/route.ts` | Escaped, unique absolute canonical URLs including both indexes, stats and privacy. Exclude redirects, 404 and inactive variants |
| `robots.txt.ts` | `app/robots.txt/route.ts` | Allow all and point to the absolute sitemap |
| `llms.txt.ts` | `app/llms.txt/route.ts` | Keep curated sections, descriptions, version, optional repo and enabled script links |
| `llms-full.txt.ts` | `app/llms-full.txt/route.ts` | Keep all seven sections in order, command selection, source URLs, descriptions, original Markdown, note blockquotes and public clone fences. Include Contributing in this bundle only for public builds. Preserve guide order and final newline |

Use shared `generateMetadata` helpers for titles (`seo.title` before existing fallbacks), description, canonical, Open Graph site/type/URL/title/description/image dimensions and alt, and Twitter large card. Preserve the exact JSON-LD graph IDs and breadcrumbs. Home has WebSite, Organization, SoftwareApplication, public SoftwareSourceCode fields and FAQPage. Docs have TechArticle and Install has HowTo only with commands. Guide lists have CollectionPage, details Article, changelog and stats WebPage. Keep privacy's existing metadata. Escape `<` when serializing JSON-LD. Compare parsed graphs and URLs, including the two-item Install breadcrumb.

## 5. Appearance and browser behavior

**Before paint.** Keep `public/appearance.js` byte-identical. Emit one ordinary parser-blocking `<script src="/appearance.js"></script>` early in the root head, before body content, with no async, defer or module attribute. Inspect the exported HTML including 404. Use `suppressHydrationWarning` only on `<html lang="en">` for its pre-set attributes. Render both labels and both icons in fixed markup. CSS chooses the visible ones. No mount effect may reset the root.

- Missing or inaccessible storage means Classic and the system scheme. Only `zerohead.design=alpine` sets `data-design`. Returning to Classic removes both. Only `zerohead.theme=light|dark` overrides the scheme. Toggle from computed `colorScheme`. Call `revealAppearance` from `@zerohead/design/appearance` with the originating button. Preserve focus and scroll, immediate reduced-motion and unsupported-browser fallback, and operation when writes fail.
- Keep Tailwind, fonts, tokens and Tailwind theme imports in order. Remove `@nuxt/ui`, unused `--ui-*` variables and palette overrides after replacing search. Rename every use of `--ui-header-height` together, including sticky tree and sheet offsets. Preserve Newsreader, Figtree, IBM Plex Mono, token surfaces and radii, visible focus rings, Lucide sizing and the mark. Use the same ridge in both designs, Classic's `--ridge-filter` and unfiltered Alpine, switching to `ridge-mobile.webp` at 700 px.
- Preserve `main.css:129–232,2032–2101,2317–2410`. The bar, hero and platform band share 1320 px. Classic's remaining container stays 1120 px. Header height is 76 px, 62 px at ≤700. Keep the 96 px design switch, 60 px at ≤640, 44 px minimum targets, smaller brand at ≤380, menu through 1140 and compact desktop spacing at 1141–1240. Retain three docs columns, hide the TOC at ≤1000 and move tree access to the menu at ≤700.
- **Search.** Open from the bar, phone menu or Cmd/Ctrl+K. Fetch `/search.json` on first open only, deduplicate and cache success, allow retry. Lazy-load Fuse, rank title before heading and body, cap at 20. Match the existing modal in both themes. Label the dialog, focus its input, support listbox options, arrows, Enter, click, Escape, empty and error states. Close on navigation including same-page fragments. Return focus to the opener or the surviving menu button. Test Radix with the strict header while open. If scroll locking injects styles, use a native modal `<dialog>` with stylesheet rules and explicit focus return. Keep the policy fixed.
- **Home.** Preserve `#stage`, `#teams`, `#guardrails`, `#local`, `#integrations` and `#faq`. Test approval, rejection, retention choice, reset, cascade, undo/restore, skill feedback, budget/fallback/retry, web/TUI/chat/phone, trigger/routine/bridge and FAQ folds. Render the first install command in HTML. After hydration keep the OS selection from `app/pages/index.vue:35–51`, phone fallback, Other systems, copy labels and trust links.
- **Downloads.** Load `/api/stats` only after mount. Share an in-flight request and successful snapshot, ignore stale completions and clear failures for retry. Preserve loading, unavailable, and valid zero states. Show the Home link only for a positive total with singular/plural formatting. Keep platform labels, `XX` as Unknown, server version order, up to 30 active UTC days, SVG titles and geometry attributes. Test a populated response, empty 200, malformed JSON and failed HTTP.
- **Reuse after parity.** `web/src/components/AgentFace.tsx` is a first candidate once its ring type and CSS travel with it. Extract shared views behind props, callbacks and React peer dependencies. Keep `TaskRow.tsx`'s router, live queries and timers in the app. Feed the same views Fieldnotes fixtures for the showcase or a later isolated `/demo`. A future shared package must participate in both builds and workflow path filters.

## 6. Strict CSP is the first technical gate

Today `scripts/csp.mjs:33–110` unions hashes from every HTML file under one `/*` rule. Next emits per-page executable Flight chunks (`self.__next_f.push(...)`) as well as bootstrap scripts. A global union grows with the whole corpus. [Cloudflare's header rules](https://developers.cloudflare.com/workers/static-assets/headers/) allow 100 rules and 2,000 characters per line, indentation and header name included. Matching values can be joined. [Multiple CSPs restrict each other](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Content-Security-Policy), so adding another policy cannot extend a restrictive first one.

**Recommended static algorithm**

1. Run `scripts/csp.mjs out` after all HTML changes. Parse final HTML with `parse5`, including templates. Hash each executable inline script, import map and nonempty style separately using SHA-256/base64 over browser text in UTF-8, preserving whitespace and HTML newline normalization. Sort and deduplicate per document. Exclude external scripts and inert JSON/JSON-LD. Reject unknown executable forms, event attributes, `javascript:` URLs and every style attribute, even empty. Catch framework-generated hidden wrappers and image styles in the first trial. Remove the source of violations. Never strip arbitrary markup or suppress browser errors.
2. Reuse the current directives exactly. Keep `default-src`, `connect-src`, `base-uri` and `form-action` at self, `object-src` and `frame-ancestors` at none. Scripts get self, the computed hashes and both existing `BEACON` paths (exact `https://static.cloudflareinsights.com/beacon.min.js` and its trailing-slash prefix). Styles get self and computed style hashes. No unsafe inline/eval, wildcard sources, `data:` or fixed nonce.
3. Emit **one fallback `/*`** with the union of Home and 404 hashes. This covers arbitrary missing paths, static files and root. Avoid a separate `/` override because it sorts before `/*`. For each other canonical path emit an exact rule with `! Content-Security-Policy` followed by the complete policy for that file. These paths sort after `/*` under Cloudflare's byte ordering. Budget today is 1 + 48 = **49 rules** before any additional served aliases. Test the pinned Wrangler's actual detach behavior. Check extension and slash aliases for redirects or equivalent policy, including deep unknown URLs.
4. Fail on overflow, unexpected HTML, missing routes, duplicate effective policies or wrong hashes. Print counts, longest line and offending path. Verify generated rules against a fresh HTML scan, then verify response headers through Wrangler. Keep the expected route map outside the deployable tree. Compare `scripts/live.sh`'s six cache-busted root responses to the **fallback block only** and also check a docs path and unknown URL against their blocks. Preserve installer, download and stats probes. If hashes cease to distinguish builds, check an exported build ID alongside the header.

**If the trial fails.** First measure Home + 404, the longest doc and changelog. For overflow, trial externalizing only recognized classic Flight push blocks into same-origin content-addressed JS, replacing each at its original position with an ordered blocking script. Avoid rewriting payload contents, merging across tags or delaying execution. Re-scan and prove first paint, hydration, navigation, request cost and CSP again. If rule matching or growth is the blocker, trial this across all pages and a single bounded hash union. This couples the exporter to Next internals. Pin the tested version, fail on unknown output and repeat the trial on upgrades. Hold cutover if neither static option passes.

A Worker-generated policy would require routing HTML through code and coordinating headers with the matching assets, outside the unchanged Worker contract. [Next's nonce and SRI guidance](https://nextjs.org/docs/app/guides/content-security-policy) requires dynamic rendering for per-request nonces. Integrity on external bundles alone leaves inline Flight uncovered. Neither is a shortcut for this export.

## 7. Build, checks and deployment

**Resolve the output path once.** `scripts/export.mjs` cleans stale generated output, runs `next build`, applies the file gates, checks the manifest, generates and verifies CSP, then stages an exact clean copy of `out/` at `.output/public/` for local Wrangler. Include dotfiles. Compare file paths and digests before preview or deployment. Never overlay an old build. Upload only `site/out` and restore that artifact straight to `site/.output/public` in the deploy job. This keeps `wrangler.jsonc:12` unchanged. No symlink or second build in the credentialed job.

| File | Change and acceptance test |
|---|---|
| `scripts/csp.mjs`, `scripts/csp.test.mjs` | Implement §6 and a read-only `--verify out`. Test multi-push pages, duplicate bodies, whitespace, script-like code samples, JSON-LD, disallowed attributes, Home/404 fallback, detach, tampering and both limits |
| `scripts/links.mjs` | Default to `out`, keep optional directory. Parse actual attributes including all srcset candidates, resolve URLs relative to the served path, decode fragments, check redirect destinations and cycles, require the sitemap and compare its set to the manifest. Preserve the 4,000+ link sweep, enforce all baseline public targets and IDs, report counts separately from framework assets. Reject external resource loads |
| `scripts/check.mjs` | Keep local Wrangler lifecycle and screenshot argument. Replace the single policy assumption (70–72) and Nuxt config regex (98) with route-specific expectations and a local build report of selected flags and repo. Cross-check rendered output. Replace SQLite dump exceptions with UTF-8 scans of all exported files, including escaped payload strings. Check build commands only appear in Contributing |
| `scripts/assets.mjs` | Keep Playwright, linked fonts, token-derived favicon and social image. Leave the committed artwork unchanged. Regenerate in a disposable checkout only to verify parity |
| `scripts/download.test.mjs` | Keep the existing fake R2/D1 tests unchanged, including HEAD, ranges, signatures, update classification, exclusions and fault responses |
| `scripts/live.sh` | Read staged `_headers` by exact block using shell tools (§6). Retain retries, `x-zerohead-check`, both script byte comparisons or 404, latest 200/404 and stats 200 |
| `.github/workflows/site.yml:51–65` | Keep Node 24, pnpm 12, frozen lock, typecheck, generate, links and shell parse. Replace the one-line grep with the static policy verifier on `out`. Preserve triggers |
| `.github/workflows/deploy-site.yml:99–155` | Keep `SITE_REPO_URL` → `NUXT_PUBLIC_REPO_URL`. Validate the public artifact with links and policy verifier before upload, include hidden files. Preserve main/tag gate, pinned actions, concurrency, Wrangler-only install, D1 migrations before deployment and live checks |
| `.github/workflows/tests.yml:69–70` | Keep the manual `site test` entry. Node tests and Playwright run locally before review per `AGENTS.md` |

### Milestones and exit criteria

Use one migration branch and one owner-reviewed cutover PR. A merge touching `site/` automatically deploys. Keep Nuxt's commands and CI green until the complete replacement is ready.

1. **Baseline.** From the same revision capture both repo modes with Nuxt, save generated files and screenshots outside the repo. Add a comparison helper `scripts/parity.mjs` to record canonical routes, redirects, headings and IDs, navigation, visible text, code, head tags, JSON-LD, search shape, feeds, screenshots, transferred JS and request counts. For example, after the public Nuxt build use `mkdir -p /tmp/zh-nuxt-public && cp -R site/.output/public /tmp/zh-nuxt-public/` with a fresh destination. **Exit** when all current paths are accounted for and any existing failures are recorded.
2. **Prove export and CSP.** Use a temporary isolated `site/candidate/` package on the branch with its own lockfile, `link:../../design`, root layout, Home, largest doc, changelog, 404, search dialog and §6 scripts. Resolve content and Cargo paths from the repo root. Copy the existing public assets into its disposable build input. Stage candidate files only in a disposable local preview. **Exit** when real HTML and headers pass §6, first paint and dialog checks, with measured headroom and bundle sizes.
3. **Content and routes.** Complete `lib/content/`, `lib/seo.ts`, all page and GET files, `installer.ts` integration and `scripts/content.test.mjs`. **Exit** when all six valid builds match the route and content contract, malformed switches fail, and the text bundles have no raw directives.
4. **Interactions and checks.** Port §2 components, CSS, hooks and §7 scripts. **Exit** when the §8 suite passes, screenshots have no unexplained differences, and the PR records size and request deltas. Resolve material regressions before switching.
5. **Atomic switch.** Move the tested candidate to the final paths, fix relative roots, remove Vue pages, Nitro routes, Nuxt config, editor and unused dependencies, refresh the lock and both workflows in the same change. Update `site/README.md`, root `README.md:76`, `AGENTS.md` status/layout/stack/commands and this plan's status. **Exit** after a clean frozen install and repeat of §8 from the final paths. No temporary package or old build dependency remains.
6. **Cutover and rollback.** Record the last good main revision and deploy run before merge. Watch the existing deploy and verify §8 live read-only probes. On a missing URL, blocked hydration, wrong installer, changed appearance or failing Worker probe, revert the migration through a signed PR, retaining intervening content changes. Let the existing workflow rebuild Nuxt and verify it with its matching live script. Leave R2, D1 and release tags alone.

## 8. Verification checklist

Run from the repo root with Node 24 and pnpm 12. Before porting, run the existing install, typecheck, generate, links and check commands below for each source mode, saving `site/.output/public` and screenshots under separate `nuxt` directories. Compare the same revision, content, browser, fonts, locale, viewport, motion preference and fixed stats fixture. The new verifier and parity helper are implementation deliverables.

```sh
pnpm --dir design check
pnpm --dir site install --frozen-lockfile
pnpm --dir site exec playwright install chromium
pnpm --dir site typecheck
pnpm --dir site test
sh -n site/public/install.sh
bash -n site/scripts/live.sh

NUXT_PUBLIC_REPO_URL='' pnpm --dir site generate
pnpm --dir site links
node site/scripts/csp.mjs --verify site/out
pnpm --dir site check /tmp/zh-next-final-private
node site/scripts/parity.mjs /tmp/zh-nuxt-private/public site/out

NUXT_PUBLIC_REPO_URL=https://github.com/Adoms-io/zerohead pnpm --dir site generate
pnpm --dir site links
node site/scripts/csp.mjs --verify site/out
pnpm --dir site check /tmp/zh-next-final-public
node site/scripts/parity.mjs /tmp/zh-nuxt-public/public site/out
diff -qr site/out site/.output/public
```

- [x] Repeat both modes with each valid §4 switch pair in disposable copies. Check both file presence and absence over HTTP. Unit-test invalid flags, numeric ordering, duplicate paths, malformed MDC, literal fences, clone expansion and feed ordering. Verify a custom `NUXT_PUBLIC_SITE_URL` propagates to all absolute URLs.
- [x] Open all canonical pages with the CSP listener attached before navigation. Require correct policy, successful subresources and zero console, hydration, page or policy errors. Exercise the existing blocked inline probe, allowed versioned beacon stand-in and blocked sibling path. Include redirects, nested 404s, query strings, fragments, JS-disabled article text and search result navigation.
- [x] After fonts load compare **exact** `[x,y,width,height]` for every visible `header.bar :is(a, button, .i, .mark)` before and after each switch and on return. Also compare hero and CTA positions. Test 320, 360, 375, 380/381, 640/641, 700/701, 768, 1140/1141, 1240/1241, 1280 and 1440 px. No overflow. Delay Next bundles with opposite saved and OS themes and inspect the first painted frame, then reload and confirm persistence. Test blocked storage and reduced motion.
- [x] Diff screenshots in all four design/theme pairs at 1440 × 900 and 360 × 780 for Home, Install, a table-heavy doc, guide, search, phone menu, stats and 404. Check fonts, token colors and corners, both ridge variants, focus rings, skip link, copy, demo controls and phone focus restoration. Search “budget” must reach `/docs/using-zerohead/budgets-and-approvals`.

### Final-path results

Both source modes passed browser and static parity checks for 49 canonical pages, the 404 document,
four redirects, search and feeds. Each link pass checked 4,106 targets across 50 documents, including
2,980 internal links and 860 fragment references. Each export used 49 CSP rules. `/changelog` had the
longest `_headers` line at 1,907 characters, with 93 to spare. All 25 design checks and 27 site tests
passed. The public export and its Wrangler staging copy matched byte for byte, including dotfiles.
All six installer configurations passed their HTTP file checks. The matrix rejected the invalid
switch pair and verified a custom canonical URL. The local D1/R2 smoke passed with 45 downloads
before the unmarked GET and 46 after. The range returned `206` and `2345`, and `live.sh` matched
the staged policies and installers.

The visual comparison covered 60 screenshot pairs per mode. Outside the search dialog, the most
changed frame differed in 0.082% of pixels. Search differences reflect the new title-first ranking,
which puts Budgets and approvals first for “budget”. The most changed search frame differed in 21.866%
of pixels. Both regenerated artwork files matched the committed bytes.

Local Chromium measurements from the public builds used a fresh context for each route.

| Page | Nuxt requests | Next.js requests | Nuxt JS transfer bytes | Next.js JS transfer bytes |
|---|---:|---:|---:|---:|
| Home | 38 | 19 | 234,998 | 161,191 |
| Composio docs | 62 | 16 | 239,685 | 154,414 |
| Changelog | 45 | 16 | 239,207 | 154,145 |
| 404 | 25 | 13 | 189,486 | 144,770 |

### Local Cloudflare smoke

From `site/` after the public build, use a fresh [local D1](https://developers.cloudflare.com/d1/wrangler-commands/) and [local R2](https://developers.cloudflare.com/r2/reference/cli-commands/) directory. Never run the installer or write a remote object.

```sh
state="$(mktemp -d)"
pnpm exec wrangler d1 migrations apply zerohead-site-stats --local --persist-to "$state"
printf '0123456789' > "$state/archive"
printf 'version=0.0.0\nfile=zerohead-0.0.0-linux-x86_64.tar.gz\nsha256=00\n' > "$state/latest"
pnpm exec wrangler r2 object put zerohead-downloads/latest/linux-x86_64 --file "$state/latest" --local --persist-to "$state"
pnpm exec wrangler r2 object put zerohead-downloads/releases/0.0.0/zerohead-0.0.0-linux-x86_64.tar.gz --file "$state/archive" --local --persist-to "$state"
pnpm exec wrangler dev --local --ip 127.0.0.1 --port 8788 --persist-to "$state"
```

From a second terminal in `site/` run the following against that instance.

```sh
base=http://127.0.0.1:8788
archive="$base/download/releases/0.0.0/zerohead-0.0.0-linux-x86_64.tar.gz"
for path in / /docs /docs/ /docs/get-started/quickstart /docs/get-started/build-from-source /docs/get-started/install /docs/get-started/install/ /stats /missing/deep /download/latest/linux-x86_64 /download/missing
do
  curl -sSI "$base$path"
done
curl -fsS "$base/install.sh" | cmp - public/install.sh
curl -fsS "$base/install.ps1" | cmp - public/install.ps1
curl -fsS "$base/api/stats"
curl -sSI "$archive"
curl -si -H 'x-zerohead-check: 1' -H 'Range: bytes=2-5' "$archive"
curl -si -X POST "$archive"
curl -fsS "$archive" -o /dev/null
curl -fsS "$base/api/stats"
scripts/live.sh "$base"
```

- [x] Match §2’s four Locations, slash canonicalization, root/docs/stats CSP and 404 body and status. Latest gets 300 s, archive HEAD immutable one-year caching, range 206 gives `bytes 2-5/10` and `2345`, POST 405 and missing object 404.
- [x] `0001_download_stats.sql` and `0002_seed_history.sql` yield 45 downloads (21 installs, 24 updates) in a fresh database. HEAD and the marked range leave counts unchanged. After the single unmarked **local** GET and async write expect 46, including 22 installs. Confirm the populated page and Home count in a fresh browser context to avoid the five-minute cache. A 200 with zero totals and `no-store` indicates the Worker's fallback.
- [ ] After authorized deployment, run `scripts/live.sh https://zerohead.app` **from the matching restored artifact**. Verify the same redirects, canonical pages, feeds, real analytics path and a deep 404. Check that the beacon reports to `/cdn-cgi/rum` without a policy violation. Keep live download probes marked `x-zerohead-check: 1`. Never repeat the unmarked fixture GET on production.

## 9. Owner decisions

| Decision | Recommended default |
|---|---|
| Content engine and authoring syntax | Small unified pipeline, unchanged Markdown/YAML and both MDC blocks. Revisit Fumadocs or MDX if the authoring model grows |
| Visual editor | Retire local Nuxt Studio. Use Git, local preview and public Edit this page links. Scope a replacement separately if visual editing is required |
| Policy and host | Prove per-page hashes plus the fallback in §6. Keep the Worker and Wrangler config intact via staging. A direct `./out` assets path needs a separate one-line config decision |
| Next or an Astro comparison | Proceed with the Next trial. Compare [Astro islands](https://docs.astro.build/en/concepts/islands/) only if minimizing browser JS takes priority or the static CSP trial fails |
| Component sharing | Port the existing showcase first. Extract shared views and consider `/demo` after parity |
