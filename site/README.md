# zerohead website

The public website and docs use the Next.js App Router and React. Cloudflare Workers serves the
static export, and the download Worker handles `/download/*` and `/api/stats`. Styles use the shared
tokens and fonts in `../design`. Content lives in Markdown and YAML under `content/`.

Use Node 24 and pnpm 12. Run these commands from the repository root.

## Run, check, build

| Do | Command |
|---|---|
| Install | `pnpm --dir site install --frozen-lockfile` |
| Develop | `pnpm --dir site dev` (http://localhost:3000) |
| Typecheck | `pnpm --dir site typecheck` |
| Build | `pnpm --dir site generate` (exports to `site/out`, verifies CSP and stages the files in `site/.output/public`) |
| Verify links and CSP | `pnpm --dir site links` and `node site/scripts/csp.mjs --verify site/out` |
| Preview the export | `pnpm --dir site preview` after generating (local Wrangler at http://localhost:8788) |
| Unit tests | `pnpm --dir site test` covers content, export parity, CSP and the download Worker |
| Browser checks and screenshots | `pnpm --dir site exec playwright install chromium` once, then `pnpm --dir site check [screenshot folder]` after generating |
| Remake the generated artwork | `pnpm --dir site assets` regenerates `public/favicon.svg` and `public/og.png` from the tokens |

The browser suite runs the unit tests and uses local Wrangler with disposable D1 and R2 fixtures.
It checks the CSP and subresources of every exported page, both designs and colour schemes,
appearance before hydration, responsive header geometry, keyboard navigation, search, installer
visibility and stats. Use Wrangler preview to test deployment behavior such as redirects and
response headers. See `../plan/48-site-nextjs-migration.md` §8 for export parity and local smoke checks.

## Where things are

| Path | What |
|---|---|
| `app/(site)/` | Home, docs, guides, comparison pages, changelog, privacy and downloads |
| `app/` | Root layout, error pages and static route handlers for search, sitemap, robots and text feeds |
| `app/assets/css/main.css` | Site styles and imports from the design package |
| `components/`, `hooks/` | Navigation, search, appearance, Home examples, code blocks and download stats |
| `lib/content/`, `lib/seo.ts` | Content validation, Markdown rendering, navigation, feeds, search and metadata |
| `content/home.yml`, `content/source/` | Shared Home words and the public/private source variants |
| `content/installer.yml`, `content/install/` | Installer flags and Home copy for the three release states |
| `content/docs/` | Numbered docs groups and pages. `.navigation.yml` names the group. The install flags select one of three source files for the same Install URL |
| `public/` | Installer scripts, artwork, the pre-paint appearance script, `_redirects` and `.assetsignore` |
| `scripts/` | Export and staging, links and CSP verification, unit and browser checks, artwork and live deployment checks |
| `worker/download.js`, `wrangler.jsonc`, `migrations/` | Static assets deployment, downloads from R2 and download counts in D1 |

## Settings

These variables are read at build time and retain their existing names.

| Variable | Default | What it does |
|---|---|---|
| `NUXT_PUBLIC_SITE_URL` | `https://zerohead.app` | Sets the site's canonical address in metadata and feeds |
| `NUXT_PUBLIC_REPO_URL` | empty | Loads the private source copy when empty. A public GitHub URL selects the public copy and enables GitHub links, **Edit this page** links and the clone command on Build from source |

## The installer switch

The flags in `content/installer.yml` select the Home copy and the page served at
`/docs/get-started/install`. The export removes disabled scripts from `out/` and checks each enabled
script against the file in `public/`.

| `ready` | `macos_windows` | Exported scripts |
|---|---|---|
| false | false | None |
| true | false | `/install.sh` |
| true | true | `/install.sh` and `/install.ps1` |

Both flags are on. After changing them, generate the site and run the link and browser checks.

## The Content-Security-Policy

`scripts/csp.mjs` scans the exported HTML and hashes executable inline scripts and nonempty styles
with SHA-256. It writes `site/out/_headers`. The `/*` fallback covers Home and unknown URLs using
the combined hashes from Home and the 404 page. Each other canonical path detaches that policy
and supplies its own complete policy. Wrangler serves the headers from the staged copy.

The verifier checks the generated headers against the HTML and fails on unsupported inline script
types, event attributes, `javascript:` URLs, style attributes, and Cloudflare's limits of 100 rules
and 2,000 characters per line. The migration builds use 49 rules. The longest line is `/changelog`
at 1,907 characters, leaving 93 characters of headroom. The verifier reports the longest line on
every build.

The policy allows same-origin resources and the two path forms of Cloudflare's analytics beacon at
`static.cloudflareinsights.com/beacon.min.js`. The live zone injects the beacon and sends reports
to the site's own `/cdn-cgi/rum`. The browser suite checks that the versioned beacon path is allowed,
a sibling path is blocked, and an unrecognized inline script is blocked. Use
`curl -sI http://localhost:8788/docs/get-started/install` during local preview to inspect the docs policy.

## Downloads

`https://zerohead.app/download/<key>` serves the object `<key>` of the private R2 bucket
`zerohead-downloads` through `worker/download.js`. The release workflow
(`../.github/workflows/release.yml`) writes it:

| Key | What | Cache |
|---|---|---|
| `releases/<version>/zerohead-<version>-linux-x86_64.tar.gz` | The program, `LICENSE` and a `README` | a year, immutable |
| `releases/<version>/zerohead-<version>-linux-x86_64.tar.gz.sha256` | Its SHA-256 | a year, immutable |
| `latest/linux-x86_64` | `version=`, `file=` and `sha256=` lines, read by `install.sh` | 5 minutes |

The Worker answers `GET` and `HEAD` only (405 otherwise), with the content type, `Content-Length`,
`ETag`, a single range (206), and 404 for anything missing. A range R2 cannot use (past the end, two
ranges, another unit) comes back from R2 as the whole file, which the Worker answers with a plain
200; 416 only when R2 refuses a range, and 502 for any other fault of the bucket. Cloudflare routes `/download/*` and `/api/stats` to the Worker through `assets.run_worker_first`.
The stats endpoint reads aggregate download counts from D1.

To try it locally with a stand-in bucket (never the real one: `--local` writes only to the folder
given):

```sh
cd site
pnpm exec wrangler r2 object put zerohead-downloads/latest/linux-x86_64 --file <release>/latest/linux-x86_64 --local --persist-to .wrangler/state
pnpm exec wrangler dev --local --port 8788 --persist-to .wrangler/state
curl -i http://localhost:8788/download/latest/linux-x86_64
```

`scripts/release-linux.sh <folder>` at the repository root makes such a release folder.

## Editing content

Edit Markdown or YAML in `content/`, preview with `pnpm --dir site dev`, and submit the change
in a pull request. Public builds link to the corresponding Markdown file on GitHub through
**Edit this page**. Markdown supports the existing `::note` and `::clone-command` blocks.

## Deploying

`.github/workflows/deploy-site.yml` deploys changes under `site/` or `design/` when they reach
`main`. The **Deploy website** action can also run on `main` or on a version tag. The build job
sets `NUXT_PUBLIC_REPO_URL` from `SITE_REPO_URL`, verifies links and CSP, and uploads `site/out`
including hidden files. The deploy job restores it directly to `site/.output/public`, installs
the pinned Wrangler alone, applies D1 migrations and deploys. It uses
`CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.

For a manual deploy, generate the export with the public repository URL. From `site/`, apply
`pnpm exec wrangler d1 migrations apply zerohead-site-stats --remote` before
`pnpm exec wrangler deploy` using the owner's Cloudflare access.

`site/scripts/live.sh` checks six cache-busted Home responses against the fallback policy in
the restored artifact. It then checks the policy on the Install docs and on a nested 404, compares
the served installer files with the artifact, and probes downloads and stats.
