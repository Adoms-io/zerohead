import { beforeAll, describe, expect, it, vi } from "vitest";

// The web project has no Node type definitions, so load Node's modules the way contrast.test.ts does.
let source = "";
let runInNewContext: (code: string, context: object) => void = () => undefined;
beforeAll(async () => {
  const fs = (await import(/* @vite-ignore */ `node:${"fs"}`)) as {
    readFileSync: (file: string, encoding: string) => string;
  };
  const vm = (await import(/* @vite-ignore */ `node:${"vm"}`)) as {
    runInNewContext: (code: string, context: object) => void;
  };
  source = fs.readFileSync("public/push-sw.js", "utf8");
  runInNewContext = vm.runInNewContext;
});

type Listener = (event: unknown) => void;

interface FakeClient {
  focus: ReturnType<typeof vi.fn>;
  postMessage: ReturnType<typeof vi.fn>;
}

function loadServiceWorkerScript(options: { windows?: FakeClient[]; open?: Array<{ tag: string; close: ReturnType<typeof vi.fn> }> } = {}) {
  const listeners = new Map<string, Listener>();
  const shown: Array<{ title: string; options: Record<string, unknown> }> = [];
  const opened: string[] = [];
  const self = {
    location: { origin: "https://connect.test" },
    addEventListener: (type: string, fn: Listener) => listeners.set(type, fn),
    registration: {
      showNotification: vi.fn(async (title: string, opts: Record<string, unknown>) => {
        shown.push({ title, options: opts });
      }),
      getNotifications: vi.fn(async () => options.open ?? []),
    },
    clients: {
      matchAll: vi.fn(async () => options.windows ?? []),
      openWindow: vi.fn(async (url: string) => {
        opened.push(url);
        return null;
      }),
    },
  };
  // A service worker has `URL` and `decodeURIComponent`; the bare context of this test does not.
  runInNewContext(source, { self, URL, decodeURIComponent });
  return { listeners, shown, opened, self };
}

function pushEvent(payload: unknown, extra: Record<string, unknown> = {}) {
  const waits: Array<Promise<unknown>> = [];
  return {
    event: {
      data: {
        json: () => {
          if (payload instanceof Error) throw payload;
          return payload;
        },
      },
      waitUntil: (p: Promise<unknown>) => waits.push(p),
      ...extra,
    },
    settled: () => Promise.all(waits),
  };
}

function clickEvent(data: unknown) {
  const waits: Array<Promise<unknown>> = [];
  const close = vi.fn();
  return {
    event: {
      notification: { close, data },
      waitUntil: (p: Promise<unknown>) => waits.push(p),
    },
    close,
    settled: () => Promise.all(waits),
  };
}

const DECLARATIVE = {
  web_push: 8030,
  notification: {
    title: "Approval needed",
    body: "Ada asks: approve the plan",
    navigate: "/approvals/abc",
  },
};

describe("service worker push handler (public/push-sw.js)", () => {
  it("shows the declarative payload as a notification that remembers where it goes", async () => {
    const sw = loadServiceWorkerScript();
    const { event, settled } = pushEvent(DECLARATIVE);
    sw.listeners.get("push")!(event);
    await settled();
    expect(sw.shown).toHaveLength(1);
    expect(sw.shown[0]!.title).toBe("Approval needed");
    expect(sw.shown[0]!.options).toMatchObject({
      body: "Ada asks: approve the plan",
      data: { navigate: "/approvals/abc" },
    });
  });

  it("does not show it a second time when the browser already handles the declarative shape", async () => {
    const sw = loadServiceWorkerScript();
    const { event, settled } = pushEvent(DECLARATIVE, { notification: { title: "already shown" } });
    sw.listeners.get("push")!(event);
    await settled();
    expect(sw.shown).toHaveLength(0);
  });

  it("falls back to a plain notification for a payload it does not understand", async () => {
    for (const payload of [new Error("not json"), { hello: "world" }, null]) {
      const sw = loadServiceWorkerScript();
      const { event, settled } = pushEvent(payload);
      sw.listeners.get("push")!(event);
      await settled();
      expect(sw.shown).toHaveLength(1);
      expect(sw.shown[0]!.title).toBe("zerohead");
      expect(sw.shown[0]!.options).toMatchObject({ data: { navigate: "/" } });
    }
  });

  it("never takes a destination outside the app", async () => {
    for (const bad of ["https://evil.invalid/x", "//evil.invalid/x", "javascript:alert(1)", "\\\\evil", "/ok\u0000bad", 42]) {
      const sw = loadServiceWorkerScript();
      const { event, settled } = pushEvent({
        ...DECLARATIVE,
        notification: { ...DECLARATIVE.notification, navigate: bad },
      });
      sw.listeners.get("push")!(event);
      await settled();
      expect(sw.shown[0]!.options).toMatchObject({ data: { navigate: "/" } });
    }
  });

  it("cuts very long text and strips control characters", async () => {
    const sw = loadServiceWorkerScript();
    const { event, settled } = pushEvent({
      ...DECLARATIVE,
      notification: { title: "t\u0007itle", body: "x".repeat(500), navigate: "/runs/1" },
    });
    sw.listeners.get("push")!(event);
    await settled();
    expect(sw.shown[0]!.title).toBe("t itle");
    expect(String(sw.shown[0]!.options.body).length).toBeLessThanOrEqual(200);
  });

  it("does not silently replace a different unread notification that shares a route like /budgets", async () => {
    const sw = loadServiceWorkerScript();
    const first = pushEvent({
      web_push: 8030,
      notification: { title: "Budget incident", body: "Warning line passed.", navigate: "/budgets" },
    });
    const second = pushEvent({
      web_push: 8030,
      notification: { title: "Spend could not be recorded", body: "Runs are held.", navigate: "/budgets" },
    });
    sw.listeners.get("push")!(first.event);
    sw.listeners.get("push")!(second.event);
    await first.settled();
    await second.settled();
    expect(sw.shown).toHaveLength(2);
    expect(sw.shown[0]!.options.tag).toBeUndefined();
    expect(sw.shown[1]!.options.tag).toBeUndefined();
  });

  it("replaces the live notification in place and closes it when told", async () => {
    const sw = loadServiceWorkerScript();
    const company = "018f6b6b-7c8a-7b2e-8c3d-9e4f5a6b7c8d";
    const first = pushEvent({
      live: true,
      tag: `live:${company}`,
      silent: true,
      renotify: false,
      notification: { title: "One agent is at work", body: "Ada · Editing landing.md", navigate: "/tasks/t1" },
    });
    sw.listeners.get("push")!(first.event);
    await first.settled();
    expect(sw.shown).toHaveLength(1);
    expect(sw.shown[0]!.options).toMatchObject({
      tag: `live:${company}`,
      silent: true,
      renotify: false,
      body: "Ada · Editing landing.md",
      data: { navigate: "/tasks/t1" },
    });

    const next = pushEvent({
      live: true,
      tag: `live:${company}`,
      notification: { title: "Two agents are at work", body: "Ada · Editing landing.md\nBo · Reading memory", navigate: "/" },
    });
    sw.listeners.get("push")!(next.event);
    await next.settled();
    expect(sw.shown[1]!.options.tag).toBe(`live:${company}`);
    expect(sw.shown[1]!.options.body).toBe("Ada · Editing landing.md\nBo · Reading memory");

    const close = vi.fn();
    const closing = loadServiceWorkerScript({ open: [{ tag: `live:${company}`, close }] });
    const shut = pushEvent({ live: true, tag: `live:${company}`, close: true });
    closing.listeners.get("push")!(shut.event);
    await shut.settled();
    expect(close).toHaveBeenCalled();
    expect(closing.shown).toHaveLength(0);
  });

  it("ignores a live payload whose tag is not a company", async () => {
    const sw = loadServiceWorkerScript();
    const { event, settled } = pushEvent({ live: true, tag: "not-live", notification: { title: "no" } });
    sw.listeners.get("push")!(event);
    await settled();
    expect(sw.shown).toHaveLength(0);
  });
});

