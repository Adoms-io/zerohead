import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import * as provider from "../api/provider";
import { COMPANY, renderInShell, RpcFailure } from "../test/harness";
import { previewSkill } from "../components/skills/SlashFields";
import { SkillsPage } from "./SkillsPage";
import { SkillDetailPage } from "./SkillDetailPage";

const skill = {
  path: "skills/review.md",
  name: "Review notes",
  slug: "review",
  slash: "review",
  scope: "personal",
  description: "Review today's notes",
  when_to_use: "",
  triggers: [],
  required_connectors: [],
  applies_to: { agents: [], teams: [] },
  connector_statuses: [],
  stats: { runs_used: 2, thumbs_up: 0, thumbs_down: 0 },
};
const detail = {
  summary: skill,
  frontmatter: { ...skill, arguments: [{ name: "topic" }] },
  body: "$1 and {{topic}} with $ARGUMENTS",
  revision: "rev",
  recent_changes: [],
  recent_uses: [],
  recent_feedback: [],
};

function workspace(entry = "/skills", company = false, failRefresh = false) {
  const companies = company ? [COMPANY] : [];
  return renderInShell({
    entry,
    companies,
    serverApiLevel: 56,
    routes: [
      { path: "skills", element: <SkillsPage /> },
      { path: "skills/*", element: <SkillDetailPage /> },
    ],
    handlers: {
      "companies.list": () => ({ companies }),
      "personal_skills.list": () => ({ skills: [skill] }),
      "personal_skills.get": () => ({ skill: detail }),
      "personal_skills.save": () => ({ skill: detail }),
      "personal_skills.sources.list": () => ({ sources: [] }),
      "skills.list": () => ({ skills: [{ ...skill, scope: "company", name: "Company notes" }] }),
      "fs.list_dirs": () => ({ current: "/home/test", home: "/home/test", entries: [], roots: [] }),
      "slash.catalog": () => ({
        entries: [{ name: "cost", description: "Show cost", execution_mode: "control_plane" }],
      }),
      "harness.list": () => ({
        harnesses: [{ harness: "pi", label: "Tool", state: "connected", install: { run: null } }],
      }),
      "harness.commands": ({ refresh }) => {
        if (refresh && failRefresh) throw new RpcFailure("conflict", "The tool is offline.");
        return {
          catalogs: [{ harness: "pi", commands: [{ name: "check", description: "Check work" }] }],
        };
      },
    },
  });
}

afterEach(() => vi.restoreAllMocks());

it("offers personal skills, folder presets and commands without a company", async () => {
  const { calls, emitInstall } = await workspace();
  await screen.findByText("Review notes");
  expect(screen.queryByText("Company & Teams")).toBeNull();
  expect(screen.getByRole("link", { name: "Skills" })).toHaveAttribute("href", "/skills");
  fireEvent.click(screen.getByText("Import / Link folder"));
  fireEvent.click(await screen.findByText("~/.gemini/config/skills"));
  expect(screen.getByLabelText("Local folder path")).toHaveValue(
    "/home/test/.gemini/config/skills",
  );
  expect(calls.some((c) => c.method === "skills.list")).toBe(false);
  fireEvent.click(screen.getByText("New skill"));
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Local review" } });
  fireEvent.click(screen.getByText("Create skill"));
  await waitFor(() =>
    expect(calls.find((c) => c.method === "personal_skills.save")?.params).toMatchObject({
      path: "skills/local-review.md",
    }),
  );
  fireEvent.click(screen.getByText("Slash commands"));
  await screen.findByText("/cost");
  await screen.findByText("/check");
  fireEvent.click(screen.getByText("Refresh"));
  await waitFor(() =>
    expect(calls.some((c) => c.method === "harness.commands" && c.params.refresh)).toBe(true),
  );
  const before = calls.length;
  await emitInstall("harness.commands_updated", { harness: "pi" });
  await emitInstall("personal_skills.changed", {});
  await waitFor(() =>
    expect(calls.slice(before).map((c) => c.method)).toEqual(
      expect.arrayContaining(["slash.catalog", "harness.commands", "personal_skills.list"]),
    ),
  );
});

it("keeps personal and company paths separate and filters by scope", async () => {
  await workspace("/skills", true);
  expect((await screen.findByText("Company notes")).closest("a")?.href).not.toContain(
    "scope=personal",
  );
  expect((await screen.findByText("Review notes")).closest("a")?.href).toContain("scope=personal");
  fireEvent.click(screen.getByText("Company & Teams"));
  await waitFor(() => expect(screen.queryByText("Review notes")).toBeNull());
  fireEvent.click(screen.getByRole("button", { name: "Personal" }));
  await screen.findByText("Review notes");
  expect(screen.queryByText("Company notes")).toBeNull();
  fireEvent.click(screen.getByText("Linked"));
  await waitFor(() => expect(screen.queryByText("Review notes")).toBeNull());
});

