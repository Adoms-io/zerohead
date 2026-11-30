import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { ApiProvider, useApi } from "../api/provider";
import type { Activity, CompanyId } from "../api/types";
import { ZeroheadClient } from "../api/ws";
import { FakeWebSocket, SAMPLE_DEVICE, type SentFrame } from "../test/fakeSocket";
import { ActivityPage } from "./ActivityPage";

function makeActivity(id: string, action: string, entityId: string): Activity {
  return {
    id,
    actor: "user",
    action,
    entity_type: "task",
    entity_id: entityId,
    details: { note: action },
    created_at: 10_000,
  };
}

function SwitchControls() {
  const { setActiveCompanyId } = useApi();
  return (
    <div>
      <button type="button" onClick={() => setActiveCompanyId("comp-a" as CompanyId)}>
        Select Alpha
      </button>
      <button type="button" onClick={() => setActiveCompanyId("comp-b" as CompanyId)}>
        Select Beta
      </button>
    </div>
  );
}

describe("ActivityPage company data isolation (N1 regression)", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  function mountActivityPage(
    onFrame: (frame: SentFrame, ws: FakeWebSocket) => void,
  ) {
    window.localStorage.setItem("zerohead.device_token", "tok-1");
    window.localStorage.setItem("zerohead.active_company_id", "comp-a");

    const sockets: FakeWebSocket[] = [];
    const client = new ZeroheadClient({
      baseReconnectMs: 60_000,
      maxReconnectMs: 60_000,
      jitterRatio: 0,
      createSocket: () => {
        const ws = new FakeWebSocket();
        ws.onSend = onFrame;
        sockets.push(ws);
        return ws;
      },
    });
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
    });

    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={["/activity"]}>
            <SwitchControls />
            <ActivityPage />
          </MemoryRouter>
        </ApiProvider>
      </QueryClientProvider>,
    );

    return { sockets, client, queryClient };
  }

  it("never shows the previous company's activity after switching companies while disconnected (N1 regression)", async () => {
    const user = userEvent.setup();
    const alphaEntry = makeActivity("act-a1", "alpha.secret.action", "task-a1");

    const { sockets } = mountActivityPage((frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
        case "events.unsubscribe":
          ws.replyOk(frame.id, {});
          break;
        case "activity.list":
          if (frame.params?.company_id === "comp-a") {
            ws.replyOk(frame.id, { activity: [alphaEntry] });
          } else {
            ws.replyOk(frame.id, { activity: [] });
          }
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [] });
          break;
        case "tasks.list":
          ws.replyOk(frame.id, { tasks: [] });
          break;
        case "projects.list":
          ws.replyOk(frame.id, { projects: [] });
          break;
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("alpha.secret.action")).toBeInTheDocument();

    // Disconnect before switching to Beta (which has never been loaded)
    await act(async () => {
      sockets[0]!.triggerClose();
    });

    await user.click(screen.getByRole("button", { name: "Select Beta" }));

    // Beta has no cached activity: MUST NOT keep rendering Alpha's activity as placeholderData
    expect(screen.queryByText("alpha.secret.action")).not.toBeInTheDocument();
    expect(screen.getByText(/Offline — cannot load activity/i)).toBeInTheDocument();
  });

  it("still keeps previous activity visible while loading more pages for the same company", async () => {
    const user = userEvent.setup();
    const firstPage: Activity[] = Array.from({ length: 50 }, (_, idx) =>
      makeActivity(`act-${idx + 1}`, `alpha.event.${idx + 1}`, `task-${idx + 1}`),
    );
    let pendingMoreId: string | null = null;

    const { sockets } = mountActivityPage((frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
        case "events.unsubscribe":
          ws.replyOk(frame.id, {});
          break;
        case "activity.list":
          if (frame.params?.limit === 50) {
            ws.replyOk(frame.id, { activity: firstPage });
          } else {
            pendingMoreId = frame.id;
          }
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [] });
          break;
        case "tasks.list":
          ws.replyOk(frame.id, { tasks: [] });
          break;
        case "projects.list":
          ws.replyOk(frame.id, { projects: [] });
          break;
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    expect(await screen.findByText("alpha.event.1")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Load more" }));

    await waitFor(() => {
      expect(pendingMoreId).not.toBeNull();
    });
    // Same company paging MUST keep existing rows visible while loading more
    expect(screen.getByText("alpha.event.1")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Loading more…" })).toBeDisabled();

    // Finish loading page 2
    await act(async () => {
      sockets[0]!.replyOk(pendingMoreId!, {
        activity: [
          ...firstPage,
          makeActivity("act-51", "alpha.event.51", "task-51"),
        ],
      });
    });

    expect(await screen.findByText("alpha.event.51")).toBeInTheDocument();
  });
});
