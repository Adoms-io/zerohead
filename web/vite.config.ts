import { searchForWorkspaceRoot } from "vite";
import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { VitePWA } from "vite-plugin-pwa";
import { fileURLToPath } from "node:url";

const apiTarget =
  (globalThis as { process?: { env?: Record<string, string | undefined> } })
    .process?.env?.ZEROHEAD_API_TARGET ?? "http://127.0.0.1:4747";

export default defineConfig(({ mode }) => {
  // `vite build --mode hosted` builds the app that is served by zerohead Connect and reaches the
  // computer through the relay. Every other mode is the app the computer serves itself.
  const hosted = mode === "hosted";

  return {
  define: { __ZEROHEAD_HOSTED__: JSON.stringify(hosted) },
  resolve: {
    // The device library lives in connect/device/ and imports @hpke/core. Resolve it from this app's
    // own dependencies, so a checkout where only web/ is installed still builds.
    alias: { "@hpke/core": fileURLToPath(import.meta.resolve("@hpke/core")) },
  },
  build: hosted ? { outDir: "dist-hosted", emptyOutDir: true } : {},
  plugins: [
    // The hosted page is protected by the service's response headers, which carry a fresh nonce
    // for styles with every page (connect/src/hosted-app.ts replaces the placeholder). A policy
    // in a <meta> element could not know that nonce and would block what the header allows, so
    // the hosted page has none.
    {
      name: "zerohead-hosted-csp",
      apply: "build",
      transformIndexHtml(html) {
        if (!hosted) return html;
        return html
          .replace(/\s*<meta\s+http-equiv="Content-Security-Policy"[^>]*>/, "")
          .replace(
            /(<meta charset="UTF-8"\s*\/>)/,
            '$1\n    <meta name="csp-nonce" content="__CSP_NONCE__" />',
          );
      },
    },
    // Relax inline script CSP only in the Vite dev server (React Fast Refresh injects a preamble)
    {
      name: "zerohead-dev-csp",
      apply: "serve",
      transformIndexHtml(html) {
        return html.replace(
          "script-src 'self';",
          "script-src 'self' 'unsafe-inline';",
        );
      },
    },
    react(),
    tailwindcss(),
    VitePWA({
      registerType: "prompt",
      injectRegister: null,
      includeAssets: [
        "favicon.svg",
        "icons/icon-192.png",
        "icons/icon-512.png",
        "icons/maskable-512.png",
        "icons/apple-touch-icon.png",
      ],
      manifest: {
        name: "zerohead",
        short_name: "zerohead",
        description: "Control plane for autonomous AI companies",
        start_url: "/",
        scope: "/",
        display: "standalone",
        // W3C Web App Manifest allows only one scalar theme_color/background_color;
        // matches the dark theme (the default) here, while index.html supplies
        // prefers-color-scheme <meta name="theme-color"> overrides for both light (#f3f1ec)
        // and dark (#191917). Values from @zerohead/design/tokens.css.
        background_color: "#191917",
        theme_color: "#191917",
        icons: [
          {
            src: "icons/icon-192.png",
            sizes: "192x192",
            type: "image/png",
            purpose: "any",
          },
          {
            src: "icons/icon-512.png",
            sizes: "512x512",
            type: "image/png",
            purpose: "any",
          },
          {
            src: "icons/maskable-512.png",
            sizes: "512x512",
            type: "image/png",
            purpose: "maskable",
          },
        ],
      },
      workbox: hosted
        ? {
            // The files with a hash in their name, and the few named below, which Workbox gives a
            // revision of their own. The page itself is never kept, so the
            // hosted app is always the latest one, and no route is registered for the service's
            // own addresses (/v1, /api, the relay socket): a request the worker has no route for
            // is not touched by it.
            globPatterns: ["assets/*.{js,css,woff2}", "icons/*.png", "favicon.svg", "theme-boot.js"],
            importScripts: ["push-sw.js"],
            navigateFallback: null,
            cleanupOutdatedCaches: true,
          }
        : {
            globPatterns: ["**/*.{js,css,html,ico,png,svg,woff2}"],
            // Push and notification-tap handlers (see public/push-sw.js).
            importScripts: ["push-sw.js"],
            navigateFallback: "/index.html",
            navigateFallbackDenylist: [/^\/api\//, /^\/ws$/, /^\/mcp$/],
            runtimeCaching: [
              {
                urlPattern: ({ url }) =>
                  url.pathname.startsWith("/api/") ||
                  url.pathname === "/ws" ||
                  url.pathname === "/mcp",
                handler: "NetworkOnly",
              },
            ],
          },
    }),
  ],
  server: {
    port: 5173,
    // The design package is linked from ../design (fonts and CSS). Naming any folder replaces
    // Vite's default, so the app's own root is listed too.
    fs: {
      allow: [
        searchForWorkspaceRoot(fileURLToPath(new URL(".", import.meta.url))),
        fileURLToPath(new URL("../design", import.meta.url)),
      ],
    },
    proxy: {
      "/api": {
        target: apiTarget,
        changeOrigin: true,
      },
      "/ws": {
        target: apiTarget,
        ws: true,
        changeOrigin: true,
      },
    },
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    globals: true,
    css: false,
    // Cap parallel jsdom forks so the single-threaded Vite transform server is not starved
    // while lazy route chunks load during tests (e.g. App.reconnect.test.tsx).
    poolOptions: {
      forks: {
        maxForks: 4,
      },
    },
    exclude: ["e2e/**", "node_modules/**", "dist/**"],
  },
};
});
