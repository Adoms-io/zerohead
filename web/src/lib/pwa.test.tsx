import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiProvider } from "../api/provider";
import type { Company } from "../api/types";
import { ZeroheadClient } from "../api/ws";
import { AppShell } from "../components/AppShell";
import { FakeWebSocket } from "../test/fakeSocket";
import { registerServiceWorker, resetPwaUpdateState } from "./pwa";

const SAMPLE_COMPANIES: Company[] = [
  { id: "c1", name: "Acme", created_at: 1, updated_at: 1 },
];

type EventHandler = () => void;

class FakeEventTarget {
  private listeners = new Map<string, Set<EventHandler>>();

  addEventListener(type: string, listener: EventHandler): void {
    const set = this.listeners.get(type) ?? new Set<EventHandler>();
    set.add(listener);
    this.listeners.set(type, set);
  }

  removeEventListener(type: string, listener: EventHandler): void {
    this.listeners.get(type)?.delete(listener);
  }

  dispatch(type: string): void {
    for (const listener of Array.from(this.listeners.get(type) ?? [])) {
      listener();
    }
  }
}

class FakeServiceWorker extends FakeEventTarget {
  state: ServiceWorkerState;
  postMessage = vi.fn();

  constructor(state: ServiceWorkerState) {
    super();
    this.state = state;
  }
}

class FakeRegistration extends FakeEventTarget {
  installing: FakeServiceWorker | null = null;
  waiting: FakeServiceWorker | null = null;
  active: FakeServiceWorker | null = null;
}

class FakeServiceWorkerContainer extends FakeEventTarget {
  controller: FakeServiceWorker | null = new FakeServiceWorker("activated");
  register = vi.fn<() => Promise<FakeRegistration>>();
}

async function readText(filePath: string): Promise<string> {
  const fs = (await import(/* @vite-ignore */ `node:${"fs"}`)) as {
    readFileSync: (file: string, encoding: string) => string;
  };
  return fs.readFileSync(filePath, "utf8");
}

describe("PWA update lifecycle and theme-color consistency (M11)", () => {
  const originalSwDescriptor = Object.getOwnPropertyDescriptor(
    navigator,
    "serviceWorker",
  );

  afterEach(() => {
    resetPwaUpdateState();
    if (originalSwDescriptor) {
      Object.defineProperty(navigator, "serviceWorker", originalSwDescriptor);
    } else {
      Reflect.deleteProperty(navigator, "serviceWorker");
    }
  });

  it("prompts on updatefound -> installed, supports dismiss, posts SKIP_WAITING on Reload, and reloads once on controllerchange", async () => {
    const user = userEvent.setup();
    const swContainer = new FakeServiceWorkerContainer();
    const registration = new FakeRegistration();
    swContainer.register.mockResolvedValue(registration);

    Object.defineProperty(navigator, "serviceWorker", {
      configurable: true,
      value: swContainer,
    });

    const reloadSpy = vi.fn();
    const cleanup = registerServiceWorker({ force: true, reload: reloadSpy });

    const client = new ZeroheadClient({
      createSocket: () => new FakeWebSocket(),
    });
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const router = createMemoryRouter(
      [
        {
          element: <AppShell companies={SAMPLE_COMPANIES} />,
          children: [{ path: "/tasks", element: <div>Tasks view</div> }],
        },
      ],
      { initialEntries: ["/tasks"] },
    );

    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <RouterProvider router={router} />
        </ApiProvider>
      </QueryClientProvider>,
    );

    await waitFor(() => {
      expect(swContainer.register).toHaveBeenCalledWith("/sw.js", { scope: "/" });
    });

    // Simulate a new service worker installing and becoming waiting
    const nextWorker = new FakeServiceWorker("installing");
    registration.installing = nextWorker;
    act(() => {
      registration.dispatch("updatefound");
      nextWorker.state = "installed";
      registration.waiting = nextWorker;
      nextWorker.dispatch("statechange");
    });

    expect(
      await screen.findByText("A new version of zerohead is ready."),
    ).toBeInTheDocument();

    // Dismiss hides the banner
    await user.click(screen.getByRole("button", { name: "Dismiss update notice" }));
    expect(
      screen.queryByText("A new version of zerohead is ready."),
    ).not.toBeInTheDocument();

    // Another update surfaces the banner again and clicking Reload triggers SKIP_WAITING
    const newerWorker = new FakeServiceWorker("installing");
    registration.installing = newerWorker;
    act(() => {
      registration.dispatch("updatefound");
      newerWorker.state = "installed";
      registration.waiting = newerWorker;
      newerWorker.dispatch("statechange");
    });

    expect(
      await screen.findByText("A new version of zerohead is ready."),
    ).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Reload" }));
    expect(newerWorker.postMessage).toHaveBeenCalledWith({
      type: "SKIP_WAITING",
    });

    // controllerchange reloads once (guarded against duplicate events)
    act(() => {
      swContainer.dispatch("controllerchange");
      swContainer.dispatch("controllerchange");
    });
    expect(reloadSpy).toHaveBeenCalledTimes(1);

    cleanup();
  });

  it("keeps index.html light/dark theme-color metas, the design tokens' page colours, and manifest theme_color aligned", async () => {
    const html = await readText("index.html");
    const css = await readText("../design/tokens.css");
    const viteConfig = await readText("vite.config.ts");

    const lightMeta = html.match(
      /<meta\s+name="theme-color"\s+content="(#[0-9a-f]{6})"\s+media="\(prefers-color-scheme:\s*light\)"\s*\/>/i,
    )?.[1];
    const darkMeta = html.match(
      /<meta\s+name="theme-color"\s+content="(#[0-9a-f]{6})"\s+media="\(prefers-color-scheme:\s*dark\)"\s*\/>/i,
    )?.[1];

    // The page with no agents' state set (the working set), in each theme.
    const lightStart = css.indexOf("@media (prefers-color-scheme: light)");
    const darkBg = css.slice(0, lightStart).match(/--working-page:\s*(#[0-9a-f]{6});/i)?.[1];
    const lightBg = css.slice(lightStart).match(/--working-page:\s*(#[0-9a-f]{6});/i)?.[1];

    const manifestTheme = viteConfig.match(/theme_color:\s*"(#[0-9a-f]{6})"/i)?.[1];
    const manifestBg = viteConfig.match(/background_color:\s*"(#[0-9a-f]{6})"/i)?.[1];

    expect(lightMeta).toBeDefined();
    expect(darkMeta).toBeDefined();
    expect(lightMeta).toBe(lightBg);
    expect(darkMeta).toBe(darkBg);
    // W3C manifest accepts a single theme_color scalar; it matches the dark theme, the default
    expect(manifestTheme).toBe(darkMeta);
    expect(manifestBg).toBe(darkBg);
  });
});
