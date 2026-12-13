import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { InboxItem, Routine } from "../api/types";
import { INBOX_API_LEVEL, SKILLS_API_LEVEL } from "../api/serverInfo";
import { ADA, renderInShell } from "../test/harness";
import { InboxPage } from "./InboxPage";
import { RoutineDetailPage } from "./RoutineDetailPage";

function inboxItem(overrides: Partial<InboxItem> = {}): InboxItem {
  return {
    id: "in-1",
    kind: "review",
    source: "agent",
    title: "Check launch post",
    body: "Ready to publish.",
    options: [],
    agent_id: ADA.id,
    task_id: "task-1",
    created_at: Date.now() - 60_000,
    updated_at: Date.now() - 60_000,
    ...overrides,
  };
}

const ROUTINE: Routine = {
  id: "r-1",
  title: "Daily briefing",
  instructions: "Summarize signups.",
  agent_id: ADA.id,
  schedule: { kind: "daily", at: "09:00" },
  time_zone: "UTC",
  paused: false,
  notify: "each_time",
  next_due_at: Date.now() + 3_600_000,
  created_at: 1,
  updated_at: 1,
};

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("Inbox screen and routine Tell me", () => {
  it("asks nothing of a computer below INBOX_API_LEVEL", async () => {
    const calls: string[] = [];
    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: INBOX_API_LEVEL - 1,
      handlers: {
        "inbox.list": () => {
          calls.push("inbox.list");
          return { items: [], unread_count: 0, needs_count: 0 };
        },
      },
    });
    expect(await screen.findByText(/Update zerohead on this computer/i)).toBeInTheDocument();
    expect(calls).toEqual([]);
  });

  it("splits Needs you, To read, and Earlier, answers decisions, and marks all read", async () => {
    const user = userEvent.setup();
    const answered: Array<Record<string, unknown>> = [];
    let markedAll = false;
    let items: InboxItem[] = [
      inboxItem({
        id: "dec-1",
        kind: "decision",
        title: "Pricing tier",
        body: "Pick a starting price.",
        options: ["$29", "$49"],
      }),
      inboxItem({
        id: "rev-1",
        kind: "routine_result",
        source: "system",
        title: "Daily briefing",
        body: "3 new signups, 1 refund",
      }),
      inboxItem({
        id: "old-1",
        kind: "note",
        title: "Earlier note",
        read_at: Date.now() - 1000,
        done_at: Date.now() - 1000,
      }),
    ];

    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: SKILLS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "inbox.list": () => ({
          items,
          unread_count: items.filter((i) => i.read_at == null && i.done_at == null).length,
          needs_count: items.filter(
            (i) => i.done_at == null && (i.kind === "decision" || i.kind === "question"),
          ).length,
        }),
        "inbox.answer": (params) => {
          answered.push(params);
          items = items.map((i) =>
            i.id === params.item_id ? { ...i, read_at: Date.now(), done_at: Date.now() } : i,
          );
          return { item: items.find((i) => i.id === params.item_id) };
        },
        "inbox.mark_all_read": () => {
          markedAll = true;
          items = items.map((i) => ({ ...i, read_at: Date.now(), done_at: Date.now() }));
          return { marked: 1 };
        },
      },
    });

    const needsList = await screen.findByTestId("inbox-needs-list");
    expect(within(needsList).getByText("Pricing tier")).toBeInTheDocument();

    const toReadList = screen.getByTestId("inbox-toread-list");
    expect(within(toReadList).getByText("Daily briefing")).toBeInTheDocument();

    const earlier = screen.getByTestId("inbox-earlier");
    expect(within(earlier).getByText(/Earlier \(1\)/)).toBeInTheDocument();

    // Press decision option button -> calls inbox.answer with choice "$49"
    await user.click(within(needsList).getByRole("button", { name: "$49" }));
    await waitFor(() => {
      expect(answered).toHaveLength(1);
      expect(answered[0]).toMatchObject({ item_id: "dec-1", choice: "$49" });
    });

    // Press Mark all read
    await user.click(screen.getByRole("button", { name: "Mark all read" }));
    await waitFor(() => expect(markedAll).toBe(true));
  });

  it("strips internal UUIDs and collapses long verbose items behind Details", async () => {
    const user = userEvent.setup();
    const uuid = "01a26593-a2bb-76c1-a163-b9a4dd632a28";
    const teamUuid = "01a25e26-15df-73c0-8dac-3032b140c834";
    const adaWithUuid = { ...ADA, id: uuid };
    const verboseBody = [
      `**Updated ${ADA.name} (\`${uuid}\`) in Staff (\`${teamUuid}\`).**`,
      "",
      "### Details",
      `- Assigned directly to \`${uuid}\`.`,
      "",
      "```diff",
      "diff --git a/README.md b/README.md",
      "+Full patch line",
      "```",
    ].join("\n");

    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: SKILLS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [adaWithUuid] }),
        "inbox.list": () => ({
          items: [
            inboxItem({
              id: "rev-long",
              kind: "in_review",
              source: "system",
              agent_id: uuid,
              title: `Review for ${ADA.name} (${uuid})`,
              body: verboseBody,
            }),
          ],
          unread_count: 1,
          needs_count: 0,
        }),
      },
    });

    const list = await screen.findByTestId("inbox-toread-list");
    expect(within(list).getByText(`Review for ${ADA.name}`)).toBeInTheDocument();
    expect(within(list).getByText(`Updated ${ADA.name} in Staff.`)).toBeInTheDocument();
    expect(list.textContent).not.toContain(uuid);
    expect(list.textContent).not.toContain(teamUuid);
    expect(list.textContent).not.toContain("Full patch line");

    await user.click(within(list).getByRole("button", { name: "Details" }));
    expect(within(list).getByText(/Full patch line/)).toBeInTheDocument();
    expect(within(list).getByText(`Assigned directly to ${ADA.name}.`)).toBeInTheDocument();
    expect(list.textContent).not.toContain(uuid);

    await user.click(within(list).getByRole("button", { name: "Hide details" }));
    expect(list.textContent).not.toContain("Full patch line");
  });

  it("tucks RunFeedbackBar and duplicate body inside Details on To read and Needs you cards", async () => {
    const user = userEvent.setup();

    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: SKILLS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "skills.run_context": () => ({ used: [], recent_feedback: [] }),
        "inbox.list": () => ({
          items: [
            inboxItem({
              id: "dup-run",
              kind: "in_review",
              source: "system",
              run_id: "run-1",
              title: "Launch checklist",
              body: "Launch checklist",
            }),
            inboxItem({
              id: "short-run",
              kind: "note",
              source: "agent",
              run_id: "run-2",
              title: "DNS updated",
              body: "Propagation finished cleanly.",
            }),
            inboxItem({
              id: "needs-dec",
              kind: "decision",
              source: "agent",
              run_id: "run-3",
              title: "Pick a tier",
              body: "Starter or Pro?",
              options: ["Starter", "Pro"],
            }),
          ],
          unread_count: 3,
          needs_count: 1,
        }),
      },
    });

    const toRead = await screen.findByTestId("inbox-toread-list");
    const needs = await screen.findByTestId("inbox-needs-list");

    // Collapsed cards never render RunFeedbackBar inline.
    expect(within(toRead).queryByTestId("run-feedback-bar")).toBeNull();
    expect(within(needs).queryByTestId("run-feedback-bar")).toBeNull();

    // Duplicate body is omitted when it repeats the title.
    expect(within(toRead).getAllByText("Launch checklist")).toHaveLength(1);

    // Inline decision buttons stay visible without expanding.
    expect(within(needs).getByRole("button", { name: "Starter" })).toBeInTheDocument();
    expect(within(needs).getByRole("button", { name: "Pro" })).toBeInTheDocument();

    // Even a short item with a run_id exposes Details to access RunFeedbackBar.
    const detailButtons = within(toRead).getAllByRole("button", { name: "Details" });
    expect(detailButtons).toHaveLength(2);
    await user.click(detailButtons[0]!);
    expect(await within(toRead).findByTestId("run-feedback-bar")).toBeInTheDocument();
    expect(within(toRead).getByRole("button", { name: "Thumbs up" })).toBeInTheDocument();

    await user.click(within(toRead).getByRole("button", { name: "Hide details" }));
    expect(within(toRead).queryByTestId("run-feedback-bar")).toBeNull();
  });

  it("cleans UUIDs from displayed decision option buttons while submitting the raw choice", async () => {
    const user = userEvent.setup();
    const uuid = "01a26593-a2bb-76c1-a163-b9a4dd632a28";
    const rawOption = `Assign ${ADA.name} (${uuid})`;
    const adaWithUuid = { ...ADA, id: uuid };
    const answered: Array<Record<string, unknown>> = [];

    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: SKILLS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [adaWithUuid] }),
        "inbox.list": () => ({
          items: [
            inboxItem({
              id: "dec-uuid",
              kind: "decision",
              title: "Who should take this?",
              body: "Pick an owner.",
              options: [rawOption, "Skip"],
            }),
          ],
          unread_count: 1,
          needs_count: 1,
        }),
        "inbox.answer": (params) => {
          answered.push(params);
          return { item: inboxItem({ id: "dec-uuid", done_at: Date.now() }) };
        },
      },
    });

    const needsList = await screen.findByTestId("inbox-needs-list");
    expect(needsList.textContent).not.toContain(uuid);
    await user.click(within(needsList).getByRole("button", { name: `Assign ${ADA.name}` }));
    await waitFor(() => {
      expect(answered).toHaveLength(1);
      expect(answered[0]).toMatchObject({ item_id: "dec-uuid", choice: rawOption });
    });
  });

  it("saves the routine Tell me setting in place", async () => {
    const user = userEvent.setup();
    let routine = { ...ROUTINE };
    const updates: Array<Record<string, unknown>> = [];

    await renderInShell({
      entry: "/routines/r-1",
      routes: [{ path: "routines/:routineId", element: <RoutineDetailPage /> }],
      serverApiLevel: INBOX_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "routines.list": () => ({ routines: [routine] }),
        "routines.update": (params) => {
          updates.push(params);
          routine = { ...routine, notify: (params.notify as Routine["notify"]) ?? routine.notify };
          return { routine };
        },
      },
    });

    const main = screen.getByRole("main");
    const lineBtn = await within(main).findByRole("button", { name: /^Tell me/ });
    expect(lineBtn).toHaveTextContent("Each time");
    await user.click(lineBtn);

    const select = within(main).getByRole("combobox", { name: "Tell me" });
    await user.selectOptions(select, "only_when_needed");
    await user.click(within(main).getByRole("button", { name: "Save" }));

    await waitFor(() => {
      expect(updates).toHaveLength(1);
      expect(updates[0]).toMatchObject({ routine_id: "r-1", notify: "only_when_needed" });
    });
  });

  it("expands on card click, keeps expanded panel interactive without collapsing, and respects aria-controls", async () => {
    const user = userEvent.setup();
    const marked: string[] = [];

    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: SKILLS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "skills.run_context": () => ({ used: [], recent_feedback: [] }),
        "inbox.mark_read": (params) => {
          marked.push(String(params.item_id));
          return { marked: 1 };
        },
        "inbox.list": () => ({
          items: [
            inboxItem({
              id: "expand-1",
              kind: "note",
              source: "agent",
              run_id: "run-10",
              title: "Release notes",
              body: "Check [PR #42](https://example.com/42) with **qa\\_bot**.",
            }),
          ],
          unread_count: 1,
          needs_count: 0,
        }),
      },
    });

    const list = await screen.findByTestId("inbox-toread-list");
    const card = list.querySelector("li.inbox-item")!;
    expect(card).toHaveAttribute("data-expandable", "true");
    expect(card).toHaveAttribute("data-has-details", "true");

    // Collapsed preview strips Markdown and backslash escapes cleanly.
    expect(within(list).getByText("Check PR #42 with qa_bot.")).toBeInTheDocument();
    expect(list.textContent).not.toContain("\\_");

    const detailsBtn = within(list).getByRole("button", { name: "Details" });
    expect(detailsBtn).toHaveAttribute("aria-expanded", "false");
    expect(detailsBtn).toHaveAttribute("aria-controls", "inbox-details-expand-1");

    // Clicking Mark read button does NOT expand the card.
    await user.click(within(list).getByRole("button", { name: "Mark read" }));
    expect(marked).toEqual(["expand-1"]);
    expect(within(list).queryByTestId("run-feedback-bar")).toBeNull();

    // Clicking the card title expands it.
    await user.click(within(list).getByText("Release notes"));
    expect(card).not.toHaveAttribute("data-expandable");
    const expandedPanel = document.getElementById("inbox-details-expand-1");
    expect(expandedPanel).not.toBeNull();
    expect(await within(list).findByTestId("run-feedback-bar")).toBeInTheDocument();

    // Clicking inside the expanded panel does NOT collapse the card.
    await user.click(expandedPanel!);
    expect(within(list).getByTestId("run-feedback-bar")).toBeInTheDocument();

    // Clicking Hide details collapses it.
    await user.click(within(list).getByRole("button", { name: "Hide details" }));
    expect(within(list).queryByTestId("run-feedback-bar")).toBeNull();
  });

  it("hides Details on older servers without skills support and supports inline skill_proposal Approve/Reject", async () => {
    const user = userEvent.setup();
    const approved: string[] = [];
    const rejected: string[] = [];

    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: INBOX_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "memory.approve": (params) => {
          approved.push(String(params.proposal_id));
          return { proposal: { id: params.proposal_id } };
        },
        "memory.reject": (params) => {
          rejected.push(String(params.proposal_id));
          return { proposal: { id: params.proposal_id } };
        },
        "inbox.list": () => ({
          items: [
            inboxItem({
              id: "old-srv-run",
              kind: "note",
              source: "system",
              run_id: "run-99",
              title: "Launch checklist",
              body: "Launch checklist",
            }),
            inboxItem({
              id: "prop-1",
              kind: "skill_proposal",
              source: "system",
              proposal_id: "p-1",
              title: "Update skills/deploy.md",
              body: "Add rollback note.",
            }),
            inboxItem({
              id: "prop-2",
              kind: "skill_proposal",
              source: "system",
              proposal_id: "p-2",
              title: "Update skills/test.md",
              body: "Add smoke test.",
            }),
          ],
          unread_count: 1,
          needs_count: 2,
        }),
      },
    });

    const toRead = await screen.findByTestId("inbox-toread-list");
    expect(within(toRead).queryByRole("button", { name: "Details" })).toBeNull();

    const needs = await screen.findByTestId("inbox-needs-list");
    const approveButtons = within(needs).getAllByRole("button", { name: "Approve" });
    const rejectButtons = within(needs).getAllByRole("button", { name: "Reject" });
    await user.click(approveButtons[0]!);
    await user.click(rejectButtons[1]!);

    await waitFor(() => {
      expect(approved).toEqual(["p-1"]);
      expect(rejected).toEqual(["p-2"]);
    });

    // At most one main button on screen even with multiple skill proposals.
    expect(document.querySelectorAll(".btn-main")).toHaveLength(1);
  });

  it("renders flat cards only for Needs you, rows for To read/Earlier, and never tags non-questions as Question", async () => {
    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: SKILLS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "inbox.list": () => ({
          items: [
            inboxItem({
              id: "dec-1",
              kind: "decision",
              title: "Launch tier",
              body: "Pick one.",
              options: ["Starter", "Pro"],
            }),
            inboxItem({
              id: "rev-1",
              kind: "review",
              title: "Check release draft",
              body: "Ready to check.",
            }),
            inboxItem({
              id: "note-1",
              kind: "note",
              source: "system",
              title: "Webhook deploy",
              body: "Blocked on upstream 503.",
            }),
            inboxItem({
              id: "old-1",
              kind: "in_review",
              source: "system",
              title: "Past PR",
              body: "Merged.",
              read_at: Date.now() - 1000,
              done_at: Date.now() - 1000,
            }),
          ],
          unread_count: 3,
          needs_count: 1,
        }),
      },
    });

    const needsList = await screen.findByTestId("inbox-needs-list");
    const toReadList = screen.getByTestId("inbox-toread-list");
    const earlier = screen.getByTestId("inbox-earlier");

    expect(needsList).toHaveAttribute("data-kind", "needs");
    expect(toReadList).toHaveAttribute("data-kind", "rows");
    expect(earlier.querySelector("ul.inbox-list")).toHaveAttribute("data-kind", "rows");

    // No false "Question" label anywhere when no item has kind === "question".
    expect(screen.queryByText("Question")).toBeNull();
    expect(within(needsList).getByText("Decision")).toBeInTheDocument();
    expect(within(toReadList).getByText("Review")).toBeInTheDocument();
    expect(within(toReadList).getByText("Note")).toBeInTheDocument();
    expect(screen.getByText("1 needs you, 2 to read.")).toBeInTheDocument();
  });

  it("renders action_needed under Needs you with Action needed label and inline reply", async () => {
    const user = userEvent.setup();
    const answered: Array<Record<string, unknown>> = [];
    let items: InboxItem[] = [
      inboxItem({
        id: "act-1",
        kind: "action_needed",
        source: "system",
        title: "Start local Postgres",
        body: "Docker Postgres is stopped on port 5432.",
      }),
    ];

    await renderInShell({
      entry: "/inbox",
      routes: [{ path: "inbox", element: <InboxPage /> }],
      serverApiLevel: SKILLS_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "inbox.list": () => ({
          items,
          unread_count: items.filter((i) => i.read_at == null && i.done_at == null).length,
          needs_count: items.filter((i) => i.done_at == null && i.kind === "action_needed").length,
        }),
        "inbox.answer": (params) => {
          answered.push(params);
          items = items.map((i) =>
            i.id === params.item_id ? { ...i, read_at: Date.now(), done_at: Date.now() } : i,
          );
          return { item: items[0] };
        },
      },
    });

    const needsList = await screen.findByTestId("inbox-needs-list");
    expect(within(needsList).getByText("Action needed")).toBeInTheDocument();
    expect(screen.queryByText("Question")).toBeNull();
    expect(within(needsList).getByText("Start local Postgres")).toBeInTheDocument();

    const input = within(needsList).getByRole("textbox", { name: "Reply to Start local Postgres" });
    await user.type(input, "Started Postgres on 5432.");
    await user.click(within(needsList).getByRole("button", { name: "Send" }));

    await waitFor(() => {
      expect(answered).toHaveLength(1);
      expect(answered[0]).toMatchObject({
        item_id: "act-1",
        body: "Started Postgres on 5432.",
      });
    });
  });
});
