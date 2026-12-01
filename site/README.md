# zerohead website

The public website and its docs: a Nuxt 4 app (Nuxt UI, Nuxt Content), built as static files, plus
one small Worker that serves the downloads at `/download/*`. Its look comes from the design package
in `../design` (`DESIGN.md`); its words are Markdown and YAML in `content/`.

Needs Node 24 and pnpm. Run the commands below from the repository root.

## Run, check, build

| Do | Command |
|---|---|
| Install | `pnpm --dir site install --frozen-lockfile` |
| Develop (with the editor, see below) | `pnpm --dir site dev` (http://localhost:3000) |
| Typecheck | `pnpm --dir site typecheck` |
| Build the static site | `pnpm --dir site generate` (writes `site/.output/public`, then the Content-Security-Policy into its `_headers`; see "The Content-Security-Policy") |
| Check every internal link of the build | `pnpm --dir site links` |
| Preview the build as Cloudflare would serve it, downloads and headers included | `pnpm --dir site preview` (wrangler dev, local only, http://localhost:8788; see "Downloads") |
| Unit tests: the download Worker and the policy script | `pnpm --dir site test` (no browser; CI runs it) |
| Browser checks and screenshots | `pnpm --dir site exec playwright install chromium` once, then `pnpm --dir site check [screenshot folder]` (runs `test` first) |
| Remake the favicon and social image from the tokens | `pnpm --dir site assets`, then commit `public/favicon.svg` and `public/og.png` |

`pnpm --dir site check` serves the build with `wrangler dev --local` (its headers too) and, in dark and
light, fails on any request to another address, any Content-Security-Policy violation, a page without
the policy header, a policy that does not block an inline script it has no hash for, any console error, any colour that is not a design token, a link or button that Tab
cannot reach or that has no focus ring, a search that does not open with Ctrl K and close with
Escape, an unknown address that does not answer 404, and sideways scrolling at 360 px. It reads
from the build which way the installer switch was (see "The installer switch") and fails, with it
off, on any file that mentions `/install.sh` or holds the words of `content/install/ready.yml`, or
on `/install.sh` being served; with it on, on the command missing from the home page or the Install
page, or `/install.sh` not being `public/install.sh`. Either way it fails on a page outside
Contributing that shows a build command (`cargo`, `pnpm`, `git clone`, `rustup`).

## Where things are

| Path | What |
|---|---|
| `content/home.yml` | The words of the home page that do not depend on whether the source is public |
| `content/source/private.yml`, `content/source/public.yml` | The words that do: the description, the start of the status line and the docs notice (private), the clone command (public). A build loads only one, picked by `NUXT_PUBLIC_REPO_URL`, so the other's words are in no file it writes |
| `content/installer.yml` | The installer switch, `ready: false` or `ready: true` (see "The installer switch"). `installer.ts` reads it |
| `content/install/ready.yml`, `content/install/coming.yml` | The words that depend on the switch: the end of the status line and the home page's install section (the command, or "The installer for Linux is coming"). A build loads only one |
| `content/docs/` | The docs. Each folder is a group in the tree (its title in `.navigation.yml`); the number before a file name sets the order and is not part of the address. Get started is Install, Pair a browser and Your first task; Build from source is under Contributing. The Install page has two files, `1.install.md` (the switch on) and `1.install-coming.md` (off, with `path:` set to the same address); a build loads only one |
| `content.config.ts` | The collections (`docs`, `home`, `source`, `install`) and their fields |
| `app/pages/index.vue`, `app/pages/docs/[...slug].vue` | The home page and a docs page |
| `app/components/` | The top bar, the docs tree, the mark; `content/` holds the code block (with its copy button), `::note`, and `::clone-command` (the `git clone` lines, shown only with `NUXT_PUBLIC_REPO_URL`) |
| `app/assets/css/main.css` | All styles. It imports the design package and maps its tokens onto Nuxt UI's theme variables |
| `server/routes/` | `search.json` (the search data), `sitemap.xml`, `robots.txt`, all written as files at build time |
| `public/` | `install.sh` (the install command, served at `/install.sh` only with the switch on), `home-needs.png` (the designed Home), `favicon.svg`, `og.png`, `_redirects` (`/docs` to Install, and the pages that moved), `.assetsignore` (keeps Nuxt's `200.html` fallback from being served) |
| `worker/download.js` | The Worker: answers `/download/*` from the R2 bucket `zerohead-downloads`, and nothing else |
| `scripts/` | `live.sh` (checks that the live site serves the build on disk; the deploy workflow runs it), `links.mjs`, `check.mjs` (starts `wrangler dev --local` for the build and stops it by its process group), `csp.mjs` (writes the Content-Security-Policy; `csp.test.mjs` tests it), `assets.mjs`, `download.test.mjs` (the Worker against a stand-in bucket) |
| `wrangler.jsonc` | The Cloudflare Workers deployment: the static files of `.output/public`, the Worker for `/download/*` only (`assets.run_worker_first`), and the bucket binding `DOWNLOADS` |

## Settings

Both are read when the site is built (`pnpm generate`), from the environment.

| Variable | Default | What it does |
|---|---|---|
| `NUXT_PUBLIC_SITE_URL` | `https://zerohead.app` | The site's own address, used in canonical links, the sitemap, `robots.txt` and the social tags |
| `NUXT_PUBLIC_REPO_URL` | empty | The GitHub repository, as `https://github.com/<owner>/<repo>`. Set it only when that repository is public. Empty: the site says the source is not public yet (the words in `content/source/private.yml`: description, the start of the status line, a notice on every docs page), with no GitHub links and no "Edit this page". Set: the words in `content/source/public.yml` ("Free and open source under MIT"), the GitHub links, "Edit this page" (the page's file on `main` in GitHub's editor), and `git clone` lines on the Build from source page (`::clone-command`) |

## The installer switch

`ready:` in `content/installer.yml` decides whether the site offers the install command. It was
`false` until the first release was in the download bucket, and it is `true` since version 0.1.0
(2026-12-01). While it is false, the home page and the
Install page say "The installer for Linux is coming" with no command, and the build does not contain
`public/install.sh` (a hook in `nuxt.config.ts` removes it). Turn it on only when
`https://zerohead.app/download/latest/linux-x86_64` answers with a release: set `ready: true`,
`generate`, `links`, `check`, commit, and deploy. Turning it off again works the same way.

## The Content-Security-Policy

Every page the site serves, the 404 page included, carries one `Content-Security-Policy` header. It is
written by `scripts/csp.mjs`, which `pnpm generate` runs after `nuxt generate`: it reads every `.html` file
of `.output/public`, takes the SHA-256 of each inline script and each `<style>` element, and writes the
policy into `.output/public/_headers`, the file Cloudflare Workers static assets read to add response
headers (up to 100 rules, 2,000 characters a line). It has one rule, `/*`, so the 404 page and the files
carry the header too. The hashes change with each build, so the file is never edited by hand and is not in
`public/`. The header applies to the static files only. The `/download/*` answers come from the Worker
(`run_worker_first`), which `_headers` does not touch, and they carry no policy.

The script fails the build, naming the page, on what a hash cannot cover: an inline event handler
(`onclick="…"`), a `javascript:` address or a `style="…"` attribute (an empty one too). It also fails when the header line
would pass 2,000 characters, which means the pages differ more than they should: find out why before
changing the policy. Today it holds 2 script hashes (the import map and the Nuxt configuration, the same
on every page) and 1 style hash.

| Directive | Value | Why |
|---|---|---|
| `default-src` | `'self'` | Everything not named below comes from the site itself |
| `script-src` | `'self'`, one hash per inline script, `https://static.cloudflareinsights.com/beacon.min.js` and the same with a trailing `/` | `'self'` for `/_nuxt/*.js`. The hashes are Nuxt's inline import map and configuration. The beacon is the one script from another address (below). A source with a path matches that exact path, and the tag Cloudflare injects is `…/beacon.min.js/v<version>`, so the trailing-slash form is the one that matches it |
| `style-src` | `'self'`, one hash per `<style>` element | The stylesheet is a file. One inline element, `nuxt-ui-colors`, is written by Nuxt UI, so it is hashed |
| `connect-src` | `'self'` | The search data (`/search.json`) and, on the live site, the beacon's reports, which Cloudflare's automatic setup sends to the site's own address (`/cdn-cgi/rum`; Cloudflare Web Analytics FAQ). `default-src` would give the same; it is stated so the beacon's need is written down |
| `object-src` | `'none'` | No plug-ins |
| `base-uri` | `'self'` | A page cannot change where its relative addresses point |
| `form-action` | `'self'` | The site has no form |
| `frame-ancestors` | `'none'` | No page may frame the site |

There is no `'unsafe-inline'`, no `'unsafe-eval'`, no wildcard and no `data:`: the pages did not need them.
One thing had to change for that: the icons were written with an empty `style=""` attribute, which a policy
blocks, so `nuxt.config.ts` removes it from the generated pages (`prerender:generate`).

**The analytics script stays.** On `zerohead.app` the owner's Cloudflare zone adds
`static.cloudflareinsights.com/beacon.min.js` to the pages it serves (Web Analytics, automatic setup), and
on 2026-12-01 the owner decided to keep it. That is why the policy names it. The tag seen on the live
page on 2026-12-01 is `<script type="module" src="https://static.cloudflareinsights.com/beacon.min.js/v…"
integrity="sha512-…" data-cf-beacon='{…}' crossorigin="anonymous">`, the last thing in `<body>`, and it is the
only script Cloudflare adds. The build itself loads
nothing from another address, and `pnpm --dir site check` keeps proving that, because the beacon is not in
the build. `pnpm --dir site check` loads a stand-in with that address shape (and one with another path of
the same host, which must be blocked), so the path match is proved in a real browser. Seen on the live
site on 2026-12-01, after the deploy, in Chromium: no page reports a policy violation, the beacon answers 200
and its report to `/cdn-cgi/rum` answers 204 (the Web Analytics FAQ says `connect-src 'self'` covers
automatic setup).

The header is served by `pnpm --dir site preview` and `pnpm --dir site check`. It is **not** served by
`pnpm --dir site dev` (Nuxt's dev server, which serves no `_headers` file and loads Nuxt Studio) or by a
`STUDIO=1` build.

To check it by hand, after `generate` and with `preview` running: `curl -sI http://localhost:8788/` and read
`content-security-policy`. `pnpm --dir site check` does this for every page it opens, in a browser, and fails
on any `securitypolicyviolation` event or console error, on every generated page, not a sample. It also adds
an inline script to a page and expects the policy to block it.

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
200; 416 only when R2 refuses a range, and 502 for any other fault of the bucket. Only `/download/*`
is routed to the Worker (`assets.run_worker_first`); it passes anything else that reaches it to the
static files. In `wrangler dev --local` no other address runs it; that is not yet seen on Cloudflare
itself. Nothing on a page loads from another address.

To try it locally with a stand-in bucket (never the real one: `--local` writes only to the folder
given):

```sh
cd site
pnpm exec wrangler r2 object put zerohead-downloads/latest/linux-x86_64 --file <release>/latest/linux-x86_64 --local --persist-to .wrangler/state
pnpm exec wrangler dev --local --port 8788 --persist-to .wrangler/state
curl -i http://localhost:8788/download/latest/linux-x86_64
```

`scripts/release-linux.sh <folder>` at the repository root makes such a release folder.

## Editing the content

Any change to `content/` is a normal change to the repository: edit the Markdown or YAML, open a
pull request. CI builds the site and checks its links.

### In the browser, on your computer (works)

`pnpm --dir site dev` loads Nuxt Studio. Open any page at http://localhost:3000 and select
**Edit this page** at the bottom left. Studio edits the page (a visual editor for Markdown, a form
for `home.yml`) and writes each change straight to the file under `content/`. Commit the files as
usual. Both were tried: an edit in the Markdown editor changed only the edited line; an edit in the
home page's form saved the right words but rewrote the whole of `home.yml` (keys reordered, quotes
changed, comments dropped), so keep comments out of that file and expect a larger diff. Studio's own screens fetch their icons from the Iconify service; this happens only in
`pnpm dev`, never on the built site.

### In the browser, online (not set up, not tested)

The public site is static files and contains no editor and no sign-in. Online editing needs a
second, separate deployment that runs a server, because Studio signs editors in through a server
route. Nothing below exists yet, and none of it has been tried. What the owner would create:

1. **A GitHub OAuth app** (GitHub, Settings, Developer settings, OAuth Apps, New OAuth App):
   - Homepage URL: the editing deployment's address, for example `https://edit.<domain>`.
   - Authorization callback URL: `https://edit.<domain>/__nuxt_studio/auth/github`.
   - Note its client id, and generate a client secret.
2. **An editing deployment**, built with Studio switched on: `STUDIO=1 pnpm --dir site build` (a
   server build, not `generate`), deployed to a host that runs Nuxt's server. On Cloudflare that
   means Nitro's `cloudflare_module` preset, which this repository does not configure yet, and
   Nuxt Content then needs a D1 database. Studio has not been tried on Cloudflare Workers.
3. **The settings of that deployment** (secrets in the host, never in the repository):
   - `STUDIO_GITHUB_CLIENT_ID` and `STUDIO_GITHUB_CLIENT_SECRET`, from the OAuth app.
   - `NUXT_STUDIO_AUTH_SESSION_SECRET`, a long random string that signs the editors' sessions
     (without it Studio derives one from the OAuth credentials).
   - `NUXT_PUBLIC_STUDIO_REPOSITORY_OWNER`, `NUXT_PUBLIC_STUDIO_REPOSITORY_REPO`, and
     `NUXT_PUBLIC_STUDIO_REPOSITORY_BRANCH` (a branch such as `content/edits`, not `main`, so every
     edit reaches `main` through a pull request).
   - The repository's sub-folder: `studio.repository.rootDir: 'site'` in `nuxt.config.ts`.
   - Optionally `STUDIO_GITHUB_MODERATORS`, a comma-separated list of the email addresses allowed
     to open Studio.
4. Each editor signs in with their own GitHub account and needs write access to the repository;
   their commits carry their name.

If Studio cannot run there, the fallback in `plan/07` §5 is Decap CMS.

## Deploying

The site is deployed to Cloudflare Workers (`wrangler.jsonc`): static assets plus the download
Worker, with `pnpm --dir site generate` and then `wrangler deploy` from `site/`.

**From GitHub.** `.github/workflows/deploy-site.yml` builds and checks the site in a job that has no
secret, then deploys that build from a second job, the only one with the Cloudflare token, which
installs Wrangler alone and runs no other package's code. It then runs `scripts/live.sh`, which
waits until the live site serves the build it just made (the policy header holds hashes only that
build has), checks `/install.sh` against the installer switch, and asks the download Worker. The release workflow calls it after
each release, so the site describes the release; its "Run workflow" button, from `main`, deploys a
change to the site alone. It needs the owner's secrets `CLOUDFLARE_API_TOKEN` (Cloudflare's template
"Edit Cloudflare Workers", limited to the account and the zone) and `CLOUDFLARE_ACCOUNT_ID`, and does
nothing without them. Once the repository is public, set the repository variable `SITE_REPO_URL`.

**By hand,** from `site/` with the owner's own wrangler sign-in: the same two commands. The first deploy
with the Worker binds the R2 bucket `zerohead-downloads`, which must exist in the same account (it
does, private; it holds the releases since 0.1.0).

It is live at `https://zerohead.app` (first deployed on 2026-11-30, with `NUXT_PUBLIC_REPO_URL` empty).
`wrangler.jsonc` names that domain, and with a domain named the `workers.dev` address is off.
`www.zerohead.app` and `zerohead.dev` serve nothing yet. Plain `http://` is not redirected by the
site itself: browsers always use https for `.app` addresses, and "Always Use HTTPS" is a setting of
the owner's Cloudflare zone.

**One thing the live site loads that the build does not contain:** on `zerohead.app`, Cloudflare adds
its own analytics script (`static.cloudflareinsights.com/beacon.min.js`) to every page it serves to a
browser. That is the zone's Web Analytics setting in the owner's Cloudflare dashboard, not a file of
this site, and `pnpm --dir site check` cannot see it because it tests the local build. Seen on
2026-11-30. The owner decided on 2026-12-01 to keep it, so "the page loads nothing from another address"
is true of the build and not of the live site, and the Content-Security-Policy allows that one script
(see "The Content-Security-Policy").

- The Connect service is never deployed from an agent session.
- The release workflow and the `Deploy website` button deploy the website once the owner has added
  the two Cloudflare secrets. An agent may also deploy it (`site/` only) from its session when the
  owner asks for that deploy; a later deploy needs a new ask.
- The agent uses the access the owner has set up and never runs `wrangler login`.
- Build with `NUXT_PUBLIC_REPO_URL` set only when that repository is public. While it is empty the
  site says the source is not public yet.
- `wrangler.jsonc` may name the site's own domain once the owner has named it. It never holds an
  account id or a secret.
- The agent changes nothing else in the owner's Cloudflare account.
