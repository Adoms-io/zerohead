import type { NextConfig } from 'next'
import { fileURLToPath } from 'node:url'

const config: NextConfig = {
  output: 'export',
  trailingSlash: false,
  cacheComponents: false,
  images: { unoptimized: true },
  turbopack: { root: fileURLToPath(new URL('../', import.meta.url)) },
  transpilePackages: ['@zerohead/design'],
}
export default config
