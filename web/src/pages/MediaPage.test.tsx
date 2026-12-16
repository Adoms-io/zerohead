import { act, cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MediaLibraryItem } from "../api/types";
import { clearAttachmentMediaCache } from "../lib/useAttachmentMedia";
import { ADA, COMPANY, renderInShell, type RpcHandlers } from "../test/harness";
import { CONNECT_STATUS, mountHosted, SERVER_INFO } from "../test/hostedHarness";
import { MediaPage } from "./MediaPage";

const photo: MediaLibraryItem = {
  source_kind: "task", task_number: 42, task_title: "Review",
  attachment: { id: "image", task_id: "t", title: "Sketch", kind: "image", bytes: 2048, created_at: 1000 },
};
const movie: MediaLibraryItem = {
  source_kind: "standalone_chat", chat_title: "Planning",
  attachment: { id: "video", chat_id: "ch", title: "Walkthrough", kind: "video", bytes: 4000, created_at: 2000 },
};
const assistant: MediaLibraryItem = {
  ...photo, source_kind: "assistant", assistant_id: ADA.id, agent_name: ADA.name, task_title: "Drawings",
  attachment: { ...photo.attachment, id: "a", title: "Drawing", agent_id: "different-uploader" },
};

function setup(handlers: RpcHandlers, serverApiLevel = 52) {
  return renderInShell({
    entry: "/media", routes: [{ path: "media", element: <MediaPage /> }], serverApiLevel,
    handlers: { "agents.list": () => ({ agents: [ADA] }), ...handlers },
  });
}

const originalCreate = URL.createObjectURL;
const originalRevoke = URL.revokeObjectURL;
beforeEach(() => {
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true }));
  URL.createObjectURL = vi.fn(() => "blob:preview");
  URL.revokeObjectURL = vi.fn();
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  window.localStorage.clear();
  clearAttachmentMediaCache();
  URL.createObjectURL = originalCreate;
  URL.revokeObjectURL = originalRevoke;
});

