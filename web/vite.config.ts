import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { VitePWA } from "vite-plugin-pwa";

const apiTarget =
  (globalThis as { process?: { env?: Record<string, string | undefined> } })
    .process?.env?.ZEROHEAD_API_TARGET ?? "http://127.0.0.1:4747";

export default defineConfig({
  plugins: [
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
        // matches the light theme here, while index.html supplies prefers-color-scheme
        // <meta name="theme-color"> overrides for both light (#f8fafc) and dark (#0b0f17).
        background_color: "#f8fafc",
        theme_color: "#f8fafc",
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
      workbox: {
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
    exclude: ["e2e/**", "node_modules/**", "dist/**"],
  },
});
