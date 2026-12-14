import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { FOLDER_PICKER_API_LEVEL, SKILLS_API_LEVEL } from "../api/serverInfo";
import { MemoryLayout } from "../components/memory/MemoryLayout";
import { RunFeedbackBar } from "../components/skills/RunFeedbackBar";
import { CompanySkillsApprovalCard } from "../components/CompanySkillsApprovalCard";
import { ADA, COMPANY, renderInShell } from "../test/harness";
import { SkillsPage } from "./SkillsPage";

describe("Company Skills UI (Plan 33)", () => {
  it("lists company, team, and linked skills with connector badges and creates a new skill", async () => {
    const savedCalls: Array<Record<string, unknown>> = [];
    const { calls } = await renderInShell({
      entry: "/memory/skills",
      serverApiLevel: SKILLS_API_LEVEL,
      routes: [
        {
          path: "memory",
          element: <MemoryLayout />,
          children: [{ path: "skills", element: <SkillsPage /> }],
        },
      ],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "teams.list": () => ({
          teams: [
            {
              id: "team-eng",
              name: "Engineering",
              parent_agent_id: null,
              parent_team_id: null,
              created_at: 1,
              updated_at: 1,
            },
          ],
        }),
        "skills.list": () => ({
          skills: [
            {
              path: "skills/cold-outreach.md",
              slug: "cold-outreach",
              scope: "company",
              name: "Cold outreach follow-up",
              description: "Draft follow-ups",
              when_to_use: "When drafting sponsor outreach emails",
              triggers: ["cold email"],
              applies_to: { teams: [], agents: [] },
              required_connectors: ["gmail"],
              connector_statuses: [{ name: "gmail", ready: false, expired: false }],
              stats: { uses: 4, runs_used: 3, runs_succeeded: 3, thumbs_up: 2, thumbs_down: 0 },
              read_only: false,
            },
            {
              path: "teams/team-eng/skills/release.md",
              slug: "release",
              scope: "team",
              team_id: "team-eng",
              name: "Release checklist",
              description: "",
              when_to_use: "Before tagging a release",
              triggers: ["release"],
              applies_to: { teams: [], agents: [] },
              required_connectors: [],
              connector_statuses: [],
              stats: { uses: 0, runs_used: 0, runs_succeeded: 0, thumbs_up: 0, thumbs_down: 0 },
              read_only: false,
            },
          ],
        }),
        "skills.save": (params) => {
          savedCalls.push(params);
          return {
            change: {
              id: "c1",
              author_name: "user",
              author_id: "user",
              message: "Create skill",
              changed_at: 1,
              paths: [{ path: params.path, action: "added" }],
              changed: true,
            },
            revision: "rev1",
            skill: {
              summary: {
                path: params.path,
                slug: "triage",
                scope: "company",
                name: "Bug triage",
                description: "",
                when_to_use: "When triaging bugs",
                triggers: ["bug"],
                applies_to: { teams: [], agents: [] },
                required_connectors: [],
                connector_statuses: [],
                stats: { uses: 0, runs_used: 0, runs_succeeded: 0, thumbs_up: 0, thumbs_down: 0 },
                read_only: false,
              },
              frontmatter: params.frontmatter,
              body: params.body,
              raw: "",
              revision: "rev1",
              recent_changes: [],
              recent_uses: [],
              recent_feedback: [],
            },
          };
        },
      },
    });

    await screen.findByText("Cold outreach follow-up");
    expect(screen.getByText("Release checklist")).toBeInTheDocument();
    expect(screen.getByText("gmail (missing)")).toBeInTheDocument();
    expect(screen.getByText("3 runs · 2 👍")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "New skill" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Bug triage" } });
    fireEvent.change(screen.getByLabelText("When to use (shown in agent prompts)"), {
      target: { value: "When triaging bugs" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create skill" }));

    await waitFor(() => expect(savedCalls.length).toBe(1));
    expect(savedCalls[0]?.path).toBe("skills/bug-triage.md");
    expect(calls.some((c) => c.method === "skills.list")).toBe(true);
  });

  it("gates skills calls below SKILLS_API_LEVEL", async () => {
    const { calls } = await renderInShell({
      entry: "/memory/skills",
      serverApiLevel: SKILLS_API_LEVEL - 1,
      routes: [
        {
          path: "memory",
          element: <MemoryLayout />,
          children: [{ path: "skills", element: <SkillsPage /> }],
        },
      ],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
      },
    });

    await screen.findByText(/Update zerohead on this computer to manage Company Skills/i);
    expect(calls.some((c) => c.method.startsWith("skills."))).toBe(false);
  });

  it("records run feedback without waking runs and toggles company_skills_need_approval", async () => {
    const feedbackCalls: Array<Record<string, unknown>> = [];
    const settingsCalls: Array<Record<string, unknown>> = [];
    let needApproval = false;

    const { calls } = await renderInShell({
      entry: "/feedback-test",
      serverApiLevel: SKILLS_API_LEVEL,
      routes: [
        {
          path: "feedback-test",
          element: (
            <div>
              <RunFeedbackBar
                runId="run-1"
                agentId={ADA.id}
                agentName={ADA.name}
                taskTitle="Sponsor outreach"
                resultExcerpt="Sent 3 follow-ups."
              />
              <CompanySkillsApprovalCard />
            </div>
          ),
        },
      ],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: true,
            agents_delete_without_approval: false,
            company_skills_need_approval: needApproval,
          },
        }),
        "companies.update_settings": (p) => {
          settingsCalls.push(p);
          needApproval = Boolean(p.company_skills_need_approval);
          return {
            settings: {
              agents_edit_own_instructions: false,
              agents_hire_without_approval: false,
              agents_use_all_connectors: true,
              outside_calls_need_approval: true,
              agents_delete_without_approval: false,
              company_skills_need_approval: needApproval,
            },
          };
        },
        "skills.run_context": () => ({
          feedback: null,
          used_skills: [
            {
              id: "u1",
              skill_path: "skills/cold-outreach.md",
              run_id: "run-1",
              agent_id: ADA.id,
              created_at: 1,
            },
          ],
        }),
        "skills.feedback": (p) => {
          feedbackCalls.push(p);
          return {
            feedback: {
              id: "fb-1",
              run_id: "run-1",
              rating: p.rating,
              note: p.note ?? "",
              skill_path: p.skill_path,
              created_at: 1,
              updated_at: 1,
            },
          };
        },
      },
    });

    const goodBtn = await screen.findByRole("button", { name: "Thumbs up" });
    fireEvent.click(goodBtn);
    await waitFor(() => expect(feedbackCalls.length).toBe(1));
    expect(feedbackCalls[0]?.rating).toBe("up");
    expect(calls.some((c) => c.method === "agents.run_now" || c.method === "tasks.create")).toBe(
      false,
    );

    const toggle = await screen.findByRole("switch", {
      name: "Require approval for company-wide skill edits",
    });
    fireEvent.click(toggle);
    await waitFor(() => expect(settingsCalls.length).toBe(1));
    expect(settingsCalls[0]?.company_skills_need_approval).toBe(true);
  });

  it("lets the owner browse for a local skill folder and derives sourceName for Windows and POSIX paths", async () => {
    await renderInShell({
      entry: "/memory/skills",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "memory",
          element: <MemoryLayout />,
          children: [{ path: "skills", element: <SkillsPage /> }],
        },
      ],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "skills.list": () => ({ skills: [] }),
        "skills.sources.list": () => ({ sources: [] }),
        "projects.list": () => ({ projects: [] }),
        "fs.list_dirs": () => ({
          current: "C:\\repos\\acme\\.agents\\skills",
          parent: "C:\\repos\\acme\\.agents",
          home: "C:\\Users\\jawad",
          roots: ["C:\\"],
          current_is_git_repo: false,
          entries: [],
          truncated: false,
        }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: /Import \/ Link folder/i }));
    fireEvent.click(screen.getByRole("button", { name: /Browse/i }));
    await screen.findByTitle("C:\\repos\\acme\\.agents\\skills");
    fireEvent.click(screen.getByRole("button", { name: "Select this folder" }));

    await waitFor(() => {
      expect(screen.getByLabelText("Local folder path")).toHaveValue(
        "C:\\repos\\acme\\.agents\\skills",
      );
    });
    expect(screen.getByLabelText("Name (when linking)")).toHaveValue(".agents skills");
  });

  it("derives clean label for drive-root skills folder and keeps forward-slash Windows paths consistent", async () => {
    await renderInShell({
      entry: "/memory/skills",
      serverApiLevel: FOLDER_PICKER_API_LEVEL,
      routes: [
        {
          path: "memory",
          element: <MemoryLayout />,
          children: [{ path: "skills", element: <SkillsPage /> }],
        },
      ],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "skills.list": () => ({ skills: [] }),
        "skills.sources.list": () => ({ sources: [] }),
        "projects.list": () => ({
          projects: [
            {
              id: "proj-win",
              company_id: "comp-1",
              name: "WinApp",
              path: "C:/dev/app",
              workspace_mode: "direct",
              base_branch: null,
              sandbox_mode: "local",
              environment_config: null,
              created_at: 1,
            },
          ],
        }),
        "fs.list_dirs": () => ({
          current: "C:\\skills",
          parent: "C:\\",
          home: "C:\\Users\\jawad",
          roots: ["C:\\"],
          current_is_git_repo: false,
          entries: [],
          truncated: false,
        }),
      },
    });

    fireEvent.click(await screen.findByRole("button", { name: /Import \/ Link folder/i }));
    fireEvent.click(screen.getByRole("button", { name: /WinApp \(\.agents\/skills\)/i }));
    expect(screen.getByLabelText("Local folder path")).toHaveValue("C:/dev/app/.agents/skills");

    fireEvent.change(screen.getByLabelText("Name (when linking)"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: /Browse/i }));
    await screen.findByTitle("C:\\skills");
    fireEvent.click(screen.getByRole("button", { name: "Select this folder" }));
    await waitFor(() => {
      expect(screen.getByLabelText("Local folder path")).toHaveValue("C:\\skills");
    });
    expect(screen.getByLabelText("Name (when linking)")).toHaveValue("skills");
  });
});
