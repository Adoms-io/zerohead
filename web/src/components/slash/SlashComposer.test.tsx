import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { expect, it, vi } from "vitest";
import { COMPANY, renderInShell } from "../../test/harness";
import { SlashComposer } from "./SlashComposer";
import { useSlashActions } from "./useSlashActions";

function Field({ send, model }: { send: (value: string) => void; model: string }) {
  const [value, setValue] = useState("");
  const actions = useSlashActions({ surface: "tasks", company_id: COMPANY.id, task_id: "task-1" });
  async function submit(text: string) {
    if (!(await actions.resolve(text))) send(text);
  }
  return (
    <>
      {actions.feedback}
      <SlashComposer
        context={{ surface: "chat", adapter: "pi" }}
        model={model}
        aria-label="Write"
        value={value}
        onValueChange={setValue}
        onRun={submit}
        onKeyDown={(e) => {
          if (e.key === "Enter") void submit(value);
        }}
      />
    </>
  );
}

const entries = ["report", "read", "model", "effort", "company", "harness", "cost", "test"].map(
  (name, i) => ({
    name,
    qualified_name: i === 1 ? "company:read" : name,
    requires_qualification: i === 1,
    kind: i < 2 ? "skill" : i === 7 ? "harness_command" : "model_command",
    harness: i === 7 ? "pi" : undefined,
    description: "",
    label: name,
    runs_without_args: i !== 1,
    connector_statuses: [],
    picker: i >= 2 && i <= 5 ? name : undefined,
  }),
);

async function setup(model = "fast") {
  const send = vi.fn();
  const result = await renderInShell({
    entry: "/compose",
    serverApiLevel: 56,
    routes: [{ path: "compose", element: <Field send={send} model={model} /> }],
    handlers: {
      "companies.list": () => ({ companies: [COMPANY] }),
      "harness.list": () => ({
        harnesses: [
          { harness: "pi", label: "Tool", state: "connected", install: { run: null } },
          { harness: "other", label: "Missing", state: "missing", install: { run: null } },
        ],
      }),
      "harness.models": () => ({
        catalogs: [
          {
            harness: "pi",
            models: [{ id: "fast", label: "Fast", effort_levels: ["low", "high"] }],
          },
        ],
      }),
      "openrouter.models": () => ({
        models: [{ id: "provider/remote", label: "Remote", effort_levels: ["medium"] }],
      }),
      "slash.catalog": () => ({ entries }),
      "slash.execute": (p) => ({
        outcome:
          p.input === "/model fast"
            ? p.confirm_agent_update
              ? { kind: "control_notice", notice: "Changed" }
              : { kind: "confirm_required", summary: "Change default?", action_payload: p }
            : { kind: "dispatch_ready" },
      }),
    },
  });
  const input = screen.getByLabelText("Write");
  const change = (value: string) => fireEvent.change(input, { target: { value } });
  const press = (key: string, ctrlKey = false) => fireEvent.keyDown(input, { key, ctrlKey });
  return { ...result, input, change, press, send };
}

it("navigates grouped cached options, completes qualified names and leaves paths alone", async () => {
  const { input, press, send, calls, change } = await setup();
  fireEvent.click(screen.getByLabelText("Show slash commands"));
  const menu = await screen.findByRole("listbox");
  expect(input).toHaveRole("combobox");
  expect(input).toHaveAttribute("aria-haspopup", "listbox");
  expect(input).toHaveAttribute("aria-expanded", "true");
  expect(input).toHaveAttribute("aria-controls", menu.id);
  for (const name of ["Skills", "Model & session", "pi commands"]) {
    const group = within(menu).getByRole("group", { name });
    expect(within(group).getAllByRole("option").length).toBeGreaterThan(0);
  }
  expect(within(menu).getByText("pi commands")).toBeVisible();
  const selected = () => within(menu).getByRole("option", { selected: true });
  press("ArrowUp");
  expect(selected()).toHaveTextContent("/test");
  expect(input).toHaveAttribute("aria-activedescendant", selected().id);
  press("ArrowDown");
  expect(selected()).toHaveTextContent("/report");
  press("n", true);
  expect(selected()).toHaveTextContent("/company:read");
  press("p", true);
  expect(selected()).toHaveTextContent("/report");
  press("ArrowDown");
  press("Tab");
  expect(input).toHaveValue("/company:read ");
  change("/rea");
  press("Enter");
  expect(input).toHaveValue("/company:read ");
  change("/r");
  press("Escape");
  expect(input).toHaveValue("/r");
  expect(input).toHaveAttribute("aria-expanded", "false");
  expect(input).not.toHaveAttribute("aria-activedescendant");
  expect(screen.queryByRole("listbox")).toBeNull();
  change("/usr/local/bin/foo");
  press("Enter");
  await waitFor(() => expect(send).toHaveBeenCalledWith("/usr/local/bin/foo"));
  expect(calls.filter((c) => c.method === "slash.catalog")).toHaveLength(1);
  expect(calls.some((c) => c.method === "slash.execute")).toBe(false);
  change("/rep");
  press("Enter");
  await waitFor(() => expect(send).toHaveBeenCalledWith("/report"));
});

