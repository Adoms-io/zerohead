import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { ApiProvider } from "../api/provider";
import { INSTANCE_SETTINGS_API_LEVEL } from "../api/serverInfo";
import type { InstanceSettings } from "../api/types";
import { ZeroheadClient } from "../api/ws";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { COMPANY, NEVER_ANSWERED, renderInShell, RpcFailure, type RpcHandlers } from "../test/harness";
import { mountHosted } from "../test/hostedHarness";
import { ConcurrencyCard } from "./ConcurrencyCard";

const ROUTES = [{ index: true, element: <ConcurrencyCard /> }];

const DEFAULT_SETTINGS: InstanceSettings = {
  max_runs: 2,
  default_max_runs: 2,
  min_max_runs: 1,
  max_max_runs: 64,
  max_runs_source: "default",
};

async function card(handlers: RpcHandlers = {}, serverApiLevel = INSTANCE_SETTINGS_API_LEVEL) {
  return renderInShell({ entry: "/", routes: ROUTES, handlers, serverApiLevel });
}

const callsOf = (calls: Array<{ method: string }>, method: string) =>
  calls.filter((c) => c.method === method).length;

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

describe("Settings → General → Runs at once", () => {
  it("stays hidden and sends no instance.settings call below INSTANCE_SETTINGS_API_LEVEL", async () => {
    const { calls } = await card({}, INSTANCE_SETTINGS_API_LEVEL - 1);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(screen.queryByTestId("concurrency-card")).toBeNull();
    expect(callsOf(calls, "instance.settings")).toBe(0);
  });

  it("renders default value, bounds, and the non-destructive lowering note", async () => {
    await card({ "instance.settings": () => ({ settings: DEFAULT_SETTINGS }) });
    const view = await screen.findByTestId("concurrency-card");
    const input = await within(view).findByLabelText("Maximum concurrent runs");
    expect(input).toHaveValue(2);
    expect(within(view).getByText(/Default is 2 \(1–64\)/)).toBeInTheDocument();
    expect(within(view).getByText(/Lowering this does not stop running agents\./)).toBeInTheDocument();
    expect(within(view).getByRole("button", { name: "Save" })).toBeDisabled();
  });

  it("validates out-of-range and non-integer inputs without calling the server", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "instance.settings": () => ({ settings: DEFAULT_SETTINGS }),
    });
    const input = await screen.findByLabelText("Maximum concurrent runs");

    for (const bad of ["0", "65", "1.5", "-2", ""]) {
      fireEvent.change(input, { target: { value: bad } });
      await user.click(screen.getByRole("button", { name: "Save" }));
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "Enter a whole number from 1 to 64.",
      );
      expect(input).toHaveAttribute("aria-invalid", "true");
    }
    expect(callsOf(calls, "instance.update_settings")).toBe(0);
  });

  it("does not send a redundant update when unchanged", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "instance.settings": () => ({ settings: DEFAULT_SETTINGS }),
    });
    const input = await screen.findByLabelText("Maximum concurrent runs");
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    fireEvent.submit(input.closest("form")!);
    expect(callsOf(calls, "instance.update_settings")).toBe(0);

    fireEvent.change(input, { target: { value: "02" } });
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(callsOf(calls, "instance.update_settings")).toBe(0);
  });

  it("saves a valid update once and updates from the response", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "instance.settings": () => ({ settings: DEFAULT_SETTINGS }),
      "instance.update_settings": (params) => ({
        settings: {
          ...DEFAULT_SETTINGS,
          max_runs: params.max_runs as number,
          max_runs_source: "setting",
        },
      }),
    });
    const input = await screen.findByLabelText("Maximum concurrent runs");
    await user.clear(input);
    await user.type(input, "5");
    const save = screen.getByRole("button", { name: "Save" });
    expect(save).toBeEnabled();
    await user.click(save);

    await waitFor(() => expect(callsOf(calls, "instance.update_settings")).toBe(1));
    expect(calls.find((c) => c.method === "instance.update_settings")?.params).toEqual({
      max_runs: 5,
    });
    await waitFor(() => expect(input).toHaveValue(5));
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  });

  it("disables controls while saving and displays server refusal errors", async () => {
    const user = userEvent.setup();
    const { calls } = await card({
      "instance.settings": () => ({ settings: DEFAULT_SETTINGS }),
      "instance.update_settings": () => NEVER_ANSWERED,
    });
    const input = await screen.findByLabelText("Maximum concurrent runs");
    await user.clear(input);
    await user.type(input, "6");
    await user.dblClick(screen.getByRole("button", { name: "Save" }));
    expect(callsOf(calls, "instance.update_settings")).toBe(1);
    await waitFor(() => expect(screen.getByRole("button", { name: "Saving…" })).toBeDisabled());
    expect(input).toBeDisabled();

    cleanup();
    await card({
      "instance.settings": () => ({ settings: DEFAULT_SETTINGS }),
      "instance.update_settings": () => {
        throw new RpcFailure("conflict", "Do this on the computer itself.");
      },
    });
    const input2 = await screen.findByLabelText("Maximum concurrent runs");
    await user.clear(input2);
    await user.type(input2, "6");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Do this on the computer itself.");
  });

  it("updates live when instance.settings_changed arrives", async () => {
    const { emitInstall } = await card({
      "instance.settings": () => ({ settings: DEFAULT_SETTINGS }),
    });
    const input = await screen.findByLabelText("Maximum concurrent runs");
    expect(input).toHaveValue(2);

    await emitInstall("instance.settings_changed", {
      settings: {
        ...DEFAULT_SETTINGS,
        max_runs: 8,
        max_runs_source: "setting",
      },
    });
    await waitFor(() => expect(input).toHaveValue(8));
  });

  it("renders read-only in hosted Connect mode", async () => {
    const view = mountHosted(<ConcurrencyCard />, {
      respond: (method) => {
        if (method === "connect.status") {
          return {
            status: {},
            server: {
              version: "0.22.1",
              api_level: INSTANCE_SETTINGS_API_LEVEL,
              min_app_level: 1,
            },
          };
        }
        if (method === "instance.settings") {
          return {
            settings: { ...DEFAULT_SETTINGS, max_runs: 4, max_runs_source: "setting" },
          };
        }
        return undefined;
      },
    });
    await view.open();
    expect(await screen.findByTestId("concurrency-value")).toHaveTextContent(
      "4 runs at once (saved)",
    );
    expect(screen.getByTestId("concurrency-remote")).toHaveTextContent(
      "Change this on the computer itself.",
    );
    expect(screen.queryByLabelText("Maximum concurrent runs")).toBeNull();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("renders read-only when viewing a remembered remote computer (isRemote)", async () => {
    window.localStorage.setItem("zerohead.device_token", "tok-1");
    window.localStorage.setItem("zerohead.active_company_id", COMPANY.id);
    window.localStorage.setItem("zerohead.active_computer", "rem-1");

    const makeClient = (remoteName?: string) => {
      const sockets: FakeWebSocket[] = [];
      const client = new ZeroheadClient({
        createSocket: () => {
          const ws = new FakeWebSocket();
          ws.onSend = (frame, socket) => {
            if (frame.method === "auth.login") {
              socket.replyOk(frame.id, {
                device: SAMPLE_DEVICE,
                server: {
                  version: "0.22.1",
                  api_level: INSTANCE_SETTINGS_API_LEVEL,
                  min_app_level: 1,
                },
                ...(remoteName
                  ? {
                      remote: {
                        id: "rem-1",
                        name: remoteName,
                        connect_device_id: "cd-1",
                      },
                    }
                  : {}),
              });
              return;
            }
            if (frame.method === "remotes.list") {
              socket.replyOk(frame.id, {
                remotes: [
                  {
                    id: "rem-1",
                    name: "Workstation",
                    computer_id: "c-1",
                    device_id: "d-1",
                    added_at: 1,
                  },
                ],
                local_name: "Laptop",
              });
              return;
            }
            if (frame.method === "instance.settings") {
              socket.replyOk(frame.id, {
                settings: { ...DEFAULT_SETTINGS, max_runs: 3, max_runs_source: "setting" },
              });
              return;
            }
            socket.replyOk(frame.id, {});
          };
          sockets.push(ws);
          return ws;
        },
      });
      return { client, sockets };
    };

    const local = makeClient();
    const remote = makeClient("Workstation");
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
    });
    const router = createMemoryRouter(ROUTES, { initialEntries: ["/"] });
    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={local.client} createRemoteClient={() => remote.client}>
          <RouterProvider router={router} />
        </ApiProvider>
      </QueryClientProvider>,
    );
    await act(async () => {
      local.sockets[0]!.triggerOpen();
    });
    await waitFor(() => expect(remote.sockets.length).toBeGreaterThan(0));
    await act(async () => {
      remote.sockets[0]!.triggerOpen();
    });

    expect(await screen.findByTestId("concurrency-value")).toHaveTextContent(
      "3 runs at once (saved)",
    );
    expect(screen.getByTestId("concurrency-remote")).toHaveTextContent(
      "Change this on the computer itself.",
    );
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("renders read-only when overridden by --max-runs or ZEROHEAD_MAX_RUNS", async () => {
    await card({
      "instance.settings": () => ({
        settings: { ...DEFAULT_SETTINGS, max_runs: 9, max_runs_source: "flag" },
      }),
    });
    expect(await screen.findByTestId("concurrency-value")).toHaveTextContent("9 runs at once");
    expect(screen.getByTestId("concurrency-override")).toHaveTextContent("--max-runs");
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();

    cleanup();
    await card({
      "instance.settings": () => ({
        settings: { ...DEFAULT_SETTINGS, max_runs: 1, max_runs_source: "env" },
      }),
    });
    expect(await screen.findByTestId("concurrency-value")).toHaveTextContent("1 run at once");
    expect(screen.getByTestId("concurrency-override")).toHaveTextContent("ZEROHEAD_MAX_RUNS");
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });
});