describe("Media", () => {
  it("loads hosted images via RPC and waits for explicit video playback across scopes", async () => {
    const user = userEvent.setup();
    window.localStorage.setItem("zerohead.active_company_id", COMPANY.id);
    const { calls, open } = mountHosted(<MediaPage />, {
      respond(method, params) {
        if (method === "connect.status") return { status: CONNECT_STATUS, server: { ...SERVER_INFO, api_level: 52 } };
        if (method === "agents.list") return { agents: [] };
        if (method === "attachments.list_company") return { items: [photo, movie], total_count: 2 };
        if (method === "attachments.read") return {
          mime_type: params.chat_id ? "video/mp4" : "image/png", data_base64: "YWJj",
          offset: 0, bytes_read: 3, total_bytes: 3, done: true,
        };
      },
    });
    await open();
    expect(await screen.findByAltText("Sketch")).toHaveAttribute("src", "blob:preview");
    const reads = () => calls.filter(({ method }) => method === "attachments.read").map(({ params }) => params);
    expect(reads()).toEqual([{ company_id: COMPANY.id, attachment_id: "image", offset: 0, limit: 524288 }]);
    await user.click(screen.getByRole("button", { name: "Open video: Walkthrough" }));
    const dialog = screen.getByRole("dialog");
    expect(await within(dialog).findByLabelText("Walkthrough")).toHaveAttribute("src", "blob:preview");
    expect(reads()[1]).toEqual({ chat_id: "ch", attachment_id: "video", offset: 0, limit: 524288 });
    expect(within(dialog).getByText("Download").closest("a")).toHaveAttribute("href", "blob:preview");
    expect(fetch).not.toHaveBeenCalled();
  });

  it("releases hosted tile blobs as they leave the viewport", async () => {
    const visibility = new Map<Element, (visible: boolean) => void>();
    vi.stubGlobal("IntersectionObserver", class {
      constructor(private callback: IntersectionObserverCallback, readonly options: IntersectionObserverInit) {}
      observe(target: Element) {
        visibility.set(target, (visible) => this.callback(
          [{ target, isIntersecting: visible } as IntersectionObserverEntry],
          this as unknown as IntersectionObserver,
        ));
      }
      disconnect() {}
    });
    let nextUrl = 0;
    URL.createObjectURL = vi.fn(() => `blob:preview-${++nextUrl}`);
    const bytes = 10 * 1024 * 1024;
    const items = Array.from({ length: 7 }, (_, i) => ({
      ...photo, attachment: { ...photo.attachment, title: `Tile ${i}`, id: `tile-${i}`, bytes },
    }));
    window.localStorage.setItem("zerohead.active_company_id", COMPANY.id);
    const { open } = mountHosted(<MediaPage />, {
      respond(method) {
        if (method === "connect.status") return { status: CONNECT_STATUS, server: { ...SERVER_INFO, api_level: 52 } };
        if (method === "agents.list") return { agents: [] };
        if (method === "attachments.list_company") return { items, total_count: items.length };
        if (method === "attachments.read") return {
          mime_type: "image/png", data_base64: "YWJj", offset: 0, bytes_read: 3, total_bytes: bytes, done: true,
        };
      },
    });
    await open();
    await screen.findByRole("button", { name: "Open image: Tile 6" });
    expect(screen.queryByAltText("Tile 0")).toBeNull();
    const tiles = [...visibility.values()];
    for (const [i, show] of tiles.entries()) {
      act(() => show(true));
      await screen.findByAltText(`Tile ${i}`);
    }
    const first = screen.getByAltText("Tile 0").getAttribute("src");
    expect(URL.revokeObjectURL).not.toHaveBeenCalled();
    act(() => tiles[0]!(false));
    expect(screen.queryByAltText("Tile 0")).toBeNull();
    expect(URL.revokeObjectURL).toHaveBeenCalledWith(first);
    expect(screen.getByAltText("Tile 6")).toBeInTheDocument();
  });

  it("appends pages, links back to sources and navigates previews across scopes", async () => {
    const user = userEvent.setup();
    const list = vi.fn(({ cursor }) => cursor
      ? { items: [movie, assistant], total_count: 3 }
      : { items: [photo], next_cursor: "next", total_count: 3 });
    await setup({ "attachments.list_company": list });
    expect(await screen.findByText("3 items")).toBeInTheDocument();
    expect(list).toHaveBeenCalledWith({ company_id: COMPANY.id, media_only: true });
    expect(screen.getByText(/You ·/)).toHaveTextContent("2 KB");
    await user.click(screen.getByRole("button", { name: "Load more" }));
    expect(await screen.findByText("Walkthrough")).toBeInTheDocument();
    expect(list).toHaveBeenLastCalledWith({ company_id: COMPANY.id, media_only: true, cursor: "next" });
    expect(screen.getByText("#42 Review")).toHaveAttribute("href", "/tasks/t");
    expect(screen.getByText("Planning")).toHaveAttribute("href", "/chat/ch");
    expect(screen.getByText("Drawings")).toHaveAttribute("href", `/assistants/${ADA.id}/t`);
    expect(screen.queryByText("Load more")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Open image: Sketch" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("Download").closest("a")).toHaveAttribute("href", "/api/attachments/company/comp-1/image?download=1");
    await user.keyboard("{ArrowRight}");
    expect(await within(dialog).findByLabelText("Walkthrough")).toHaveAttribute("src", "/api/attachments/chat/ch/video");
    expect(within(dialog).getByText("Download").closest("a")).toHaveAttribute("href", "/api/attachments/chat/ch/video?download=1");
    expect(within(dialog).getByRole("link", { name: "Planning" })).toHaveAttribute("href", "/chat/ch");
    expect(within(dialog).getByRole("button", { name: "Delete Walkthrough" })).toBeInTheDocument();
    const player = within(dialog).getByLabelText("Walkthrough");
    player.focus();
    expect(player).toHaveFocus();
    await user.keyboard("{ArrowLeft}");
    expect(within(dialog).getByLabelText("Walkthrough")).toBe(player);
    await user.keyboard("{ArrowRight}");
    expect(player).toHaveFocus();
    expect(within(dialog).getByLabelText("Walkthrough")).toBe(player);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("sends independent filters, debounces search and clears the filtered empty state", async () => {
    const user = userEvent.setup();
    const list = vi.fn((_params: Record<string, unknown>) => ({ items: [], total_count: 0 }));
    await setup({ "attachments.list_company": list });
    expect(await screen.findByText("No media in this company yet")).toBeInTheDocument();
    const company_id = COMPANY.id;
    await user.click(screen.getByText("Images"));
    expect(list).toHaveBeenLastCalledWith({ company_id, kind: "image" });
    await user.click(screen.getByText("Videos"));
    expect(list).toHaveBeenLastCalledWith({ company_id, kind: "video" });
    await user.click(screen.getByText("Links & media"));
    await user.selectOptions(screen.getByLabelText("Source"), "assistant");
    await user.selectOptions(screen.getByLabelText("Uploader"), "owner");
    expect(list).toHaveBeenLastCalledWith({ company_id, media_only: false, source: "assistant", owner_only: true });
    await user.selectOptions(screen.getByLabelText("Source"), "standalone_chat");
    await user.selectOptions(screen.getByLabelText("Uploader"), ADA.id);
    const before = Date.now();
    await user.selectOptions(screen.getByLabelText("Date range"), "7");
    const count = list.mock.calls.length;
    await user.type(screen.getByLabelText("Search media"), "  blueprint ");
    expect(list).toHaveBeenCalledTimes(count);
    await waitFor(() => expect(list).toHaveBeenCalledTimes(count + 1));
    expect(list).toHaveBeenLastCalledWith({
      company_id, media_only: false, source: "standalone_chat", agent_id: ADA.id,
      from_ts: expect.any(Number), query: "blueprint",
    });
    const from = list.mock.lastCall![0].from_ts;
    expect(from).toBeGreaterThanOrEqual(before - 7 * 86400000);
    expect(from).toBeLessThanOrEqual(Date.now() - 7 * 86400000);
    expect(await screen.findByText("No media matches these filters")).toBeInTheDocument();
    await user.click(screen.getByText("Clear filters"));
    expect(await screen.findByText("No media in this company yet")).toBeInTheDocument();
    expect(screen.getByLabelText("Uploader")).toHaveValue("");
    expect(screen.getByLabelText("Search media")).toHaveValue("");
  });

  it("confirms deletion using the owning company or chat and refreshes", async () => {
    const user = userEvent.setup();
    let items = [photo, movie];
    const remove = vi.fn(({ attachment_id }) => {
      items = items.filter((item) => item.attachment.id !== attachment_id);
      return { deleted: true };
    });
    await setup({ "attachments.list_company": () => ({ items, total_count: items.length }), "attachments.delete": remove });
    await user.click(await screen.findByRole("button", { name: "Delete Sketch" }));
    expect(remove).not.toHaveBeenCalled();
    await user.click(screen.getByText("Confirm delete"));
    expect(remove).toHaveBeenCalledWith({ company_id: COMPANY.id, attachment_id: "image" });
    expect(await screen.findByText("1 item")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Delete Walkthrough" }));
    await user.click(screen.getByText("Confirm delete"));
    expect(remove).toHaveBeenCalledWith({ chat_id: "ch", attachment_id: "video" });
    expect(await screen.findByText("No media in this company yet")).toBeInTheDocument();
  });

  it("refreshes on standalone chat rename, reassignment and deletion", async () => {
    let items: MediaLibraryItem[] = [movie];
    const { emitInstall } = await setup({ "attachments.list_company": () => ({ items, total_count: items.length }) });
    await screen.findByRole("link", { name: "Planning" });
    items = [{ ...movie, chat_title: "Renamed" }];
    await emitInstall("standalone_chat.updated", { chat: { id: "ch", title: "Renamed", company_id: COMPANY.id } });
    await screen.findByRole("link", { name: "Renamed" });
    items = [];
    await emitInstall("standalone_chat.updated", { chat: { id: "ch", title: "Renamed", company_id: "other" } });
    await screen.findByText("0 items");
    items = [movie];
    await emitInstall("standalone_chat.updated", { chat: { id: "ch", title: "Planning", company_id: COMPANY.id } });
    await screen.findByRole("link", { name: "Planning" });
    items = [];
    await emitInstall("standalone_chat.deleted", { chat_id: "ch" });
    await screen.findByText("0 items");
  });

  it("refreshes on company and standalone chat attachment events", async () => {
    let items: MediaLibraryItem[] = [];
    const { emit, emitInstall } = await setup({ "attachments.list_company": () => ({ items, total_count: items.length }) });
    await screen.findByText("0 items");
    items = [photo];
    await emit("attachment.created", { attachment: photo.attachment });
    await screen.findByText("Sketch");
    items = [photo, movie];
    await emitInstall("standalone_chat.attachment_created", { attachment: movie.attachment, chat_id: "ch" });
    await screen.findByText("Walkthrough");
    items = [movie];
    await emit("attachment.deleted", { attachment_id: "image", task_id: "t" });
    await waitFor(() => expect(screen.queryByText("Sketch")).toBeNull());
    items = [];
    await emitInstall("standalone_chat.attachment_deleted", { attachment_id: "video", chat_id: "ch" });
    await screen.findByText("0 items");
  });

  it.each([51, 52])("gates More and the direct route at level %i", async (level) => {
    const user = userEvent.setup();
    const list = vi.fn((_params: Record<string, unknown>) => ({ items: [], total_count: 0 }));
    await setup({ "attachments.list_company": list }, level);
    await screen.findByText(level === 51 ? /Update zerohead on this computer/ : "0 items");
    screen.getAllByRole("button", { name: "More" })[0]!.focus();
    await user.keyboard("{Enter}");
    const menu = await screen.findByRole("menu");
    expect(!!within(menu).queryByRole("menuitem", { name: "Media" })).toBe(level === 52);
    expect(list).toHaveBeenCalledTimes(level === 52 ? 1 : 0);
  });
});