it("previews and saves slash metadata without losing named arguments", async () => {
  const { calls } = await workspace("/skills/skills%2Freview.md?scope=personal", true);
  fireEvent.change(await screen.findByLabelText("Slash alias"), { target: { value: "thinking" } });
  expect(screen.getByText(/is reserved/)).toBeVisible();
  fireEvent.change(screen.getByLabelText("Argument hint"), { target: { value: "topic" } });
  fireEvent.click(screen.getByLabelText("Tasks"));
  fireEvent.click(screen.getByLabelText("Show in / menu"));
  fireEvent.click(screen.getByText("Preview /thinking"));
  fireEvent.change(screen.getByLabelText("Sample arguments"), {
    target: { value: "budget today" },
  });
  expect(screen.getByText("budget and budget with budget today")).toBeVisible();
  fireEvent.click(screen.getByText("Save"));
  await waitFor(() =>
    expect(calls.find((c) => c.method === "personal_skills.save")?.params).toMatchObject({
      base_revision: "rev",
      frontmatter: {
        slash: "thinking",
        user_invocable: false,
        argument_hint: "topic",
        surfaces: ["tasks"],
        arguments: [{ name: "topic" }],
      },
    }),
  );
});

it("substitutes once with boundaries, quoted arguments and defaults", () => {
  expect(
    previewSkill("$1/$2/$6 $12 {{name}}", '"long term" $1', [{ name: "name", required: true }]),
  ).toBe("long term/$1/ $12 long term");
  expect(previewSkill("{{name}}", "", [{ name: "name", required: false, default: "$1" }])).toBe(
    "$1",
  );
  expect(previewSkill("Read {{unknown}}", "hello")).toBe(
    "Read {{unknown}}\n\n## User request\n\nhello",
  );
});

it.each(["hosted", "isRemote"])(
  "disallows local folder and refresh operations when %s",
  async (flag) => {
    const original = provider.useApi;
    vi.spyOn(provider, "useApi").mockImplementation(() => ({ ...original(), [flag]: true }));
    const { calls } = await workspace();
    await screen.findByText("Review notes");
    expect(screen.queryByText("Import / Link folder")).toBeNull();
    fireEvent.click(screen.getByText("Slash commands"));
    await screen.findByText("/check");
    expect(screen.queryByText("Refresh")).toBeNull();
    expect(
      calls.some((c) => c.params.refresh || /scan|sources.add|fs.list_dirs/.test(c.method)),
    ).toBe(false);
  },
);

it("preserves search and tab focus but clears folder state on a scope change", async () => {
  const user = userEvent.setup();
  await workspace("/skills", true);
  await screen.findByText("Company notes");
  const search = screen.getByLabelText("Filter skills");
  await user.type(search, "notes");
  await user.click(screen.getByText("Import / Link folder"));
  fireEvent.change(screen.getByLabelText("Local folder path"), {
    target: { value: "/from/company" },
  });
  const personal = screen.getByRole("button", { name: "Personal" });
  personal.focus();
  await user.keyboard("{Enter}");
  expect(personal).toHaveFocus();
  expect(personal).toHaveAttribute("aria-pressed", "true");
  expect(search).toHaveValue("notes");
  expect(screen.queryByLabelText("Local folder path")).toBeNull();
  await user.click(screen.getByText("Import / Link folder"));
  expect(screen.getByLabelText("Local folder path")).toHaveValue("");
});

it("allows personal creation and folder presets from All with a company", async () => {
  const { calls } = await workspace("/skills", true);
  await screen.findByText("Company notes");
  fireEvent.click(screen.getByText("New skill"));
  fireEvent.change(screen.getByLabelText("Skill scope"), { target: { value: "personal" } });
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "My draft" } });
  fireEvent.click(screen.getByText("Create skill"));
  await screen.findByText("Created skills/my-draft.md.");
  expect(calls.find((c) => c.method === "personal_skills.save")?.params.path).toBe(
    "skills/my-draft.md",
  );
  expect(calls.some((c) => c.method === "skills.save")).toBe(false);
  fireEvent.click(screen.getByText("Import / Link folder"));
  fireEvent.change(screen.getByLabelText("Folder scope"), { target: { value: "personal" } });
  expect(await screen.findByText("~/.agents/skills")).toBeVisible();
});

it.each([true, false])(
  "lists one Skills search result and breadcrumb with company=%s",
  async (company) => {
    await workspace("/skills", company);
    await screen.findByText("Review notes");
    expect(document.querySelector(".workspace-where")).toHaveTextContent("Skills");
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const dialog = await screen.findByRole("dialog", { name: "Search workspace" });
    const link = within(dialog).getByRole("link", { name: "Skills" });
    expect(link).toHaveAttribute("href", "/skills");
  },
);

it("marks the current Skills item in the mobile menu", async () => {
  await workspace();
  await screen.findByText("Review notes");
  const nav = screen.getByRole("navigation", { name: "Primary navigation" });
  await userEvent.setup().click(within(nav).getByRole("button", { name: "More" }));
  const skills = await screen.findByRole("menuitem", { name: "Skills" });
  expect(skills).toHaveAttribute("aria-current", "page");
  expect(skills).toHaveAttribute("data-current", "true");
});

it("hides empty command groups and explains refresh failures", async () => {
  await workspace("/skills?scope=commands", false, true);
  await screen.findByText("/check");
  fireEvent.change(screen.getByLabelText("Filter skills"), { target: { value: "cost" } });
  expect(screen.queryByText("Tool commands")).toBeNull();
  expect(screen.getByText("Model & session")).toBeVisible();
  fireEvent.click(screen.getByText("Refresh"));
  await screen.findByText("The tool is offline.");
});
