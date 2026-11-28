import { StrictMode } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes, useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiProvider } from "../api/provider";
import { ZeroheadClient } from "../api/ws";
import { PairPage } from "./PairPage";

function LocationProbe() {
  const location = useLocation();
  return (
    <div data-testid="location-probe">
      {location.pathname}
      {location.search}
      {location.hash}
    </div>
  );
}

describe("PairPage", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    window.localStorage.clear();
  });

  function renderPair(initialEntry: string, { strict = false } = {}) {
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
    const tree = (
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={[initialEntry]}>
            <LocationProbe />
            <Routes>
              <Route path="/pair" element={<PairPage />} />
              <Route path="/tasks" element={<div>Tasks screen</div>} />
            </Routes>
          </MemoryRouter>
        </ApiProvider>
      </QueryClientProvider>
    );
    return render(strict ? <StrictMode>{tree}</StrictMode> : tree);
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

  it("auto-pairs exactly once under React StrictMode and strips the code from the URL immediately (I6 regression)", async () => {
    let resolveFetch!: (response: Response) => void;
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(
      () =>
        new Promise<Response>((resolve) => {
          resolveFetch = resolve;
        }),
    );

    renderPair("/pair#code=ABCD-1234", { strict: true });

    // Code must already be removed from URL while pairing is in flight
    await waitFor(() => {
      expect(screen.getByTestId("location-probe")).toHaveTextContent("/pair");
      expect(screen.getByTestId("location-probe").textContent).not.toContain(
        "ABCD-1234",
      );
    });
    expect(fetchSpy).toHaveBeenCalledTimes(1);

    resolveFetch(
      new Response(JSON.stringify({ token: "auto-tok", device_id: "dev-2" }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    );

    await waitFor(() => {
      expect(screen.getByText("Tasks screen")).toBeInTheDocument();
    });
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    expect(window.localStorage.getItem("zerohead.device_token")).toBe("auto-tok");
  });

  it("does not silently overwrite an already-paired device when opening /pair#code= (M16)", async () => {
    window.localStorage.setItem("zerohead.device_token", "existing-tok");
    window.localStorage.setItem("zerohead.device_id", "existing-dev");
    const fetchSpy = vi.spyOn(globalThis, "fetch");

    renderPair("/pair#code=NEW-9999", { strict: true });

    await waitFor(() => {
      expect(screen.getByText(/already paired/i)).toBeInTheDocument();
    });
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(screen.getByTestId("location-probe")).toHaveTextContent("/pair");
    expect(window.localStorage.getItem("zerohead.device_token")).toBe(
      "existing-tok",
    );
  });
});