it.each([
  ["model", "rem", "provider/remote"],
  ["model", "fa", "fast"],
  ["company", "ind", "off"],
  ["company", "ac", "Acme"],
  ["effort", "hi", "high"],
  ["harness", "to", "pi"],
])("picks /%s %s from the catalog", async (picker, filter, expected) => {
  const { input, press, change } = await setup();
  change("/" + picker);
  await screen.findByRole("listbox");
  press("Tab");
  expect(input).toHaveValue("/" + picker + " ");
  change("/" + picker + " " + filter);
  await screen.findByRole("listbox", { name: "Choose " + picker });
  press("Enter");
  expect(input).toHaveValue("/" + picker + " " + expected);
  expect(screen.queryByRole("listbox")).toBeNull();
});

it("cancels or retries the exact action only on confirmation", async () => {
  const { calls, press, change, send } = await setup();
  change("/model fast");
  press("Escape");
  press("Enter");
  await screen.findByText("Change default?");
  fireEvent.click(screen.getByText("Cancel"));
  expect(screen.queryByText("Change default?")).toBeNull();
  press("Enter");
  fireEvent.click(await screen.findByText("Confirm"));
  await screen.findByText("Changed");
  const executions = calls.filter((c) => c.method === "slash.execute");
  expect(executions).toHaveLength(3);
  expect(executions[2]?.params).toEqual({ ...executions[1]?.params, confirm_agent_update: true });
  expect(send).not.toHaveBeenCalled();
});

it("warns before sending a scoped skill after an assignee switch", async () => {
  const { TaskDockComposer } = await import("../TaskDockComposer");
  const { ADA } = await import("../../test/harness");
  const create = vi.fn(
    async () =>
      ({ id: "task-2", number: 2, assignee_agent_id: ADA.id }) as import("../../api/types").Task,
  );
  function Dock() {
    const [draft, setDraft] = useState("");
    return (
      <TaskDockComposer
        inputId="dock"
        label="New task"
        placeholder="Write"
        draft={draft}
        onDraftChange={setDraft}
        slashEnabled
        companyId={COMPANY.id}
        agents={[ADA]}
        isPending={false}
        onCreateTask={create}
        onOpenDetails={() => {}}
      />
    );
  }
  await renderInShell({
    entry: "/dock",
    serverApiLevel: 56,
    routes: [{ path: "dock", element: <Dock /> }],
    handlers: {
      "companies.list": () => ({ companies: [COMPANY] }),
      "slash.catalog": (p) => ({
        entries: p.agent_id ? [{ ...entries[0], skill_path: "teams/one/skills/report.md" }] : [],
      }),
    },
  });
  const input = screen.getByLabelText("New task");
  fireEvent.change(input, { target: { value: "/report" } });
  await screen.findByRole("listbox");
  fireEvent.keyDown(input, { key: "Tab" });
  fireEvent.change(screen.getByLabelText("Assign task to"), { target: { value: "" } });
  expect(await screen.findByText(/cannot reach the selected skill/)).toBeVisible();
  const button = screen.getByRole("button", { name: "Send task" });
  expect(button).toBeDisabled();
  fireEvent.click(button);
  fireEvent.keyDown(input, { key: "Enter" });
  fireEvent.submit(button.closest("form")!);
  expect(create).not.toHaveBeenCalled();
  fireEvent.change(screen.getByLabelText("Assign task to"), { target: { value: ADA.id } });
  await waitFor(() => expect(screen.queryByText(/cannot reach the selected skill/)).toBeNull());
  expect(button).toBeEnabled();
  fireEvent.change(input, { target: { value: "/report revenue" } });
  fireEvent.keyDown(input, { key: "Enter", keyCode: 229 });
  expect(create).not.toHaveBeenCalled();
  fireEvent.keyDown(input, { key: "Enter" });
  await screen.findByText(/Task #2 given/);
  expect(create).toHaveBeenCalledWith(
    expect.objectContaining({ title: "/report revenue", assignee_agent_id: ADA.id }),
  );
});

it.each(["model", "effort", "harness", "company"])(
  "Enter opens the /%s picker like a click",
  async (picker) => {
    const { change, press, calls, input } = await setup();
    change("/" + picker);
    await screen.findByRole("listbox");
    press("Enter");
    expect(input).toHaveValue("/" + picker + " ");
    const name = "Choose " + picker;
    expect(await screen.findByRole("group", { name })).toBeVisible();
    change("/" + picker);
    fireEvent.click(within(screen.getByRole("listbox")).getByText("/" + picker));
    expect(screen.getByRole("listbox", { name })).toBeVisible();
    expect(calls.some((c) => c.method === "slash.execute")).toBe(false);
    change("/" + picker);
    press("Escape");
    press("Enter");
    await waitFor(() =>
      expect(calls.find((c) => c.method === "slash.execute")?.params.input).toBe("/" + picker),
    );
  },
);

it("uses the provider model's supported efforts for a prefixed model ID", async () => {
  const { change } = await setup("openrouter/provider/remote");
  change("/effort ");
  const picker = await screen.findByRole("listbox", { name: "Choose effort" });
  expect(within(picker).getByRole("option")).toHaveTextContent("medium");
});
