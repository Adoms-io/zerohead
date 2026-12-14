import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { WORKTREES_API_LEVEL } from "../api/serverInfo";
import { ProjectsPage } from "./ProjectsPage";
import { SettingsPage } from "./SettingsPage";
import { TaskDetailPage } from "./TaskDetailPage";
import { ADA, COMPANY, renderInShell } from "../test/harness";

const SAMPLE_WORKTREE = {
  task_id: "task-1",
  project_id: "proj-1",
  path: "/tmp/zerohead/worktrees/task-1",
  branch: "zerohead/fix-auth-12345678",
  base_branch: "main",
  base_commit: "abc1234",
  status: "active",
  created_at: 1,
  updated_at: 2,
};

const SAMPLE_DIFF = {
  worktree: SAMPLE_WORKTREE,
  ahead: 2,
  behind: 0,
  dirty_count: 1,
  files: [
    {
      path: "src/auth.ts",
      status: "M",
      insertions: 12,
      deletions: 3,
      binary: false,
      untracked: false,
    },
  ],
  files_truncated: false,
  patch: "--- a/src/auth.ts\n+++ b/src/auth.ts\n+const ok = true;\n",
  working_tree_patch: "",
  patch_truncated: false,
};

const SAMPLE_TASK = {
  id: "task-1",
  number: 4,
  title: "Fix auth",
  description: "Fix redirect",
  status: "in_review",
  kind: "work",
  priority: "medium",
  project_id: "proj-1",
  assignee_agent_id: ADA.id,
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  status_version: 1,
  blocked_by: [],
  worktree: SAMPLE_WORKTREE,
  created_at: 1,
  updated_at: 2,
};

