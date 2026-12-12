import { fireEvent, screen, waitFor } from "@testing-library/react";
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
});
