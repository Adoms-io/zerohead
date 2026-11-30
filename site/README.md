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
| Build the static site | `pnpm --dir site generate` (writes `site/.output/public`) |
| Check every internal link of the build | `pnpm --dir site links` |
| Preview the build as Cloudflare would serve it, downloads included | `pnpm --dir site preview` (wrangler dev, local only, http://localhost:8788; see "Downloads") |
| Test the download Worker | `pnpm --dir site test` (no browser; CI runs it) |
| Browser checks and screenshots | `pnpm --dir site exec playwright install chromium` once, then `pnpm --dir site check [screenshot folder]` (runs `test` first) |
| Remake the favicon and social image from the tokens | `pnpm --dir site assets`, then commit `public/favicon.svg` and `public/og.png` |

`pnpm --dir site check` serves the build and, in dark and light, fails on any request to another
address, any console error, any colour that is not a design token, a link or button that Tab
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
| `scripts/` | `links.mjs`, `check.mjs`, `serve.mjs` (the static server the checks use), `assets.mjs`, `download.test.mjs` (the Worker against a stand-in bucket) |
| `wrangler.jsonc` | The Cloudflare Workers deployment: the static files of `.output/public`, the Worker for `/download/*` only (`assets.run_worker_first`), and the bucket binding `DOWNLOADS` |

## Settings

Both are read when the site is built (`pnpm generate`), from the environment.

| Variable | Default | What it does |
|---|---|---|
| `NUXT_PUBLIC_SITE_URL` | `https://zerohead.app` | The site's own address, used in canonical links, the sitemap, `robots.txt` and the social tags |
| `NUXT_PUBLIC_REPO_URL` | empty | The GitHub repository, as `https://github.com/<owner>/<repo>`. Set it only when that repository is public. Empty: the site says the source is not public yet (the words in `content/source/private.yml`: description, the start of the status line, a notice on every docs page), with no GitHub links and no "Edit this page". Set: the words in `content/source/public.yml` ("Free and open source under MIT"), the GitHub links, "Edit this page" (the page's file on `main` in GitHub's editor), and `git clone` lines on the Build from source page (`::clone-command`) |

## The installer switch

`ready:` in `content/installer.yml` decides whether the site offers the install command. It is
`false` until the first release is in the download bucket. While it is false, the home page and the
Install page say "The installer for Linux is coming" with no command, and the build does not contain
`public/install.sh` (a hook in `nuxt.config.ts` removes it). Turn it on only when
`https://zerohead.app/download/latest/linux-x86_64` answers with a release: set `ready: true`,
`generate`, `links`, `check`, commit, and deploy. Turning it off again works the same way.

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
Worker, with `pnpm --dir site generate` and then `wrangler deploy` from `site/`. The first deploy
with the Worker binds the R2 bucket `zerohead-downloads`, which must exist in the same account (it
does, private and empty until the first release).

It is live at `https://zerohead.app` (first deployed on 2026-11-30, with `NUXT_PUBLIC_REPO_URL` empty).
`wrangler.jsonc` names that domain, and with a domain named the `workers.dev` address is off.
`www.zerohead.app` and `zerohead.dev` serve nothing yet. Plain `http://` is not redirected by the
site itself: browsers always use https for `.app` addresses, and "Always Use HTTPS" is a setting of
the owner's Cloudflare zone.

**One thing the live site loads that the build does not contain:** on `zerohead.app`, Cloudflare adds
its own analytics script (`static.cloudflareinsights.com/beacon.min.js`) to every page it serves to a
browser. That is the zone's Web Analytics setting in the owner's Cloudflare dashboard, not a file of
this site, and `pnpm --dir site check` cannot see it because it tests the local build. Seen on
2026-11-30. Until the owner turns that setting off, "the page loads nothing from another address" is
true of the build and not of the live site.

- The Connect service is never deployed from an agent session.
- An agent may deploy the website (`site/` only) when the owner asks for that deploy. A later deploy
  needs a new ask, unless the owner has said to keep the site in step with `main`.
- The agent uses the access the owner has set up and never runs `wrangler login`.
- Build with `NUXT_PUBLIC_REPO_URL` set only when that repository is public. While it is empty the
  site says the source is not public yet.
- `wrangler.jsonc` may name the site's own domain once the owner has named it. It never holds an
  account id or a secret.
- The agent changes nothing else in the owner's Cloudflare account.
