import { fireEvent, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { FOLDER_PICKER_API_LEVEL } from "../api/serverInfo";
import { FolderPickerSheet } from "./FolderPickerSheet";
import { RpcFailure, renderInShell } from "../test/harness";

function PickerHost(props: {
  initialPath?: string;
  recentPaths?: string[];
  onSelect: (path: string) => void;
}) {
  const [open, setOpen] = useState(true);
  return (
    <FolderPickerSheet
      open={open}
      onOpenChange={setOpen}
      initialPath={props.initialPath}
      recentPaths={props.recentPaths}
      onSelect={props.onSelect}
    />
  );
}

describe("FolderPickerSheet", () => {
  it("opens at initialPath, shows Git badges, navigates via row/breadcrumb/Up/Quick places, and selects", async () => {
    const onSelect = vi.fn();
    const tree: Record<
      string,
      {
        parent: string | null;
        current_is_git_repo: boolean;
        entries: Array<{
          name: string;
          path: string;
          is_git_repo: boolean;
          has_children: boolean;
          hidden: boolean;
        }>;
      }
    > = {
      "/home/user/code": {
        parent: "/home/user",
        current_is_git_repo: false,
        entries: [
          {
            name: "my-repo",
            path: "/home/user/code/my-repo",
            is_git_repo: true,
            has_children: true,
            hidden: false,
          },
          {
            name: "notes",
            path: "/home/user/code/notes",
            is_git_repo: false,
            has_children: false,
            hidden: false,
          },
        ],
      },
      "/home/user/code/my-repo": {
        parent: "/home/user/code",
        current_is_git_repo: true,
        entries: [
          {
            name: "src",
            path: "/home/user/code/my-repo/src",
            is_git_repo: false,
            has_children: false,
            hidden: false,
          },
        ],
      },
      "/home/user": {
        parent: "/home",
        current_is_git_repo: false,
        entries: [
          {
            name: "code",
            path: "/home/user/code",
            is_git_repo: false,
            has_children: true,
            hidden: false,
          },
        ],
      },
      "/srv/work": {
        parent: "/srv",
        current_is_git_repo: true,
        entries: [],
      },
    };

    await renderInShell({
      entry: "/picker",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "/picker",
          element: (
            <PickerHost
              initialPath="/home/user/code"
              recentPaths={["/srv/work"]}
              onSelect={onSelect}
            />
          ),
        },
      ],
      handlers: {
        "fs.list_dirs": (p) => {
          const target = typeof p.path === "string" && p.path ? p.path : "/home/user";
          const node = tree[target];
          if (!node) throw new RpcFailure("invalid", "That folder does not exist.");
          return {
            current: target,
            parent: node.parent,
            home: "/home/user",
            roots: ["/"],
            current_is_git_repo: node.current_is_git_repo,
            entries: node.entries,
            truncated: false,
          };
        },
      },
    });

    expect(await screen.findByRole("option", { name: /my-repo/i })).toBeInTheDocument();
    expect(screen.getByText("Git")).toBeInTheDocument();

    // Single tap opens my-repo and displays Git repository badge in footer
    fireEvent.click(screen.getByRole("option", { name: /my-repo/i }));
    expect(await screen.findByText("Git repository")).toBeInTheDocument();
    expect(screen.getByRole("option", { name: /src/i })).toBeInTheDocument();

    // Up button navigates to parent (/home/user/code)
    fireEvent.click(screen.getByRole("button", { name: "Up" }));
    expect(await screen.findByRole("option", { name: /notes/i })).toBeInTheDocument();

    // Breadcrumb segment navigates to /home/user
    fireEvent.click(screen.getByRole("button", { name: "user" }));
    expect(await screen.findByRole("option", { name: /code/i })).toBeInTheDocument();

    // Quick place recent chip navigates to /srv/work
    fireEvent.click(screen.getByRole("button", { name: "work" }));
    expect(await screen.findByText("No subfolders here.")).toBeInTheDocument();

    // Confirm selection
    fireEvent.click(screen.getByRole("button", { name: "Select this folder" }));
    expect(onSelect).toHaveBeenCalledWith("/srv/work");
  });

  it("falls back to Home when initialPath is missing", async () => {
    await renderInShell({
      entry: "/picker",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "/picker",
          element: <PickerHost initialPath="/does/not/exist" onSelect={vi.fn()} />,
        },
      ],
      handlers: {
        "fs.list_dirs": (p) => {
          if (p.path === "/does/not/exist") {
            throw new RpcFailure("invalid", "That folder does not exist.");
          }
          return {
            current: "/home/user",
            parent: "/home",
            home: "/home/user",
            roots: ["/"],
            current_is_git_repo: false,
            entries: [
              {
                name: "projects",
                path: "/home/user/projects",
                is_git_repo: false,
                has_children: false,
                hidden: false,
              },
            ],
            truncated: false,
          };
        },
      },
    });

    expect(
      await screen.findByText(/Could not open that folder — showing Home instead\./i),
    ).toBeInTheDocument();
    expect(await screen.findByRole("option", { name: /projects/i })).toBeInTheDocument();
  });

  it("supports search (including server query when truncated), hidden toggle, New folder, Go to path, and keyboard nav", async () => {
    const onSelect = vi.fn();
    const { calls } = await renderInShell({
      entry: "/picker",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "/picker",
          element: <PickerHost onSelect={onSelect} />,
        },
      ],
      handlers: {
        "fs.list_dirs": (p) => {
          const target = typeof p.path === "string" && p.path ? p.path : "/home/user";
          if (target === "/srv/repos") {
            return {
              current: "/srv/repos",
              parent: "/srv",
              home: "/home/user",
              roots: ["/"],
              current_is_git_repo: false,
              entries: [],
              truncated: false,
            };
          }
          if (target === "/home/user/fresh") {
            return {
              current: "/home/user/fresh",
              parent: "/home/user",
              home: "/home/user",
              roots: ["/"],
              current_is_git_repo: false,
              entries: [],
              truncated: false,
            };
          }
          if (p.query === "zeta") {
            return {
              current: "/home/user",
              parent: "/home",
              home: "/home/user",
              roots: ["/"],
              current_is_git_repo: false,
              entries: [
                {
                  name: "zeta-app",
                  path: "/home/user/zeta-app",
                  is_git_repo: true,
                  has_children: false,
                  hidden: false,
                },
              ],
              truncated: false,
            };
          }
          const base = [
            {
              name: "alpha",
              path: "/home/user/alpha",
              is_git_repo: false,
              has_children: false,
              hidden: false,
            },
          ];
          if (p.show_hidden) {
            base.unshift({
              name: ".config",
              path: "/home/user/.config",
              is_git_repo: false,
              has_children: false,
              hidden: true,
            });
          }
          return {
            current: "/home/user",
            parent: "/home",
            home: "/home/user",
            roots: ["/"],
            current_is_git_repo: false,
            entries: base,
            truncated: true,
          };
        },
        "fs.create_dir": (p) => ({
          entry: {
            name: p.name,
            path: `${p.parent}/${p.name}`,
            is_git_repo: false,
            has_children: false,
            hidden: false,
          },
        }),
      },
    });

    expect(await screen.findByText(/Showing the first 500 folders/i)).toBeInTheDocument();

    // Toggle Hidden
    fireEvent.click(screen.getByRole("button", { name: "Hidden" }));
    expect(await screen.findByRole("option", { name: /\.config/i })).toBeInTheDocument();

    // Search triggers client filter + debounced server query when truncated
    const search = screen.getByLabelText("Filter folders");
    fireEvent.change(search, { target: { value: "zeta" } });
    expect(await screen.findByRole("option", { name: /zeta-app/i })).toBeInTheDocument();
    expect(
      calls.some((c) => c.method === "fs.list_dirs" && c.params.query === "zeta"),
    ).toBe(true);

    // Clear filter and test keyboard ArrowDown + Enter + Backspace
    fireEvent.change(search, { target: { value: "" } });
    await screen.findByRole("option", { name: /alpha/i });
    const listbox = screen.getByRole("listbox", { name: "Folders" });
    fireEvent.keyDown(listbox, { key: "ArrowDown" });
    expect(screen.getByRole("option", { name: /alpha/i })).toHaveAttribute(
      "aria-selected",
      "true",
    );

    // Go to path
    fireEvent.click(screen.getByRole("button", { name: "Go to path" }));
    const goToInput = screen.getByLabelText("Go to folder path");
    fireEvent.change(goToInput, { target: { value: "/srv/repos" } });
    fireEvent.keyDown(goToInput, { key: "Enter" });
    await waitFor(() => {
      expect(screen.getByTitle("/srv/repos")).toBeInTheDocument();
    });

    // Backspace goes to parent (/srv -> Home chip back to /home/user)
    fireEvent.click(screen.getByRole("button", { name: "Home" }));
    await screen.findByRole("option", { name: /alpha/i });

    // Create new folder and navigate into it
    fireEvent.click(screen.getByRole("button", { name: "New folder" }));
    const newInput = screen.getByLabelText("New folder name");
    fireEvent.change(newInput, { target: { value: "fresh" } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    await waitFor(() => {
      expect(screen.getByTitle("/home/user/fresh")).toBeInTheDocument();
    });

    // Cmd/Ctrl+Enter confirms selection
    fireEvent.keyDown(screen.getByRole("listbox", { name: "Folders" }), {
      key: "Enter",
      ctrlKey: true,
    });
    expect(onSelect).toHaveBeenCalledWith("/home/user/fresh");
  });

  it("activates focused buttons cleanly on Enter instead of hijacking to activeIndex (and syncs activeIndex on focus)", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const onOpenChange = vi.fn();
    const { calls } = await renderInShell({
      entry: "/picker",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "/picker",
          element: (
            <FolderPickerSheet
              open={true}
              onOpenChange={onOpenChange}
              initialPath="/home/user"
              onSelect={onSelect}
            />
          ),
        },
      ],
      handlers: {
        "fs.list_dirs": (p) => {
          const target = typeof p.path === "string" && p.path ? p.path : "/home/user";
          if (target === "/home/user/beta") {
            return {
              current: "/home/user/beta",
              parent: "/home/user",
              home: "/home/user",
              roots: ["/"],
              current_is_git_repo: false,
              entries: [],
              truncated: false,
            };
          }
          if (target === "/home") {
            return {
              current: "/home",
              parent: "/",
              home: "/home/user",
              roots: ["/"],
              current_is_git_repo: false,
              entries: [],
              truncated: false,
            };
          }
          return {
            current: "/home/user",
            parent: "/home",
            home: "/home/user",
            roots: ["/"],
            current_is_git_repo: false,
            entries: [
              {
                name: "alpha",
                path: "/home/user/alpha",
                is_git_repo: false,
                has_children: false,
                hidden: false,
              },
              {
                name: "beta",
                path: "/home/user/beta",
                is_git_repo: false,
                has_children: false,
                hidden: false,
              },
            ],
            truncated: false,
          };
        },
      },
    });

    // Only one fs.list_dirs call on open (with initialPath, not Home first)
    await screen.findByRole("option", { name: /beta/i });
    const listCalls = calls.filter((c) => c.method === "fs.list_dirs");
    expect(listCalls).toHaveLength(1);
    expect(listCalls[0]?.params.path).toBe("/home/user");

    // Focus non-active row (beta) -> updates activeIndex and Enter opens beta (not alpha)
    const betaOption = screen.getByRole("option", { name: /beta/i });
    fireEvent.focus(betaOption);
    betaOption.focus();
    expect(betaOption).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{Enter}");
    expect(await screen.findByTitle("/home/user/beta")).toBeInTheDocument();

    // Focus breadcrumb "home" and press Enter -> navigates to /home
    const homeCrumb = screen.getByRole("button", { name: "home" });
    homeCrumb.focus();
    await user.keyboard("{Enter}");
    expect(await screen.findByTitle("/home")).toBeInTheDocument();

    // Focus Select this folder and press Enter -> selects /home (even if entries were present)
    const selectBtn = screen.getByRole("button", { name: "Select this folder" });
    selectBtn.focus();
    await user.keyboard("{Enter}");
    expect(onSelect).toHaveBeenCalledWith("/home");

    // Focus Cancel and press Enter -> closes sheet
    const cancelBtn = screen.getByRole("button", { name: "Cancel" });
    cancelBtn.focus();
    await user.keyboard("{Enter}");
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("closes only Go to path or New folder on Escape without closing the sheet", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/picker",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "/picker",
          element: <PickerHost onSelect={vi.fn()} />,
        },
      ],
      handlers: {
        "fs.list_dirs": () => ({
          current: "/home/user",
          parent: "/home",
          home: "/home/user",
          roots: ["/"],
          current_is_git_repo: false,
          entries: [],
          truncated: false,
        }),
      },
    });

    await screen.findByRole("button", { name: "Go to path" });

    // Open Go to path, trigger validation error, press Escape -> closes Go to path and keeps sheet open
    await user.click(screen.getByRole("button", { name: "Go to path" }));
    const goToInput = screen.getByLabelText("Go to folder path");
    expect(goToInput).toBeInTheDocument();
    await user.clear(goToInput);
    await user.type(goToInput, "relative/bad");
    await user.keyboard("{Enter}");
    expect(screen.getByText("Enter an absolute folder path.")).toBeInTheDocument();

    await user.keyboard("{Escape}");
    expect(screen.queryByLabelText("Go to folder path")).not.toBeInTheDocument();
    expect(screen.queryByText("Enter an absolute folder path.")).not.toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBeInTheDocument();

    // Open New folder, press Escape -> closes New folder and keeps sheet open
    await user.click(screen.getByRole("button", { name: "New folder" }));
    expect(screen.getByLabelText("New folder name")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(screen.queryByLabelText("New folder name")).not.toBeInTheDocument();
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("retains chrome and recovers via Up or Home after navigating to an unreadable folder", async () => {
    await renderInShell({
      entry: "/picker",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "/picker",
          element: <PickerHost onSelect={vi.fn()} />,
        },
      ],
      handlers: {
        "fs.list_dirs": (p) => {
          if (p.path === "/home/user/secret") {
            throw new RpcFailure("conflict", "Permission denied opening that folder.");
          }
          return {
            current: "/home/user",
            parent: "/home",
            home: "/home/user",
            roots: ["/"],
            current_is_git_repo: false,
            entries: [
              {
                name: "secret",
                path: "/home/user/secret",
                is_git_repo: false,
                has_children: false,
                hidden: false,
              },
            ],
            truncated: false,
          };
        },
      },
    });

    const secretOption = await screen.findByRole("option", { name: /secret/i });
    fireEvent.click(secretOption);

    expect(
      await screen.findByText("Permission denied opening that folder."),
    ).toBeInTheDocument();

    // Chrome remains visible and clickable; Select this folder is disabled on error
    expect(screen.getByRole("button", { name: "Home" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Up" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Select this folder" })).toBeDisabled();

    // Recover via Up back to /home/user
    fireEvent.click(screen.getByRole("button", { name: "Up" }));
    expect(await screen.findByRole("option", { name: /secret/i })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Select this folder" })).toBeEnabled();

    // Trigger error again and recover via Home
    fireEvent.click(screen.getByRole("option", { name: /secret/i }));
    expect(
      await screen.findByText("Permission denied opening that folder."),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Home" }));
    expect(await screen.findByRole("option", { name: /secret/i })).toBeInTheDocument();
  });

  it("resets truncated state when toggling Hidden off and clears pathError on Go to path Cancel", async () => {
    const { calls } = await renderInShell({
      entry: "/picker",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "/picker",
          element: <PickerHost onSelect={vi.fn()} />,
        },
      ],
      handlers: {
        "fs.list_dirs": (p) => ({
          current: "/home/user",
          parent: "/home",
          home: "/home/user",
          roots: ["/"],
          current_is_git_repo: false,
          entries: [
            {
              name: "alpha",
              path: "/home/user/alpha",
              is_git_repo: false,
              has_children: false,
              hidden: false,
            },
          ],
          // Only truncated when show_hidden is true
          truncated: Boolean(p.show_hidden),
        }),
      },
    });

    await screen.findByRole("option", { name: /alpha/i });
    // Toggle Hidden ON -> truncated becomes true
    fireEvent.click(screen.getByRole("button", { name: "Hidden" }));
    expect(await screen.findByText(/Showing the first 500 folders/i)).toBeInTheDocument();

    // Toggle Hidden OFF -> truncated becomes false and dirWasTruncated resets
    fireEvent.click(screen.getByRole("button", { name: "Hidden" }));
    await waitFor(() => {
      expect(screen.queryByText(/Showing the first 500 folders/i)).not.toBeInTheDocument();
    });

    const countBeforeFilter = calls.length;
    fireEvent.change(screen.getByLabelText("Filter folders"), { target: { value: "alp" } });
    // Wait past the 200ms debounce window and confirm no extra server query was sent
    await new Promise((r) => setTimeout(r, 260));
    expect(calls.length).toBe(countBeforeFilter);

    // Go to path Cancel clears pathError
    fireEvent.click(screen.getByRole("button", { name: "Go to path" }));
    fireEvent.change(screen.getByLabelText("Go to folder path"), { target: { value: "bad" } });
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(screen.getByText("Enter an absolute folder path.")).toBeInTheDocument();
    fireEvent.click(screen.getAllByRole("button", { name: "Cancel" })[0]!);
    expect(screen.queryByText("Enter an absolute folder path.")).not.toBeInTheDocument();
  });
});
