import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router";
import { describe, expect, it, vi } from "vitest";
import { applyEventToQueryCache, queryKeys } from "../api/events";
import { ApiProvider } from "../api/provider";
import type { Agent, Run, RunLogEntry } from "../api/types";
import { ZeroheadClient } from "../api/ws";
import { RunDetailPage } from "../pages/RunDetailPage";

describe("RunDetailPage live log", () => {
  it("renders initial log, streams live run.event entries, and allows cancelling while running", async () => {
    const user = userEvent.setup();
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const initialRun: Run = {
      id: "run-1",
      agent_id: "agent-1",
      task_id: null,
      status: "running",
      started_at: 10_000,
      finished_at: null,
      exit_code: null,
      error: null,
      session_id: "sess-1",
      result_text: null,
      input_tokens: null,
      output_tokens: null,
      cost_e7: null,
      created_at: 10_000,
      updated_at: 10_000,
    };

    const agent: Agent = {
      id: "agent-1",
      name: "Ada",
      title: "Engineer",
      reports_to: null,
      adapter: "claude_code",
      adapter_config: {},
      status: "active",
      heartbeat_interval_s: null,
      instructions: "",
      created_at: 1,
      updated_at: 1,
    };

    const initialEntries: RunLogEntry[] = [
      { seq: 1, at: 10_001, event: { type: "started", pid: 777 } },
    ];

    window.localStorage.setItem("zerohead.active_company_id", "comp-1");
    queryClient.setQueryData(queryKeys.run("comp-1", "run-1"), initialRun);
    queryClient.setQueryData(queryKeys.agent("comp-1", "agent-1"), agent);
    queryClient.setQueryData(queryKeys.runLog("comp-1", "run-1"), initialEntries);

    const client = new ZeroheadClient({
      createSocket: () => ({
        readyState: 1,
        onopen: null,
        onclose: null,
        onerror: null,
        onmessage: null,
        send: vi.fn(),
        close: vi.fn(),
      }),
    });
    const rpcSpy = vi.spyOn(client, "rpc").mockResolvedValue({} as never);

    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={["/runs/run-1"]}>
            <Routes>
              <Route path="/runs/:runId" element={<RunDetailPage />} />
            </Routes>
          </MemoryRouter>
        </ApiProvider>
      </QueryClientProvider>,
    );

    expect(screen.getByText(/Process started \(pid 777\)/)).toBeInTheDocument();
    expect(screen.getByText("Streaming live…")).toBeInTheDocument();

    // Cancel button is available while running
    const cancelBtn = screen.getByRole("button", { name: "Cancel run" });
    await user.click(cancelBtn);
    expect(rpcSpy).toHaveBeenCalledWith("runs.cancel", {
      company_id: "comp-1",
      run_id: "run-1",
    });

    // Stream text, tool_call, tool_result, usage, and finished events
    act(() => {
      applyEventToQueryCache(queryClient, {
        company_id: "comp-1",
        seq: 1,
        event: "run.event",
        data: {
          run_id: "run-1",
          entry: {
            seq: 2,
            at: 10_010,
            event: { type: "text", text: "Checking the repository." },
          },
        },
      });
      applyEventToQueryCache(queryClient, {
        company_id: "comp-1",
        seq: 2,
        event: "run.event",
        data: {
          run_id: "run-1",
          entry: {
            seq: 3,
            at: 10_020,
            event: {
              type: "tool_call",
              name: "mcp__zerohead__task_comment",
              summary: "Posting update",
            },
          },
        },
      });
      applyEventToQueryCache(queryClient, {
        company_id: "comp-1",
        seq: 3,
        event: "run.event",
        data: {
          run_id: "run-1",
          entry: {
            seq: 4,
            at: 10_030,
            event: {
              type: "tool_result",
              name: "mcp__zerohead__task_comment",
              ok: true,
              summary: "Comment added.",
            },
          },
        },
      });
      applyEventToQueryCache(queryClient, {
        company_id: "comp-1",
        seq: 4,
        event: "run.event",
        data: {
          run_id: "run-1",
          entry: {
            seq: 5,
            at: 10_040,
            event: {
              type: "usage",
              input_tokens: 10,
              output_tokens: 5,
              cost_e7: 123_000,
            },
          },
        },
      });
      applyEventToQueryCache(queryClient, {
        company_id: "comp-1",
        seq: 5,
        event: "run.event",
        data: {
          run_id: "run-1",
          entry: {
            seq: 6,
            at: 10_050,
            event: {
              type: "finished",
              outcome: "succeeded",
              exit_code: 0,
              result_text: "Task completed.",
              error: null,
            },
          },
        },
      });
      applyEventToQueryCache(queryClient, {
        company_id: "comp-1",
        seq: 6,
        event: "run.finished",
        data: {
          run: {
            ...initialRun,
            status: "succeeded",
            finished_at: 10_050,
            exit_code: 0,
            result_text: "Task completed.",
            input_tokens: 10,
            output_tokens: 5,
            cost_e7: 123_000,
          },
        },
      });
    });

    await waitFor(() => {
      expect(screen.getByText("Checking the repository.")).toBeInTheDocument();
    });
    expect(screen.getByText("task_comment")).toBeInTheDocument();
    expect(screen.getByText("Comment added.")).toBeInTheDocument();
    expect(screen.getAllByText(/\$0\.01/).length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText(/Run finished: succeeded \(exit 0\)/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Cancel run" })).not.toBeInTheDocument();

    window.localStorage.clear();
  });
});
