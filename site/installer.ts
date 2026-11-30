// The installer switch, `ready:` in content/installer.yml, read when the site is built. It picks
// the words of content/install/ (ready.yml or coming.yml) and the Install page
// (content/docs/1.get-started/1.install.md or 1.install-coming.md), and whether the build serves
// /install.sh. Only the words in use reach the build.
import { readFileSync } from 'node:fs'

const file = readFileSync(new URL('./content/installer.yml', import.meta.url), 'utf8')
const value = file.match(/^ready:\s*(\w+)\s*$/m)?.[1]
if (value !== 'true' && value !== 'false') throw new Error('content/installer.yml must say ready: true or ready: false')

export const installerReady = value === 'true'
