import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { ApiProvider } from "../../api/provider";
import { setStoredCredentials, clearStoredCredentials } from "../../api/storage";
import { hasAttachments, ATTACHMENTS_API_LEVEL } from "../../api/serverInfo";
import type { Attachment } from "../../api/types";
import type { ZeroheadClient } from "../../api/ws";
import { SafeMarkdown } from "../memory/SafeMarkdown";
import { AttachmentGallery } from "./AttachmentGallery";
import {
  clearAttachmentMediaCache,
  MAX_REMOTE_VIDEO_BYTES,
} from "../../lib/useAttachmentMedia";

function makeClient(rpcImpl?: (method: string, params: unknown) => Promise<unknown>): ZeroheadClient {
  return {
    getSnapshot: () => ({
      state: "connected",
      server: { version: "0.15.2", apiLevel: ATTACHMENTS_API_LEVEL, minAppLevel: 1 },
      device: { id: "dev-1", name: "Test", created_at: 1, last_seen_at: null, connect_device_id: null },
      remote: null,
      error: null,
      refusedReason: null,
      reconnectAt: null,
    }),
    subscribe: () => () => {},
    onStateChange: () => () => {},
    onEvent: () => () => {},
    onInstallEvent: () => () => {},
    onReconnect: () => () => {},
    onOutcomeUnknown: () => () => {},
    checkLiveness: async () => true,
    disconnect: () => {},
    connect: () => {},
    connectRelay: () => {},
    rpc: vi.fn(rpcImpl ?? (async () => ({}))),
  } as unknown as ZeroheadClient;
}

function renderWithApi(
  ui: ReactNode,
  options: { hosted?: boolean; client?: ZeroheadClient } = {},
) {
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const client = options.client ?? makeClient();
  if (!options.hosted) {
    setStoredCredentials("test-token", "dev-1");
  }
  return render(
    <QueryClientProvider client={qc}>
      <ApiProvider client={client} hosted={options.hosted ?? false}>
        {ui}
      </ApiProvider>
    </QueryClientProvider>,
  );
}

const sampleImage1: Attachment = {
  id: "att-img-1",
  task_id: "task-1",
  run_id: "run-1",
  kind: "image",
  title: "Q4 Revenue",
  caption: "Monthly breakdown",
  mime_type: "image/png",
  bytes: 2048,
  created_at: 1_700_000_000_000,
};

const sampleImage2: Attachment = {
  id: "att-img-2",
  task_id: "task-1",
  run_id: "run-1",
  kind: "image",
  title: "User Growth",
  mime_type: "image/png",
  bytes: 4096,
  created_at: 1_700_000_001_000,
};

const sampleVideo: Attachment = {
  id: "att-vid-1",
  task_id: "task-1",
  run_id: "run-1",
  kind: "video",
  title: "Demo Clip",
  mime_type: "video/mp4",
  bytes: 3 * 1024 * 1024,
  created_at: 1_700_000_002_000,
};

const sampleLink: Attachment = {
  id: "att-link-1",
  task_id: "task-1",
  run_id: "run-1",
  kind: "link",
  title: "API Reference",
  caption: "Full specification",
  url: "https://docs.example.com/api",
  created_at: 1_700_000_003_000,
};

describe("AttachmentGallery & SafeMarkdown security", () => {
  const originalFetch = globalThis.fetch;
  const originalCreateObjectURL = URL.createObjectURL;
  const originalRevokeObjectURL = URL.revokeObjectURL;

  beforeEach(() => {
    clearAttachmentMediaCache();
    globalThis.fetch = vi.fn(async () => new Response(null, { status: 204 })) as typeof fetch;
    URL.createObjectURL = vi.fn(() => "blob:http://localhost/test-blob-1");
    URL.revokeObjectURL = vi.fn();
  });

  afterEach(() => {
    cleanup();
    clearAttachmentMediaCache();
    clearStoredCredentials();
    globalThis.fetch = originalFetch;
    URL.createObjectURL = originalCreateObjectURL;
    URL.revokeObjectURL = originalRevokeObjectURL;
  });

  it("feature-gates attachments behind API_LEVEL = 44", () => {
    expect(hasAttachments(null)).toBe(false);
    expect(hasAttachments({ version: "0.15.2", apiLevel: 43, minAppLevel: 1 })).toBe(false);
    expect(hasAttachments({ version: "0.15.2", apiLevel: 44, minAppLevel: 1 })).toBe(true);
  });

  it("keeps SafeMarkdown blocking external <img> tags", () => {
    const { container } = render(
      <SafeMarkdown content="![tracker](https://evil.example/pixel.png)" />,
    );
    expect(container.querySelectorAll("img").length).toBe(0);
  });

  it("renders images, videos, and safe links locally and opens lightbox with keyboard nav", async () => {
    const unsafeLink: Attachment = {
      ...sampleLink,
      id: "att-bad-link",
      title: "Bad XSS",
      url: "javascript:alert(1)",
    };

    renderWithApi(
      <AttachmentGallery
        attachments={[sampleImage1, sampleImage2, sampleVideo, sampleLink, unsafeLink]}
        scope={{ companyId: "comp-1" }}
      />,
    );

    // Safe link renders with target=_blank + rel=noopener noreferrer; javascript: link is omitted.
    const linkEl = screen.getByRole("link", { name: /API Reference/i });
    expect(linkEl).toHaveAttribute("href", "https://docs.example.com/api");
    expect(linkEl).toHaveAttribute("target", "_blank");
    expect(linkEl).toHaveAttribute("rel", "noopener noreferrer");
    expect(screen.queryByText("Bad XSS")).toBeNull();

    // Local images resolve via /api/attachments/company/...
    await waitFor(() => {
      expect(screen.getByAltText("Q4 Revenue")).toHaveAttribute(
        "src",
        "/api/attachments/company/comp-1/att-img-1",
      );
    });

    // Open lightbox and step with ArrowRight + close with Escape.
    fireEvent.click(screen.getByRole("button", { name: "Open image: Q4 Revenue" }));
    expect(screen.getByRole("dialog", { name: "Q4 Revenue" })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "ArrowRight" });
    expect(screen.getByRole("dialog", { name: "User Growth" })).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("loads images via chunked RPC over hosted Connect, gates videos behind click-to-load, and revokes blob URLs", async () => {
    const client = makeClient(async (method) => {
      if (method === "attachments.read") {
        return {
          data_base64: btoa("fake-png-bytes"),
          mime_type: "image/png",
          offset: 0,
          bytes_read: 14,
          total_bytes: 14,
          done: true,
        };
      }
      return {};
    });

    const hugeVideo: Attachment = {
      ...sampleVideo,
      id: "att-vid-huge",
      title: "Large Recording",
      bytes: MAX_REMOTE_VIDEO_BYTES + 1024,
    };

    renderWithApi(
      <AttachmentGallery
        attachments={[sampleImage1, sampleVideo, hugeVideo]}
        scope={{ companyId: "comp-1" }}
      />,
      { hosted: true, client },
    );

    await waitFor(() => {
      expect(screen.getByAltText("Q4 Revenue")).toHaveAttribute(
        "src",
        "blob:http://localhost/test-blob-1",
      );
    });

    // Remote video under 25 MB shows click-to-load button instead of auto-downloading.
    expect(screen.getByRole("button", { name: /Load video/i })).toBeInTheDocument();
    // Remote video over 25 MB shows local playback notice.
    expect(screen.getByText(/exceeds the 25 MB remote preview limit/i)).toBeInTheDocument();

    clearAttachmentMediaCache();
    expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:http://localhost/test-blob-1");
  });
});
