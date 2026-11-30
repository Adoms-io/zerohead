// First: the owner's theme is set on <html> before anything renders.
import "./lib/theme";
import { lazy, StrictMode, Suspense } from "react";
import { createRoot } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createBrowserRouter, RouterProvider } from "react-router";
import { ApiProvider } from "./api/provider";
import { appRoutes } from "./App";
import { registerServiceWorker } from "./lib/pwa";
import "./styles/app.css";

if (__ZEROHEAD_HOSTED__) {
  // The service puts a nonce for styles in the page. The libraries that add a <style> element
  // when a dialog opens look for it here.
  const nonce = document.querySelector('meta[name="csp-nonce"]')?.getAttribute("content");
  if (nonce) (window as unknown as { __webpack_nonce__?: string }).__webpack_nonce__ = nonce;
}

registerServiceWorker();

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 30_000,
      refetchOnWindowFocus: false,
      refetchInterval: false,
      retry: 1,
    },
  },
});

// The hosted build starts the app that reaches the computer through Connect. In the build served
// by the computer, this branch and everything behind it are removed.
const HostedApp = __ZEROHEAD_HOSTED__ ? lazy(() => import("./hosted/HostedApp")) : null;
const router = HostedApp ? null : createBrowserRouter(appRoutes);

const rootElement = document.getElementById("root");
if (!rootElement) {
  throw new Error("Missing #root mount element");
}

createRoot(rootElement).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      {HostedApp ? (
        <Suspense fallback={null}>
          <HostedApp />
        </Suspense>
      ) : router ? (
        <ApiProvider>
          <RouterProvider router={router} />
        </ApiProvider>
      ) : null}
    </QueryClientProvider>
  </StrictMode>,
);
