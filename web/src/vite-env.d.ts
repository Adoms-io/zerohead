/// <reference types="vite/client" />
/// <reference types="vite-plugin-pwa/client" />

/** True in the hosted build (`pnpm build:hosted`): the app reached through zerohead Connect. */
declare const __ZEROHEAD_HOSTED__: boolean;

/** `vite.config.ts` runs in Node; this app does not install Node's types, so only what it uses is declared. */
declare module "node:url" {
  export function fileURLToPath(url: string | URL): string;
}
