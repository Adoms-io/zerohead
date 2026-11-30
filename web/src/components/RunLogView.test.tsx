import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { ApiProvider } from "../api/provider";
import type { Agent, Run, RunLogEntry } from "../api/types";
import { ZeroheadClient } from "../api/ws";
import { RunDetailPage } from "../pages/RunDetailPage";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { DEFAULT_VISIBLE_LOG_ENTRIES, RunLogView } from "./RunLogView";

const RUNNING_RUN: Run = {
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

const ADA: Agent = {
  id: "agent-1",
  name: "Ada",
  title: "Engineer",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 1,
  updated_at: 1,
};

describe("RunDetailPage live log", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  function setupConnectedClient() {
    window.localStorage.setItem("zerohead.device_token", "tok-1");
    window.localStorage.setItem("zerohead.active_company_id", "comp-1");

    const sockets: FakeWebSocket[] = [];
    const client = new ZeroheadClient({
      createSocket: () => {
        const ws = new FakeWebSocket();
        sockets.push(ws);
        return ws;
      },
    });
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
    });
    return { client, queryClient, sockets };
  }

  it("loads stored log even after early run.event frames, merges in-flight & live events in order without duplicates, and cancels running runs (I1 & I7 regression)", async () => {
    const user = userEvent.setup();
    const { client, queryClient, sockets } = setupConnectedClient();

    let pendingLogRequestId: string | null = null;
    const cancelRequests: Array<Record<string, unknown> | undefined> = [];

    const renderView = render(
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

    const ws = sockets[0]!;
    ws.onSend = (frame) => {
      if (frame.method === "auth.login") {
        ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
      } else if (frame.method === "events.subscribe") {
        ws.replyOk(frame.id, {});
      } else if (frame.method === "runs.get") {
        ws.replyOk(frame.id, { run: RUNNING_RUN });
      } else if (frame.method === "agents.get") {
        ws.replyOk(frame.id, { agent: ADA });
      } else if (frame.method === "runs.log") {
        // Hold runs.log response so we can test in-flight live run.event merging
        pendingLogRequestId = frame.id;
      } else if (frame.method === "runs.cancel") {
        cancelRequests.push(frame.params);
        ws.replyOk(frame.id, {});
      }
    };

    // Unmount RunDetailPage first? Even better: deliver an early run.event BEFORE auth completes
    // (when runLog cache is still empty and runs.log hasn't been fetched yet).
    await act(async () => {
      ws.triggerOpen();
      // Early run.event arrives before runs.log runs
      ws.triggerMessage({
        company_id: "comp-1",
        seq: 1,
        event: "run.event",
        data: {
          run_id: "run-1",
          entry: { seq: 2, at: 10_010, event: { type: "text", text: "Checking the repository." } },
        },
      });
    });

    // Wait for runs.log to be requested despite the early run.event!
    await waitFor(() => {
      expect(pendingLogRequestId).not.toBeNull();
    });

    // While runs.log is still in flight, seq 3 arrives over the WebSocket
    await act(async () => {
      ws.triggerMessage({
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

      // Now stored log returns seq 1 and seq 2 (overlapping with early seq 2)
      const storedEntries: RunLogEntry[] = [
        { seq: 1, at: 10_001, event: { type: "started", pid: 777 } },
        { seq: 2, at: 10_010, event: { type: "text", text: "Checking the repository." } },
      ];
      ws.replyOk(pendingLogRequestId!, { entries: storedEntries });
    });

    await waitFor(() => {
      expect(screen.getByText(/Process started \(pid 777\)/)).toBeInTheDocument();
      expect(screen.getByText("Checking the repository.")).toBeInTheDocument();
      expect(screen.getByText("task_comment")).toBeInTheDocument();
    });
    expect(screen.getByText("Streaming live…")).toBeInTheDocument();

    // Cancel button is available while running
    const cancelBtn = screen.getByRole("button", { name: "Cancel run" });
    await user.click(cancelBtn);
    expect(cancelRequests).toEqual([{ company_id: "comp-1", run_id: "run-1" }]);

    // Deliver a duplicate seq 3, plus seq 4, 5, 6 and run.finished through the socket
    await act(async () => {
      ws.triggerMessage({
        company_id: "comp-1",
        seq: 3,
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
      ws.triggerMessage({
        company_id: "comp-1",
        seq: 4,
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
      ws.triggerMessage({
        company_id: "comp-1",
        seq: 5,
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
      ws.triggerMessage({
        company_id: "comp-1",
        seq: 6,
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
      ws.triggerMessage({
        company_id: "comp-1",
        seq: 7,
        event: "run.finished",
        data: {
          run: {
            ...RUNNING_RUN,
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
      expect(screen.getByText(/Run finished: succeeded \(exit 0\)/)).toBeInTheDocument();
    });

    // Verify exact order and absence of duplicates inside role="log"
    const logContainer = screen.getByRole("log", { name: "Run live log" });
    const text = logContainer.textContent ?? "";
    const idxStarted = text.indexOf("Process started (pid 777)");
    const idxText = text.indexOf("Checking the repository.");
    const idxCall = text.indexOf("Posting update");
    const idxResult = text.indexOf("Comment added.");
    const idxUsage = text.indexOf("Usage:");
    const idxFinished = text.indexOf("Run finished: succeeded");

    expect(idxStarted).toBeGreaterThanOrEqual(0);
    expect(idxText).toBeGreaterThan(idxStarted);
    expect(idxCall).toBeGreaterThan(idxText);
    expect(idxResult).toBeGreaterThan(idxCall);
    expect(idxUsage).toBeGreaterThan(idxResult);
    expect(idxFinished).toBeGreaterThan(idxUsage);

    // No duplicate entries: 6 events total
    expect(screen.getByText("6 events")).toBeInTheDocument();
    expect(screen.getAllByText("Posting update")).toHaveLength(1);
    expect(screen.getAllByText("Checking the repository.")).toHaveLength(1);
    expect(screen.queryByRole("button", { name: "Cancel run" })).not.toBeInTheDocument();

    renderView.unmount();
  });

  it("hides Cancel button for queued runs while keeping the streaming indicator (M1 regression)", async () => {
    const { client, queryClient, sockets } = setupConnectedClient();

    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={["/runs/run-queued"]}>
            <Routes>
              <Route path="/runs/:runId" element={<RunDetailPage />} />
            </Routes>
          </MemoryRouter>
        </ApiProvider>
      </QueryClientProvider>,
    );

    const ws = sockets[0]!;
    ws.onSend = (frame) => {
      if (frame.method === "auth.login") {
        ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
      } else if (frame.method === "events.subscribe") {
        ws.replyOk(frame.id, {});
      } else if (frame.method === "runs.get") {
        ws.replyOk(frame.id, {
          run: { ...RUNNING_RUN, id: "run-queued", status: "queued", started_at: null },
        });
      } else if (frame.method === "agents.get") {
        ws.replyOk(frame.id, { agent: ADA });
      } else if (frame.method === "runs.log") {
        ws.replyOk(frame.id, { entries: [] });
      }
    };

    await act(async () => {
      ws.triggerOpen();
    });

    await waitFor(() => {
      expect(screen.getByText("Queued")).toBeInTheDocument();
    });
    expect(screen.getByText("Waiting for agent output…")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Cancel run" })).not.toBeInTheDocument();
  });

  it("renders a clear error state when a run is not found (I7)", async () => {
    const { client, queryClient, sockets } = setupConnectedClient();

    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={["/runs/missing-run"]}>
            <Routes>
              <Route path="/runs/:runId" element={<RunDetailPage />} />
            </Routes>
          </MemoryRouter>
        </ApiProvider>
      </QueryClientProvider>,
    );

    const ws = sockets[0]!;
    ws.onSend = (frame) => {
      if (frame.method === "auth.login") {
        ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
      } else if (frame.method === "events.subscribe") {
        ws.replyOk(frame.id, {});
      } else if (frame.method === "runs.get") {
        ws.replyError(frame.id, "not_found", "run missing-run not found");
      } else if (frame.method === "runs.log") {
        ws.replyError(frame.id, "not_found", "run missing-run not found");
      }
    };

    await act(async () => {
      ws.triggerOpen();
    });

    await waitFor(() => {
      expect(screen.getByText("Could not load run")).toBeInTheDocument();
      expect(screen.getByText("run missing-run not found")).toBeInTheDocument();
    });
  });

  it("bounds rendered DOM rows for large logs and lets the user expand or collapse earlier entries (M7)", async () => {
    const user = userEvent.setup();
    const total = DEFAULT_VISIBLE_LOG_ENTRIES + 150;
    const entries: RunLogEntry[] = Array.from({ length: total }, (_, idx) => ({
      seq: idx + 1,
      at: 10_000 + idx,
      event: { type: "text", text: `Log message #${idx + 1}` },
    }));

    const { rerender } = render(<RunLogView entries={entries} isRunning={true} />);
    const log = within(screen.getByRole("log", { name: "Run live log" }));

    // Only the latest DEFAULT_VISIBLE_LOG_ENTRIES rows are mounted initially
    expect(
      log.getByText(`Showing latest ${DEFAULT_VISIBLE_LOG_ENTRIES} of ${total} events`),
    ).toBeInTheDocument();
    expect(log.queryByText("Log message #1")).not.toBeInTheDocument();
    expect(log.queryByText("Log message #150")).not.toBeInTheDocument();
    expect(log.getByText("Log message #151")).toBeInTheDocument();
    expect(log.getByText(`Log message #${total}`)).toBeInTheDocument();

    // Streaming another entry slides the bounded window forward without growing DOM row count
    const streamed: RunLogEntry[] = [
      ...entries,
      { seq: total + 1, at: 20_000, event: { type: "text", text: `Log message #${total + 1}` } },
    ];
    rerender(<RunLogView entries={streamed} isRunning={true} />);
    expect(log.queryByText("Log message #151")).not.toBeInTheDocument();
    expect(log.getByText("Log message #152")).toBeInTheDocument();
    expect(log.getByText(`Log message #${total + 1}`)).toBeInTheDocument();

    // User can reveal earlier entries on demand and collapse back to the bounded tail
    await user.click(log.getByRole("button", { name: "Show 151 earlier" }));
    expect(log.getByText("Log message #1")).toBeInTheDocument();
    expect(log.getByText(`Log message #${total + 1}`)).toBeInTheDocument();

    await user.click(
      log.getByRole("button", { name: `Show latest ${DEFAULT_VISIBLE_LOG_ENTRIES}` }),
    );
    expect(log.queryByText("Log message #1")).not.toBeInTheDocument();
    expect(log.getByText(`Log message #${total + 1}`)).toBeInTheDocument();
  });
});