describe("service worker tap handler (public/push-sw.js)", () => {
  it("focuses an open window and tells it which screen to show", async () => {
    const client: FakeClient = { focus: vi.fn(async () => undefined), postMessage: vi.fn() };
    const sw = loadServiceWorkerScript({ windows: [client] });
    const { event, close, settled } = clickEvent({ navigate: "/approvals/abc" });
    sw.listeners.get("notificationclick")!(event);
    await settled();
    expect(close).toHaveBeenCalled();
    expect(client.focus).toHaveBeenCalled();
    expect(client.postMessage).toHaveBeenCalledWith({
      type: "zerohead:navigate",
      url: "/approvals/abc",
    });
    expect(sw.opened).toEqual([]);
  });

  it("opens the app at the right screen when no window is open", async () => {
    const sw = loadServiceWorkerScript({ windows: [] });
    const { event, settled } = clickEvent({ navigate: "/runs/xyz" });
    sw.listeners.get("notificationclick")!(event);
    await settled();
    expect(sw.opened).toEqual(["/runs/xyz"]);
  });

  it("tries the next window when one cannot be focused", async () => {
    const dead: FakeClient = {
      focus: vi.fn(async () => {
        throw new Error("gone");
      }),
      postMessage: vi.fn(),
    };
    const live: FakeClient = { focus: vi.fn(async () => undefined), postMessage: vi.fn() };
    const sw = loadServiceWorkerScript({ windows: [dead, live] });
    const { event, settled } = clickEvent({ navigate: "/budgets" });
    sw.listeners.get("notificationclick")!(event);
    await settled();
    expect(dead.postMessage).not.toHaveBeenCalled();
    expect(live.postMessage).toHaveBeenCalledWith({ type: "zerohead:navigate", url: "/budgets" });
  });

  it("never opens one of the service's own pages, however the path is written", async () => {
    for (const bad of [
      "/device",
      "/device?user_code=ABCD1234",
      "/device/",
      "/health",
      "/v1/me",
      "/api/auth/get-session",
      "/.well-known/jwks.json",
      "/DEVICE",
      "/%64evice",
      "/%2e%2e/device",
      "/tasks/../device",
      "/tasks/%2e%2e/v1/computers",
      "/%E0%A4%A",
    ]) {
      const sw = loadServiceWorkerScript({ windows: [] });
      const { event, settled } = clickEvent({ navigate: bad });
      sw.listeners.get("notificationclick")!(event);
      await settled();
      expect(sw.opened, bad).toEqual(["/"]);
    }
  });

  it("still opens the app's own screens, query and all", async () => {
    for (const good of ["/approvals", "/approvals/ap-1?x=1#y", "/memory/page/devices.md", "/tasks/t-1", "/devices-list", "/healthy"]) {
      const sw = loadServiceWorkerScript({ windows: [] });
      const { event, settled } = clickEvent({ navigate: good });
      sw.listeners.get("notificationclick")!(event);
      await settled();
      expect(sw.opened, good).toEqual([good]);
    }
  });

  it("a notification with no or a hostile destination goes to the app's start", async () => {
    for (const data of [undefined, {}, { navigate: "https://evil.invalid" }]) {
      const sw = loadServiceWorkerScript({ windows: [] });
      const { event, settled } = clickEvent(data);
      sw.listeners.get("notificationclick")!(event);
      await settled();
      expect(sw.opened).toEqual(["/"]);
    }
  });
});