describe("Worktrees and sandboxes UI (Plan 34)", () => {
  it("renders worktree diff, expands per-file diff, merges, and confirms discard via ConfirmSheet", async () => {
    const discardForces: boolean[] = [];
    const { calls } = await renderInShell({
      entry: "/tasks/task-1",
      serverApiLevel: WORKTREES_API_LEVEL,
      routes: [{ path: "/tasks/:taskId", element: <TaskDetailPage /> }],
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "projects.list": () => ({
          projects: [
            {
              id: "proj-1",
              name: "App",
              path: "/tmp/app",
              environment: "local",
              workspace_mode: "worktree",
              base_branch: "main",
              sandbox_mode: "local",
              created_at: 1,
              updated_at: 1,
            },
          ],
        }),
        "tasks.get": () => ({ task: SAMPLE_TASK }),
        "tasks.list": () => ({ tasks: [SAMPLE_TASK] }),
        "tasks.comments": () => ({ comments: [] }),
        "tasks.worktree_diff": () => ({ diff: SAMPLE_DIFF }),
        "tasks.worktree_file_diff": (p) => ({
          path: p.path,
          patch: "@@ -1 +1 @@\n+const ok = true;",
          binary: false,
          truncated: false,
        }),
        "tasks.worktree_merge": () => ({
          merged: false,
          conflicts: ["src/auth.ts"],
          worktree: SAMPLE_WORKTREE,
        }),
        "tasks.worktree_discard": (p) => {
          const force = Boolean(p.force);
          discardForces.push(force);
          if (!force) {
            return {
              discarded: false,
              dirty_files: 1,
              unmerged_commits: 2,
              worktree: SAMPLE_WORKTREE,
            };
          }
          return {
            discarded: true,
            dirty_files: 1,
            unmerged_commits: 2,
            worktree: { ...SAMPLE_WORKTREE, status: "discarded" },
          };
        },
      },
    });

    // Branch pill & stats render
    expect(await screen.findByText("zerohead/fix-auth-12345678")).toBeInTheDocument();
    expect(screen.getByText(/\+12 -3 · 2 ahead · 1 uncommitted/)).toBeInTheDocument();

    // Expand Changes and load lazy file diff
    fireEvent.click(screen.getByRole("button", { name: /Changes \(1 file\)/i }));
    fireEvent.click(await screen.findByRole("button", { name: /src\/auth\.ts/i }));
    expect(await screen.findByText(/\+const ok = true;/)).toBeInTheDocument();

    // Open merge panel and trigger conflict reporting
    fireEvent.click(screen.getByRole("button", { name: /Merge into main/i }));
    fireEvent.click(screen.getByRole("button", { name: /Confirm merge into main/i }));
    expect(
      await screen.findByText(/Merge aborted cleanly because these files conflict with main/i),
    ).toBeInTheDocument();

    // Discard triggers soft check -> ConfirmSheet -> force discard
    fireEvent.click(screen.getByRole("button", { name: /^Discard$/i }));
    expect(
      await screen.findByText(/Discard 1 uncommitted file and 2 unmerged commits/i),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Discard worktree/i }));

    await waitFor(() => {
      expect(discardForces).toEqual([false, true]);
    });
    expect(calls.some((c) => c.method === "tasks.worktree_merge")).toBe(true);
  });

  it("lets the owner configure workspace mode and sandbox environment on ProjectsPage", async () => {
    const { calls } = await renderInShell({
      entry: "/projects",
      serverApiLevel: WORKTREES_API_LEVEL,
      routes: [{ path: "/projects", element: <ProjectsPage /> }],
      handlers: {
        "projects.list": () => ({ projects: [] }),
        "projects.inspect_git": () => ({
          is_git_repo: true,
          default_branch: "main",
          dirty: false,
        }),
        "environments.check": () => ({
          ok: true,
          detail: "Docker 27.0 is reachable.",
        }),
        "projects.create": (p) => ({
          project: {
            id: "proj-new",
            name: p.name,
            path: p.path,
            environment: p.sandbox_mode ?? "local",
            workspace_mode: p.workspace_mode ?? "worktree",
            base_branch: p.base_branch ?? "main",
            sandbox_mode: p.sandbox_mode ?? "local",
            environment_config: p.environment_config ?? null,
            created_at: 1,
            updated_at: 1,
          },
        }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: /New project/i }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "API" } });
    fireEvent.change(screen.getByLabelText("Working folder"), {
      target: { value: "/srv/api" },
    });
    fireEvent.click(screen.getByRole("button", { name: /Check folder/i }));
    expect(
      await screen.findByText(/Git repository detected \(default branch: main\)/i),
    ).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Environment"), { target: { value: "docker" } });
    fireEvent.click(screen.getByRole("button", { name: /Test connection/i }));
    expect(await screen.findByText(/Docker 27\.0 is reachable\./i)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /Create project/i }));
    await waitFor(() => {
      const create = calls.find((c) => c.method === "projects.create");
      expect(create).toBeDefined();
      expect(create?.params.workspace_mode).toBe("worktree");
      expect(create?.params.sandbox_mode).toBe("docker");
    });
  });

  it("renders company workspace and sandbox defaults on SettingsPage", async () => {
    const { calls } = await renderInShell({
      entry: "/settings/company",
      serverApiLevel: WORKTREES_API_LEVEL,
      routes: [{ path: "/settings/:section", element: <SettingsPage /> }],
      handlers: {
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: true,
            agents_delete_without_approval: false,
            default_workspace_mode: "worktree",
            low_trust_requires_sandbox: false,
          },
        }),
        "companies.update_settings": (p) => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: true,
            agents_delete_without_approval: false,
            default_workspace_mode: p.default_workspace_mode ?? "worktree",
            low_trust_requires_sandbox: Boolean(p.low_trust_requires_sandbox),
          },
        }),
      },
    });

    const toggle = await screen.findByRole("switch", {
      name: /Require a Docker or SSH sandbox for low-trust agents/i,
    });
    fireEvent.click(toggle);

    await waitFor(() => {
      expect(
        calls.some(
          (c) =>
            c.method === "companies.update_settings" &&
            c.params.company_id === COMPANY.id &&
            c.params.low_trust_requires_sandbox === true,
        ),
      ).toBe(true);
    });
  });
});
