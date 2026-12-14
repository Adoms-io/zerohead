import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router";
import { describe, expect, it } from "vitest";
import { ApiProvider } from "../api/provider";
import { FOLDER_PICKER_API_LEVEL } from "../api/serverInfo";
import { ZeroheadClient } from "../api/ws";
import { COMPANY, renderInShell } from "../test/harness";
import { mountHosted } from "../test/hostedHarness";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { ProjectsPage } from "./ProjectsPage";

describe("ProjectsPage folder picker (Plan 43)", () => {
  it("picks a folder, auto-fills empty Name on create, preserves Name on edit, and triggers projects.inspect_git", async () => {
    const inspectedPaths: string[] = [];
    const { calls } = await renderInShell({
      entry: "/projects",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [{ path: "/projects", element: <ProjectsPage /> }],
      handlers: {
        "projects.list": () => ({
          projects: [
            {
              id: "proj-1",
              name: "Custom Name",
              path: "/srv/existing/one",
              environment: "local",
              workspace_mode: "worktree",
              base_branch: "main",
              sandbox_mode: "local",
              created_at: 1,
              updated_at: 1,
            },
          ],
        }),
        "fs.list_dirs": (p) => {
          const current = typeof p.path === "string" && p.path ? p.path : "/srv/code";
          return {
            current,
            parent: "/srv",
            home: "/srv/code",
            roots: ["/"],
            current_is_git_repo: current === "/srv/code/my-app",
            entries:
              current === "/srv/code"
                ? [
                    {
                      name: "my-app",
                      path: "/srv/code/my-app",
                      is_git_repo: true,
                      has_children: false,
                      hidden: false,
                    },
                  ]
                : [],
            truncated: false,
          };
        },
        "projects.inspect_git": (p) => {
          inspectedPaths.push(String(p.path));
          return {
            is_git_repo: true,
            default_branch: "main",
            dirty: false,
          };
        },
      },
    });

    // Create flow: Browse -> open my-app -> wait for current folder -> Select -> Name auto-fills
    fireEvent.click(await screen.findByRole("button", { name: /New project/i }));
    fireEvent.click(screen.getByRole("button", { name: /Browse/i }));
    fireEvent.click(await screen.findByRole("option", { name: /my-app/i }));
    await screen.findByText("Git repository");
    fireEvent.click(screen.getByRole("button", { name: "Select this folder" }));

    await waitFor(() => {
      expect(screen.getByLabelText("Working folder")).toHaveValue("/srv/code/my-app");
    });
    expect(screen.getByLabelText("Name")).toHaveValue("my-app");
    expect(inspectedPaths).toContain("/srv/code/my-app");

    // Close New project sheet, open Edit on existing project -> Name is preserved
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.click(screen.getByRole("button", { name: /Browse/i }));
    await screen.findByText("Choose working folder");
    fireEvent.click(await screen.findByRole("button", { name: "Home" }));
    fireEvent.click(await screen.findByRole("option", { name: /my-app/i }));
    await screen.findByText("Git repository");
    fireEvent.click(screen.getByRole("button", { name: "Select this folder" }));

    await waitFor(() => {
      expect(screen.getByLabelText("Working folder")).toHaveValue("/srv/code/my-app");
    });
    expect(screen.getByLabelText("Name")).toHaveValue("Custom Name");
    expect(calls.some((c) => c.method === "fs.list_dirs")).toBe(true);
  });

  it("hides Browse… below FOLDER_PICKER_API_LEVEL while keeping manual path entry", async () => {
    await renderInShell({
      entry: "/projects",
      serverApiLevel: FOLDER_PICKER_API_LEVEL - 1,
      routes: [{ path: "/projects", element: <ProjectsPage /> }],
      handlers: {
        "projects.list": () => ({ projects: [] }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: /New project/i }));
    expect(screen.queryByRole("button", { name: /Browse/i })).not.toBeInTheDocument();
    expect(screen.getByLabelText("Working folder")).toBeInTheDocument();
  });

  it("hides Browse… and Check folder in hosted mode and in local isRemote mode", async () => {
    // 1) Hosted mode via mountHosted
    {
      window.localStorage.setItem("zerohead.active_company_id", COMPANY.id);
      const hosted = await mountHosted(<ProjectsPage />, {
        respond: (method) => {
          if (method === "connect.status") {
            return {
              status: { linked: true, relay: "online", devices: [] },
              server: { version: "0.15.2", api_level: FOLDER_PICKER_API_LEVEL, min_app_level: 1 },
            };
          }
          if (method === "companies.list") return { companies: [COMPANY] };
          if (method === "projects.list") return { projects: [] };
          if (method === "companies.settings") {
            return {
              settings: {
                agents_edit_own_instructions: false,
                agents_hire_without_approval: false,
                agents_use_all_connectors: true,
                outside_calls_need_approval: true,
                agents_delete_without_approval: false,
                default_workspace_mode: "worktree",
                low_trust_requires_sandbox: false,
              },
            };
          }
          return {};
        },
      });
      await hosted.open();

      fireEvent.click(await screen.findByRole("button", { name: /New project/i }));
      expect(screen.queryByRole("button", { name: /Browse/i })).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /Check folder/i })).not.toBeInTheDocument();
      expect(
        screen.getByText(/folder browsing is only available on the computer itself/i),
      ).toBeInTheDocument();
    }

    // 2) Local isRemote mode
    {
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
                    version: "0.15.2",
                    api_level: FOLDER_PICKER_API_LEVEL,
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
              if (frame.method === "events.subscribe" || frame.method === "events.unsubscribe") {
                socket.replyOk(frame.id, {});
                return;
              }
              if (frame.method === "projects.list") {
                socket.replyOk(frame.id, { projects: [] });
                return;
              }
              if (frame.method === "companies.settings") {
                socket.replyOk(frame.id, {
                  settings: {
                    agents_edit_own_instructions: false,
                    agents_hire_without_approval: false,
                    agents_use_all_connectors: true,
                    outside_calls_need_approval: true,
                    agents_delete_without_approval: false,
                    default_workspace_mode: "worktree",
                    low_trust_requires_sandbox: false,
                  },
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
      const router = createMemoryRouter([{ path: "/projects", element: <ProjectsPage /> }], {
        initialEntries: ["/projects"],
      });
      render(
        <QueryClientProvider client={queryClient}>
          <ApiProvider client={local.client} createRemoteClient={() => remote.client}>
            <RouterProvider router={router} />
          </ApiProvider>
        </QueryClientProvider>,
      );
      await act(async () => {
        local.sockets[0]!.triggerOpen();
        remote.sockets[0]?.triggerOpen();
      });

      fireEvent.click(await screen.findByRole("button", { name: /New project/i }));
      expect(screen.queryByRole("button", { name: /Browse/i })).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /Check folder/i })).not.toBeInTheDocument();
      window.localStorage.removeItem("zerohead.active_computer");
    }
  });
});
