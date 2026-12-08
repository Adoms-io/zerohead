import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { ApiProvider } from "../../api/provider";
import type { Agent, Run, RunLogEntry } from "../../api/types";
import { ZeroheadClient } from "../../api/ws";
import type { RawLine } from "../../lib/whatHappened";
import { RunDetailPage } from "../../pages/RunDetailPage";
import { FakeWebSocket, SAMPLE_DEVICE } from "../../test/fakeSocket";
import { RAW_LINES_SHOWN, RawLog } from "./RawLog";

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

describe("one run's raw log", () => {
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

  it("loads the stored log even after early run.event frames, merges in-flight and live events in order without duplicates, and stops a running run only after its confirmation", async () => {
    const user = userEvent.setup();
    const { client, queryClient, sockets } = setupConnectedClient();

    let pendingLogRequestId: string | null = null;
    const cancelRequests: Array<Record<string, unknown> | undefined> = [];

    const renderView = render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={["/runs/run-1?view=raw"]}>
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

    const log = await screen.findByRole("log", { name: "Raw log" });
    await waitFor(() => {
      expect(within(log).getByText("Checking the repository.")).toBeInTheDocument();
      expect(within(log).getByText("task_comment")).toBeInTheDocument();
    });
    // The process is not a line: it is under Technical details.
    expect(log).not.toHaveTextContent("777");
    expect(document.querySelector("details.tech")).toHaveTextContent("pid 777");
    // The call has no answer yet, in a run that is going.
    expect(log.querySelectorAll(".ev")[1]!.querySelector(".o")).toHaveTextContent(/^going, /);

    // Stop is there while it runs, and asks first: nothing is sent until the question is answered.
    await user.click(screen.getByRole("button", { name: "Stop" }));
    const dialog = await screen.findByRole("dialog", { name: "Stop Ada's run?" });
    expect(cancelRequests).toEqual([]);
    await user.click(within(dialog).getByRole("button", { name: "Stop the run" }));
    await waitFor(() => expect(cancelRequests).toEqual([{ company_id: "comp-1", run_id: "run-1" }]));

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
      expect(within(log).getByText("succeeded, exit 0")).toBeInTheDocument();
    });

    // Exact order and no duplicates: what it said, the call with its result on the same line,
    // and how the run ended. The usage is the run's own facts, not a line.
    const lines = Array.from(log.querySelectorAll<HTMLElement>(".ev"));
    expect(lines.map((line) => line.getAttribute("data-kind"))).toEqual(["says", "call", "end"]);
    expect(lines[0]).toHaveTextContent("Checking the repository.");
    expect(lines[1]).toHaveTextContent("Posting update");
    expect(lines[1]!.querySelector(".res")).toHaveTextContent("Comment added.");
    expect(lines[2]!.querySelector(".n")).toHaveTextContent("finished");
    expect(screen.getAllByText("Posting update")).toHaveLength(1);
    expect(screen.getByText("10 tokens in, 5 out")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument();

    renderView.unmount();
  });

  it("offers no Stop for a run that has not started, and says that it waits", async () => {
    const { client, queryClient, sockets } = setupConnectedClient();

    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={["/runs/run-queued?view=raw"]}>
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
      expect(screen.getByText("Ada is waiting to start.")).toBeInTheDocument();
    });
    expect(screen.getByText("Nothing in the log yet.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument();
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

  it("draws only the newest lines of a long log, and lets the owner show earlier ones and go back", async () => {
    const user = userEvent.setup();
    const total = RAW_LINES_SHOWN + 150;
    const line = (n: number): RawLine => ({ key: String(n), at: 10_000 + n, kind: "says", name: "", text: `Log message #${n}` });
    const lines: RawLine[] = Array.from({ length: total }, (_, idx) => line(idx + 1));

    const { rerender } = render(<RawLog lines={lines} live agentName="Ada" now={20_000} />);
    const log = within(screen.getByRole("log", { name: "Raw log" }));

    // Only the newest lines are mounted at first.
    expect(screen.getByText(`Showing the latest ${RAW_LINES_SHOWN} of ${total} lines.`)).toBeInTheDocument();
    expect(log.queryByText("Log message #1")).not.toBeInTheDocument();
    expect(log.queryByText("Log message #150")).not.toBeInTheDocument();
    expect(log.getByText("Log message #151")).toBeInTheDocument();
    expect(log.getByText(`Log message #${total}`)).toBeInTheDocument();

    // Another line moves the window forward without more rows.
    rerender(<RawLog lines={[...lines, line(total + 1)]} live agentName="Ada" now={20_000} />);
    expect(log.queryByText("Log message #151")).not.toBeInTheDocument();
    expect(log.getByText("Log message #152")).toBeInTheDocument();
    expect(log.getByText(`Log message #${total + 1}`)).toBeInTheDocument();

    // The owner can show the earlier lines, and go back to the newest.
    await user.click(screen.getByRole("button", { name: "Show 151 earlier" }));
    expect(log.getByText("Log message #1")).toBeInTheDocument();
    expect(log.getByText(`Log message #${total + 1}`)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: `Show the latest ${RAW_LINES_SHOWN}` }));
    expect(log.queryByText("Log message #1")).not.toBeInTheDocument();
    expect(log.getByText(`Log message #${total + 1}`)).toBeInTheDocument();
  });

  it("says how each call went: nothing for a quick one, how long for a slow one, and when it has no answer", () => {
    const call = (key: string, extra: Partial<RawLine>): RawLine => ({ key, at: 10_000, kind: "call", name: "Bash", text: key, ...extra });
    render(
      <RawLog
        lines={[
          call("quick", { outcome: "ok", took: 400 }),
          call("slow", { outcome: "ok", took: 64_000 }),
          call("bad", { outcome: "failed", took: 62_000, result: "test result: FAILED" }),
          call("bad-quick", { outcome: "failed", took: 100 }),
          call("going", { outcome: "going" }),
          call("lost", { outcome: "unanswered" }),
        ]}
        live
        agentName="Ada"
        now={50_000}
      />,
    );
    const said = Array.from(screen.getByRole("log").querySelectorAll(".ev")).map((ev) => ev.querySelector(".o")!.textContent);
    expect(said).toEqual(["", "1 min", "failed, 1 min", "failed", "going, 40 s", "no answer"]);
  });
});
