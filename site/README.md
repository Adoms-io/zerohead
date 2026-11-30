# zerohead website

The public website and its docs: a Nuxt 4 app (Nuxt UI, Nuxt Content), built as static files. Its
look comes from the design package in `../design` (`DESIGN.md`); its words are Markdown and YAML
in `content/`.

Needs Node 24 and pnpm. Run the commands below from the repository root.

## Run, check, build

| Do | Command |
|---|---|
| Install | `pnpm --dir site install --frozen-lockfile` |
| Develop (with the editor, see below) | `pnpm --dir site dev` (http://localhost:3000) |
| Typecheck | `pnpm --dir site typecheck` |
| Build the static site | `pnpm --dir site generate` (writes `site/.output/public`) |
| Check every internal link of the build | `pnpm --dir site links` |
| Preview the build as Cloudflare would serve it | `pnpm --dir site preview` (wrangler dev, local only, http://localhost:8788) |
| Browser checks and screenshots | `pnpm --dir site exec playwright install chromium` once, then `pnpm --dir site check [screenshot folder]` |
| Remake the favicon and social image from the tokens | `pnpm --dir site assets`, then commit `public/favicon.svg` and `public/og.png` |

`pnpm --dir site check` serves the build and, in dark and light, fails on any request to another
address, any console error, any colour that is not a design token, a link or button that Tab
cannot reach or that has no focus ring, a search that does not open with Ctrl K and close with
Escape, an unknown address that does not answer 404, and sideways scrolling at 360 px.

## Where things are

| Path | What |
|---|---|
| `content/home.yml` | The words of the home page that do not depend on whether the source is public |
| `content/source/private.yml`, `content/source/public.yml` | The words that do: the description, the status line, the line above "Start it." and the docs notice (private), the clone command (public). A build loads only one, picked by `NUXT_PUBLIC_REPO_URL`, so the other's words are in no file it writes |
| `content/docs/` | The docs. Each folder is a group in the tree (its title in `.navigation.yml`); the number before a file name sets the order and is not part of the address |
| `content.config.ts` | The two collections (`docs`, `home`) and the home page's fields |
| `app/pages/index.vue`, `app/pages/docs/[...slug].vue` | The home page and a docs page |
| `app/components/` | The top bar, the docs tree, the mark; `content/` holds the code block (with its copy button), `::note`, and `::clone-command` (the `git clone` lines, shown only with `NUXT_PUBLIC_REPO_URL`) |
| `app/assets/css/main.css` | All styles. It imports the design package and maps its tokens onto Nuxt UI's theme variables |
| `server/routes/` | `search.json` (the search data), `sitemap.xml`, `robots.txt`, all written as files at build time |
| `public/` | `home-needs.png` (the designed Home), `favicon.svg`, `og.png`, `_redirects` (`/docs` to the Quickstart), `.assetsignore` (keeps Nuxt's `200.html` fallback from being served) |
| `scripts/` | `links.mjs`, `check.mjs`, `serve.mjs` (the static server the checks use), `assets.mjs` |
| `wrangler.jsonc` | The Cloudflare Workers static-assets deployment of `.output/public` |

## Settings

Both are read when the site is built (`pnpm generate`), from the environment.

| Variable | Default | What it does |
|---|---|---|
| `NUXT_PUBLIC_SITE_URL` | `https://zerohead.app` | The site's own address, used in canonical links, the sitemap, `robots.txt` and the social tags |
| `NUXT_PUBLIC_REPO_URL` | empty | The GitHub repository, as `https://github.com/<owner>/<repo>`. Set it only when that repository is public. Empty: the site says the source is not public yet (the words in `content/source/private.yml`: description, status line, a line above "Start it.", a notice on every docs page), with no GitHub links and no "Edit this page". Set: the words in `content/source/public.yml` ("Free and open source under MIT"), the GitHub links, "Edit this page" (the page's file on `main` in GitHub's editor), and `git clone` lines on the Quickstart and Build from source pages (`::clone-command`) |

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

The site is deployed to Cloudflare Workers as static assets (`wrangler.jsonc`), with
`pnpm --dir site generate` and then `wrangler deploy` from `site/`.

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
