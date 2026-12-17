import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const repoRoot = [resolve('.'), resolve('..')].find(dir =>
  existsSync(resolve(dir, 'Cargo.toml')) && existsSync(resolve(dir, 'site/installer.ts')),
)
if (!repoRoot) throw new Error('Could not locate the zerohead repository')

export const siteRoot = resolve(repoRoot, 'site')
const cargoFile = resolve(repoRoot, 'Cargo.toml')

export function buildConfig(env = process.env) {
  const cargo = readFileSync(cargoFile, 'utf8')
  const workspace = cargo.match(/\[workspace\.package\]([\s\S]*?)(?:\n\[|$)/)?.[1]
  const version = workspace?.match(/^\s*version\s*=\s*"([^"]+)"/m)?.[1]
  if (!version) throw new Error('Could not read [workspace.package] version from Cargo.toml')
  return {
    version,
    siteUrl: (env.NUXT_PUBLIC_SITE_URL || 'https://zerohead.app').replace(/\/+$/, ''),
    repoUrl: (env.NUXT_PUBLIC_REPO_URL ?? '').replace(/\/+$/, ''),
  }
}
