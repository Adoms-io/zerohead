import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { HarnessInfo } from "../api/types";
import { ADA, renderInShell, type RpcHandlers } from "../test/harness";
import { fiveTools, tool } from "../test/harnessTools";
import { AgentDetailPage } from "./AgentDetailPage";
import { AgentToolsPage } from "./AgentToolsPage";
import { HomePage } from "./HomePage";
import { SettingsPage } from "./SettingsPage";

afterEach(() => window.localStorage.clear());

const ROUTES = [
  { index: true, element: <HomePage /> },
  { path: "settings", element: <SettingsPage /> },
  { path: "settings/:section", element: <SettingsPage /> },
  { path: "settings/agent-tools", element: <AgentToolsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
];

/** A computer whose tools change as the app presses its buttons. */
function computer(initial: HarnessInfo[], waiting: unknown[] = []) {
  const rows = [...initial];
  const set = (harness: string, change: Partial<HarnessInfo>) => {
    const at = rows.findIndex((row) => row.harness === harness);
    rows[at] = { ...rows[at]!, ...change } as HarnessInfo;
    return rows[at]!;
  };
  const handlers: RpcHandlers = {
    "harness.list": () => ({ harnesses: rows }),
    "harness.check": (p) => ({ harness: rows.find((row) => row.harness === p["harness"]) }),
    "harness.waiting": () => ({ agents: waiting }),
    "harness.connect": (p) => ({
      harness: set(String(p["harness"]), {
        state: "connected",
        path: String(p["path"] ?? "/usr/bin/codex"),
        version: "codex-cli 0.172.0",
        connected_at: 5,
      }),
    }),
    "harness.disconnect": (p) => ({ harness: set(String(p["harness"]), { state: "not_connected" }) }),
    "harness.install": (p) => ({
      harness: set(String(p["harness"]), {
        install: {
          ...rows.find((row) => row.harness === p["harness"])!.install,
          run: { state: "running", output: ["$ curl …", "downloading"], started_at: 1 },
        },
      }),
    }),
    "agents.list": () => ({ agents: [ADA] }),
    "agents.get": () => ({ agent: ADA }),
  };
  return { rows, handlers };
}

async function open(entry: string, handlers: RpcHandlers, level?: number) {
  return renderInShell({ entry, routes: ROUTES, handlers, ...(level ? { serverApiLevel: level } : {}) });
}

const details = (row: HTMLElement) => row.querySelector("details") as HTMLDetailsElement;

describe("Agent tools", () => {
  it("is one quiet row per tool: its name, its state in words, one action, and Details closed", async () => {
    const { handlers } = computer(fiveTools());
    await open("/settings/agent-tools", handlers);
    const claude = await screen.findByTestId("tool-claude_code");
    await waitFor(() =>
      expect(within(claude).getByTestId("tool-state")).toHaveTextContent(
        "Connected · 2.1.332 (Claude Code) · signed in",
      ),
    );
    expect(within(claude).getByRole("button", { name: "Disconnect Claude Code" })).toBeInTheDocument();
    expect(within(screen.getByTestId("tool-codex")).getByTestId("tool-state")).toHaveTextContent(
      "Installed, not connected",
    );
    expect(within(screen.getByTestId("tool-pi")).getByTestId("tool-state")).toHaveTextContent(
      "Not installed",
    );
    // One action each: nothing else is a button outside Details.
    for (const name of ["codex", "pi"]) {
      const row = screen.getByTestId(`tool-${name}`);
      const outside = within(row)
        .getAllByRole("button")
        .filter((button) => !details(row).contains(button));
      expect(outside).toHaveLength(1);
    }
    // Everything else is under Details, closed.
    for (const row of screen.getAllByRole("listitem").filter((li) => li.querySelector("details"))) {
      expect(details(row).open).toBe(false);
    }
    expect(within(claude).getByText("/home/me/.local/bin/claude")).toBeInTheDocument();
    expect(within(claude).getByText(/adds nothing to Claude Code's own settings/)).toBeInTheDocument();
  });

  it("connects a tool only when its button is pressed", async () => {
    const { handlers } = computer(fiveTools());
    const view = await open("/settings/agent-tools", handlers);
    const codex = await screen.findByTestId("tool-codex");
    await waitFor(() => expect(view.calls.some((c) => c.method === "harness.check")).toBe(true));
    expect(view.calls.some((c) => c.method === "harness.connect")).toBe(false);
    await userEvent.setup().click(within(codex).getByRole("button", { name: "Connect Codex" }));
    await waitFor(() =>
      expect(within(codex).getByTestId("tool-state")).toHaveTextContent(/^Connected/),
    );
    expect(view.calls.filter((c) => c.method === "harness.connect")).toHaveLength(1);
    expect(within(codex).getByText("codex-cli 0.172.0")).toBeInTheDocument();
  });

  it("asks before disconnecting, says what stops, and shows what was left behind", async () => {
    const LEFT =
      "Claude Code is disconnected. zerohead left its entry in /x/mcp.json because it is not strict JSON; remove it yourself.";
    const { rows, handlers } = computer(fiveTools());
    handlers["harness.disconnect"] = (p) => {
      const left = tool(p["harness"] as "claude_code", { state: "not_connected", path: "/x/claude" });
      rows[0] = left;
      return { harness: left, notice: LEFT };
    };
    const view = await open("/settings/agent-tools", handlers);
    const claude = await screen.findByTestId("tool-claude_code");
    const user = userEvent.setup();
    await user.click(within(claude).getByRole("button", { name: "Disconnect Claude Code" }));
    expect(within(claude).getByText(/start no new run until you connect it again/)).toBeInTheDocument();
    expect(view.calls.some((c) => c.method === "harness.disconnect")).toBe(false);
    await user.click(within(claude).getByRole("button", { name: "Disconnect Claude Code" }));
    await waitFor(() =>
      expect(within(claude).getByTestId("tool-state")).toHaveTextContent("Installed, not connected"),
    );
    expect(within(claude).getByRole("status")).toHaveTextContent("remove it yourself");
  });

  it("Install opens the details with the vendor's exact command and sends it as the confirmation only from the second press", async () => {
    const { handlers } = computer(fiveTools());
    const view = await open("/settings/agent-tools", handlers);
    const pi = await screen.findByTestId("tool-pi");
    const user = userEvent.setup();
    expect(details(pi).open).toBe(false);
    await user.click(within(pi).getByRole("button", { name: "Install Pi" }));
    expect(details(pi).open).toBe(true);
    expect(within(pi).getByLabelText("Pi install command")).toHaveTextContent(
      "curl -fsSL https://vendor.test/pi/install.sh | bash",
    );
    expect(within(pi).getByText(/the vendor's own installer/)).toBeInTheDocument();
    expect(within(pi).getByText(/without sudo/)).toBeInTheDocument();
    expect(within(pi).getByText(/runs the vendor's script on this computer/)).toBeInTheDocument();
    expect(view.calls.some((c) => c.method === "harness.install")).toBe(false);
    await user.click(within(pi).getByRole("button", { name: "Run the installer" }));
    await waitFor(() => expect(view.calls.some((c) => c.method === "harness.install")).toBe(true));
    expect(view.calls.find((c) => c.method === "harness.install")!.params).toEqual({
      harness: "pi",
      confirm: "curl -fsSL https://vendor.test/pi/install.sh | bash",
    });
    expect(await within(pi).findByLabelText("Pi installer output")).toHaveTextContent("downloading");
  });

  it("where it cannot install, it says to follow the vendor's steps and offers no Install", async () => {
    const { handlers } = computer([
      tool("claude_code", {
        install: { supported: false, command: "curl x | bash", vendor_url: "https://vendor.test/c" },
      }),
      tool("codex"),
      tool("cursor"),
      tool("opencode"),
      tool("pi"),
    ]);
    await open("/settings/agent-tools", handlers);
    const claude = await screen.findByTestId("tool-claude_code");
    expect(within(claude).getByText(/cannot install Claude Code on this computer/)).toBeInTheDocument();
    expect(within(claude).queryByRole("button", { name: /Install/ })).toBeNull();
  });

  it("says a failed install in words, keeps its output, and opens the details itself", async () => {
    const { rows, handlers } = computer(fiveTools());
    rows[4] = {
      ...rows[4]!,
      install: {
        ...rows[4]!.install,
        run: {
          state: "failed",
          output: ["no space left"],
          started_at: 1,
          finished_at: 2,
          error: "the vendor's installer exited with code 7. Read its output above.",
        },
      },
    };
    await open("/settings/agent-tools", handlers);
    const pi = await screen.findByTestId("tool-pi");
    expect(within(pi).getByTestId("tool-state")).toHaveTextContent("The install failed");
    expect(details(pi).open).toBe(true);
    expect(within(pi).getByText(/exited with code 7/)).toBeInTheDocument();
    expect(within(pi).getByLabelText("Pi installer output")).toHaveTextContent("no space left");
    expect(within(pi).getByRole("button", { name: "Install Pi" })).toHaveTextContent("Try again");
  });

  it("an install that finished but left nothing zerohead can find says to give the full path", async () => {
    const { rows, handlers } = computer(fiveTools());
    rows[4] = {
      ...rows[4]!,
      install: {
        ...rows[4]!.install,
        run: { state: "succeeded", output: ["done"], started_at: 1, finished_at: 2 },
      },
    };
    await open("/settings/agent-tools", handlers);
    const pi = await screen.findByTestId("tool-pi");
    expect(within(pi).getByTestId("tool-state")).toHaveTextContent(
      "Installed, but zerohead could not find it. Give its full path.",
    );
    expect(details(pi).open).toBe(true);
    expect(within(pi).getByLabelText(/Give its full path/)).toBeInTheDocument();
    expect(within(pi).getByRole("button", { name: "Connect" })).toBeInTheDocument();
    expect(within(pi).queryByText(/Press Connect to use it/)).toBeNull();
  });

  it("the path field is plain text, not large monospace", async () => {
    const { handlers } = computer(fiveTools());
    await open("/settings/agent-tools", handlers);
    const field = within(await screen.findByTestId("tool-pi")).getByPlaceholderText("/home/you/bin/pi");
    expect(field.className).toBe("tool-field");
  });

  it("Cursor's row says zerohead puts its entry back before each run while it is connected", async () => {
    const { handlers } = computer([
      tool("claude_code"),
      tool("codex"),
      tool("cursor", {
        state: "connected",
        path: "/x/cursor-agent",
        version: "1",
        settings_file: "/home/me/.cursor/mcp.json",
      }),
      tool("opencode"),
      tool("pi"),
    ]);
    await open("/settings/agent-tools", handlers);
    const cursor = await screen.findByTestId("tool-cursor");
    expect(within(cursor).getByText(/puts it back before each run/)).toBeInTheDocument();
    expect(within(cursor).getByText("/home/me/.cursor/mcp.json")).toBeInTheDocument();
  });

  it("a computer without agent tools is told to update, and none are asked for", async () => {
    const view = await open("/settings/agent-tools", {}, 3);
    expect(await screen.findByText(/older than this app/)).toBeInTheDocument();
    expect(view.calls.some((c) => c.method.startsWith("harness."))).toBe(false);
  });

  it("Settings has a card that opens the list", async () => {
    const { handlers } = computer(fiveTools());
    await open("/settings/tools", handlers);
    const card = await screen.findByTestId("agent-tools-summary");
    await waitFor(() => expect(card).toHaveTextContent("1 of 5 agent tools are connected"));
    expect(within(card).getByRole("link", { name: "Open the list" })).toHaveAttribute(
      "href",
      "/settings/agent-tools",
    );
  });
});

describe("An agent whose tool is not connected", () => {
  it("is on Home as a thing that needs the owner, with the way to the list", async () => {
    const { handlers } = computer([
      tool("claude_code", { state: "not_connected", path: "/usr/bin/claude" }),
      tool("codex"),
      tool("cursor"),
      tool("opencode"),
      tool("pi"),
    ]);
    await open("/", handlers);
    const main = await screen.findByRole("main");
    expect(await within(main).findByText("Claude Code")).toBeInTheDocument();
    expect(within(main).getByText(/is not connected\./)).toBeInTheDocument();
    expect(within(main).getByText(/Ada waits for it and will not start a run/)).toBeInTheDocument();
    expect(within(main).getByRole("heading", { level: 1 })).toHaveTextContent("One thing needs you.");
    expect(within(main).getByRole("link", { name: "Open Agent tools" })).toHaveAttribute(
      "href",
      "/settings/agent-tools",
    );
  });

  it("says how many runs wait for it, and that old ones are dropped when it is connected", async () => {
    const { handlers } = computer(
      [
        tool("claude_code", { state: "not_connected", path: "/usr/bin/claude" }),
        tool("codex"),
        tool("cursor"),
        tool("opencode"),
        tool("pi"),
      ],
      [{ agent_id: ADA.id, harness: "claude_code", runs: 3 }],
    );
    await open("/", handlers);
    const main = await screen.findByRole("main");
    expect(await within(main).findByText(/Ada has 3 runs waiting for Claude Code/)).toBeInTheDocument();
    expect(within(main).getByText(/runs older than 7 days are dropped then/)).toBeInTheDocument();
  });

  it("is no thing at all once its tool is connected, or on a computer without tools", async () => {
    const { handlers } = computer(fiveTools());
    await open("/", handlers);
    const main = await screen.findByRole("main");
    await waitFor(() => expect(within(main).getByRole("heading", { level: 1 })).toHaveTextContent(/All quiet/));
    expect(within(main).queryByText(/is not connected/)).toBeNull();
  });

  it("cannot be run now: the button is off and the page says Connect Claude Code first", async () => {
    const { handlers } = computer([
      tool("claude_code", { state: "not_connected", path: "/usr/bin/claude" }),
      tool("codex"),
      tool("cursor"),
      tool("opencode"),
      tool("pi"),
    ]);
    await open(`/agents/${ADA.id}`, handlers);
    const notice = await screen.findByTestId("tool-notice");
    expect(notice).toHaveTextContent("Connect Claude Code first.");
    expect(notice).toHaveTextContent("Ada starts no run until it is connected.");
    expect(within(notice).getByRole("link", { name: "Open Agent tools" })).toHaveAttribute(
      "href",
      "/settings/agent-tools",
    );
    expect(screen.getByRole("button", { name: /Run now/ })).toBeDisabled();
  });
});
