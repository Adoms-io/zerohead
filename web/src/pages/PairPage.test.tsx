import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiProvider } from "../api/provider";
import { ZeroheadClient } from "../api/ws";
import { PairPage } from "./PairPage";

describe("PairPage", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    window.localStorage.clear();
  });

  function renderPair(initialEntry: string) {
    const queryClient = new QueryClient();
    const client = new ZeroheadClient({
      createSocket: () => ({
        readyState: 0,
        onopen: null,
        onclose: null,
        onerror: null,
        onmessage: null,
        send: vi.fn(),
        close: vi.fn(),
      }),
    });
    return render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={[initialEntry]}>
            <Routes>
              <Route path="/pair" element={<PairPage />} />
              <Route path="/tasks" element={<div>Tasks screen</div>} />
            </Routes>
          </MemoryRouter>
        </ApiProvider>
      </QueryClientProvider>,
    );
  }

  it("shows pairing instructions and posts manual pairing code", async () => {
    const user = userEvent.setup();
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify({ token: "dev-token-1", device_id: "dev-1" }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    );

    renderPair("/pair");
    expect(screen.getByText(/zerohead pair/i)).toBeInTheDocument();

    await user.type(screen.getByLabelText("Pairing code"), "K7QF-2MXW");
    const nameInput = screen.getByLabelText("Device name");
    await user.clear(nameInput);
    await user.type(nameInput, "My Phone");
    await user.click(screen.getByRole("button", { name: "Pair device" }));

    await waitFor(() => {
      expect(screen.getByText("Tasks screen")).toBeInTheDocument();
    });

    expect(fetchSpy).toHaveBeenCalledWith(
      "/api/pair",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ code: "K7QF-2MXW", device_name: "My Phone" }),
      }),
    );
    expect(window.localStorage.getItem("zerohead.device_token")).toBe(
      "dev-token-1",
    );
  });

  it("auto-pairs when opened at /pair#code=<code>", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify({ token: "auto-tok", device_id: "dev-2" }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    );

    renderPair("/pair#code=ABCD-1234");

    await waitFor(() => {
      expect(screen.getByText("Tasks screen")).toBeInTheDocument();
    });
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    expect(window.localStorage.getItem("zerohead.device_token")).toBe("auto-tok");
  });
});
