import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as provider from "../../api/provider";
import type { VoiceStatus } from "../../api/types";
import { VOICE_SETTINGS_PATH } from "../../lib/settings";
import { COMPANY, renderInShell, type RpcHandlers } from "../../test/harness";
import { CONNECT_STATUS, mountHosted, SERVER_INFO } from "../../test/hostedHarness";
import { SettingsPage } from "../SettingsPage";
import { VoiceCard } from "./VoiceCard";

const api: VoiceStatus = {
  mode: "api", provider: "openai_compatible", api_key_set: true, whisper_detected: false,
};
const local: VoiceStatus = { ...api, mode: "local", whisper_detected: true };

function mount(handlers: RpcHandlers = {}, level = 53) {
  return renderInShell({
    entry: VOICE_SETTINGS_PATH,
    routes: [{ path: "/settings/:section", element: <SettingsPage /> }],
    handlers: { "companies.list": () => ({ companies: [COMPANY] }), ...handlers },
    serverApiLevel: level,
  });
}

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("Voice settings", () => {
  it("hides the card without requesting status below level 53", async () => {
    const { calls } = await mount({}, 52);
    await screen.findByTestId("openrouter-card");
    expect(document.getElementById("voice")).toBeNull();
    expect(calls.some(({ method }) => method.startsWith("voice."))).toBe(false);
  });

  it("starts off, saves the local path, tests the saved setup and follows live changes", async () => {
    const { calls, emitInstall } = await mount({
      "voice.configure": (params) => ({ ...local, ...params }),
      "voice.test": () => ({ ok: true, message: "Ready to transcribe." }),
    });
    expect(await screen.findByLabelText("Off")).toBeChecked();
    fireEvent.click(screen.getByLabelText(/Local \(whisper-cli\)/));
    expect(screen.getByText(/Audio stays on this computer/)).toBeInTheDocument();
    fireEvent.change(screen.getByPlaceholderText("whisper-cli"), { target: { value: "/bin/whisper-cli" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await screen.findByText("whisper-cli detected");
    expect(calls.find((c) => c.method === "voice.configure")?.params)
      .toEqual({ mode: "local", whisper_path: "/bin/whisper-cli" });
    fireEvent.click(screen.getByRole("button", { name: "Test setup" }));
    await screen.findByText("Ready to transcribe.");
    await emitInstall("voice.changed", { status: api });
    expect(await screen.findByLabelText(/API \(OpenAI/)).toBeChecked();
    expect(screen.getByText(/Audio is sent to your configured HTTPS endpoint/)).toBeInTheDocument();
  });

  it("enables testing again after reverting edits to the saved settings", async () => {
    const path = "/bin/whisper-cli";
    await mount({ "voice.status": () => ({ ...local, whisper_path: path }) });
    const input = await screen.findByLabelText("Binary path");
    const test = screen.getByRole("button", { name: "Test setup" });
    fireEvent.change(input, { target: { value: "/other" } });
    expect(test).toBeDisabled();
    fireEvent.change(input, { target: { value: " " + path + " " } });
    expect(test).toBeEnabled();
    fireEvent.click(screen.getByLabelText("Off"));
    expect(test).toBeDisabled();
    fireEvent.click(screen.getByLabelText(/Local \(whisper-cli\)/));
    expect(test).toBeEnabled();
  });

  it("omits unchanged keys, accepts a write-only replacement and explicitly clears it", async () => {
    const { calls } = await mount({
      "voice.status": () => api,
      "voice.configure": ({ clear_api_key }) => ({ ...api, api_key_set: !clear_api_key }),
    });
    const changes = () => calls.filter((c) => c.method === "voice.configure").map((c) => c.params);
    const save = () => fireEvent.click(screen.getByRole("button", { name: "Save" }));
    const url = "https://example.test/transcribe";
    fireEvent.change(await screen.findByLabelText("Endpoint URL"), { target: { value: url } });
    save();
    await screen.findByText("Voice settings saved.");
    expect(changes()).toEqual([{ mode: "api", provider: api.provider, api_url: url }]);
    fireEvent.click(screen.getByRole("button", { name: "Replace key" }));
    const key = screen.getByLabelText("API key");
    expect(key).toHaveAttribute("type", "password");
    fireEvent.change(key, { target: { value: "test-value" } });
    save();
    await waitFor(() => expect(screen.queryByLabelText("API key")).toBeNull());
    expect(changes()[1]).toMatchObject({ api_key: "test-value" });
    expect(document.body.textContent).not.toContain("test-value");
    fireEvent.click(screen.getByRole("button", { name: "Clear key" }));
    expect(await screen.findByLabelText("API key")).toHaveValue("");
    expect(changes()[2]).toEqual({ clear_api_key: true });
  });

  it.each(["hosted", "remote"])("only shows saved status on a %s connection", async (kind) => {
    if (kind === "hosted") {
      const view = mountHosted(<VoiceCard />, { respond: (method) => {
        if (method === "connect.status") return { status: CONNECT_STATUS, server: { ...SERVER_INFO, api_level: 53 } };
        if (method === "voice.status") return api;
      } });
      await view.open();
    } else {
      const original = provider.useApi;
      vi.spyOn(provider, "useApi").mockImplementation(() => ({ ...original(), isRemote: true }));
      await mount({ "voice.status": () => api });
    }
    await screen.findByText("Change voice settings on this computer.");
    expect(screen.getByText("Key saved")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^(Save|Test setup|Clear key)$/ })).toBeNull();
    expect(screen.queryByLabelText("API key")).toBeNull();
  });
});
