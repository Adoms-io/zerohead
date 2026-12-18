import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PeopleResolutionResult, VoiceMode } from "../../api/types";
import { ADA, COMPANY, NEVER_ANSWERED, renderInShell, RpcFailure, type RpcHandlers } from "../../test/harness";
import { mentionQueries } from "./PeopleDisambiguation";

const assistant = { ...ADA, name: "Lee", id: "assistant", independent: true };
const saved = { note_path: "notes/idea.md", revision: "abc", created_people: [] };
const unverified = "could not verify audio duration; install ffprobe or ffmpeg, or send WAV/FLAC with known duration";
const tooLong = "voice audio is too long (limit is 5 minutes)";
const match = (query: string, uncertain = false): PeopleResolutionResult => ({
  query, requires_disambiguation: uncertain,
  candidates: (uncertain ? [query + " Lin", query + " Ali"] : [query]).map((name) => ({
    name, path: `people/${name}.md`, slug: name, confidence: 1, tier: "exact",
    matched_field: "name", matched_value: name,
  })),
});

function mount(handlers: RpcHandlers = {}, level = 53) {
  return renderInShell({
    entry: "/",
    routes: [{ path: "/", element: <input aria-label="Outside" /> }],
    serverApiLevel: level,
    handlers: {
      "companies.list": () => ({ companies: [COMPANY] }),
      "agents.list": () => ({ agents: [ADA, assistant, { ...ADA, name: "Paused", id: "p", status: "paused" }] }),
      "capture.create": () => saved,
      ...handlers,
    },
  });
}

async function open(handlers: RpcHandlers = {}) {
  const view = await mount(handlers);
  fireEvent.click(await screen.findByRole("button", { name: "Capture" }));
  await screen.findByRole("dialog", { name: "Quick Capture" });
  return view;
}

const sheet = () => within(screen.getByRole("dialog"));
const button = (name: string) => sheet().getByRole("button", { name });
const note = () => sheet().getByRole("textbox", { name: "Note" });
const write = (value: string) => fireEvent.change(note(), { target: { value } });

const mediaDevices = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
afterEach(() => {
  window.localStorage.clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  if (mediaDevices) Object.defineProperty(navigator, "mediaDevices", mediaDevices);
  else Reflect.deleteProperty(navigator, "mediaDevices");
});

describe("workspace capture", () => {
  it("hides the button and shortcuts below API level 53", async () => {
    await mount({}, 52);
    expect(screen.queryByRole("button", { name: "Capture" })).toBeNull();
    fireEvent.keyDown(window, { key: ".", ctrlKey: true });
    fireEvent.keyDown(window, { key: "c" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("opens with either modifier or c and restores the opener on close", async () => {
    await mount();
    const opener = await screen.findByRole("button", { name: "Capture" });
    expect(opener).toHaveAttribute("aria-keyshortcuts", "Control+. Meta+. c");
    for (const keys of [{ key: ".", ctrlKey: true }, { key: ".", metaKey: true }, { key: "c" }]) {
      opener.focus();
      fireEvent.keyDown(opener, keys);
      expect(note()).toHaveFocus();
      fireEvent.click(button("Close"));
      await waitFor(() => expect(opener).toHaveFocus());
    }
  });

  it("leaves typing, composition, repeats, menus and dialogs alone", async () => {
    await mount();
    const outside = screen.getByLabelText("Outside");
    outside.focus();
    fireEvent.keyDown(outside, { key: "c" });
    outside.blur();
    for (const extra of [{ isComposing: true }, { repeat: true }, { shiftKey: true }, { altKey: true }]) {
      fireEvent.keyDown(window, { key: "c", ...extra });
    }
    for (const role of ["dialog", "alertdialog", "menu", "listbox", "combobox"]) {
      outside.setAttribute("role", role);
      fireEvent.keyDown(window, { key: "c" });
      fireEvent.keyDown(window, { key: ".", ctrlKey: true });
      fireEvent.keyDown(window, { key: ".", metaKey: true });
    }
    outside.removeAttribute("role");
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    fireEvent.keyDown(window, { key: "c" });
    expect(screen.getByRole("dialog", { name: "Search workspace" })).toBeInTheDocument();
  });

  it("saves text with voice off, keeping the note link if handoff failed", async () => {
    const { calls } = await open({ "capture.create": () => ({ ...saved, handoff_error: "Agent unavailable." }) });
    expect(await screen.findByText("Voice off — enable in Settings")).toHaveAttribute("href", "/settings/tools#voice");
    expect(button("Record")).toBeDisabled();
    write("   ");
    expect(button("Save")).toBeDisabled();
    write("Plan the next sprint");
    fireEvent.change(sheet().getByLabelText("Title"), { target: { value: "Plan" } });
    expect(sheet().queryByRole("option", { name: "Paused" })).toBeNull();
    fireEvent.change(sheet().getByLabelText("Hand off to"), { target: { value: ADA.id } });
    fireEvent.keyDown(note(), { key: "Enter", metaKey: true });
    expect(await screen.findByText("Open note")).toHaveAttribute("href", "/memory/page/notes/idea.md");
    expect(screen.getByText(/Handoff failed.*Agent unavailable/)).toBeInTheDocument();
    const payload = calls.find((c) => c.method === "capture.create")?.params;
    expect(payload).toMatchObject({
      title: "Plan", text: "Plan the next sprint", source: "web_text", company_id: COMPANY.id,
      handoff_agent_id: ADA.id, handoff_mode: "task",
    });
    expect(payload).not.toHaveProperty("audio_duration_s");
  });

  it("keeps the default note private to memory without creating work", async () => {
    const { calls } = await open();
    write("check next week");
    fireEvent.keyDown(note(), { key: "Enter", ctrlKey: true });
    await screen.findByText("Note saved");
    const payload = calls.find((c) => c.method === "capture.create")?.params;
    expect(payload).not.toHaveProperty("handoff_agent_id");
    expect(payload).not.toHaveProperty("handoff_mode");
  });

  it("links independent handoffs to the returned assistant thread", async () => {
    const { calls } = await open({ "capture.create": () => ({ ...saved, task_id: "thread" }) });
    write("send this");
    fireEvent.change(sheet().getByLabelText("Hand off to"), { target: { value: assistant.id } });
    fireEvent.click(button("Save"));
    expect(await screen.findByText("Open assistant thread")).toHaveAttribute("href", "/assistants/assistant/thread");
    expect(calls.find((c) => c.method === "capture.create")?.params).toMatchObject({
      handoff_mode: "assistant_thread", handoff_agent_id: assistant.id,
    });
  });
});

describe("people", () => {
  it("extracts bounded, unique name phrases, handles and email addresses", () => {
    expect(mentionQueries("Ask Alex Bell, @sam and alex@example.test. Alex Bell!")).toEqual([
      "Alex Bell", "@sam", "alex@example.test",
    ]);
    expect(mentionQueries("@" + "x".repeat(256))).toEqual([]);
    expect(mentionQueries("Ask the CEO about the API and PR with Lena")).toEqual(["Lena"]);
    expect(mentionQueries(Array.from({ length: 90 }, (_, i) => "@p" + i).join(" "))).toHaveLength(64);
  });

  it("does not repeat a lookup when editing unrelated text", async () => {
    const resolve = vi.fn().mockReturnValue({ results: [match("Lena")] });
    await open({ "people.resolve": resolve });
    vi.useFakeTimers();
    write("Call Lena");
    await act(async () => { await vi.advanceTimersByTimeAsync(350); });
    expect(resolve).toHaveBeenCalledOnce();
    write("Call Lena about the API");
    await act(async () => { await vi.advanceTimersByTimeAsync(350); });
    expect(resolve).toHaveBeenCalledOnce();
  });

  it("caps new people at 32 and preserves whole code points in suggested names", async () => {
    const longName = "@" + "a".repeat(118) + "𐐀b";
    const names = [longName, ...Array.from({ length: 32 }, (_, i) => "@person" + i)];
    await open({ "people.resolve": () => ({ results: names.map((name) => match(name, true)) }) });
    write(names.join(" "));
    const buttons = await sheet().findAllByText("+ New person");
    expect(buttons).toHaveLength(33);
    act(() => { for (const add of buttons.slice(0, 32)) fireEvent.click(add); });
    expect(sheet().getAllByLabelText("Name")[0]).toHaveValue(longName.slice(0, -1));
    expect(sheet().getByText("+ New person")).toBeDisabled();
  });

  it("links confident matches, accepts choices or new people and leaves uncertainty pending", async () => {
    const { calls } = await open({ "people.resolve": () => ({
      results: [match("Lena"), match("Jules", true), match("Kim", true), match("Rae", true), match("Dana", true)],
    }) });
    write("Call Lena, Jules, Kim, Rae and Dana");
    const chip = await screen.findByRole("link", { name: "Lena" });
    expect(chip).toHaveAttribute("href", "/memory/page/people/Lena.md");
    expect(chip.parentElement).toHaveClass("capture-chip");
    fireEvent.click(button("Remove Lena"));
    const group = (name: string) => sheet().getByRole("group", { name: `Who is ${name}?` });
    expect(group("Jules")).toHaveClass("capture-question");
    fireEvent.click(button("Jules Lin"));
    fireEvent.click(within(group("Kim")).getByText("Keep as text"));
    fireEvent.click(within(group("Rae")).getByText("+ New person"));
    fireEvent.change(sheet().getByLabelText("Name"), { target: { value: "Rae West" } });
    fireEvent.change(sheet().getByLabelText("Role"), { target: { value: "Editor" } });
    fireEvent.change(sheet().getByLabelText("Email"), { target: { value: "rae@example.test" } });
    fireEvent.click(button("Save"));
    await screen.findByText("Note saved");
    expect(calls.find((c) => c.method === "capture.create")?.params).toMatchObject({
      people_paths: ["people/Jules Lin.md"], disambiguation_pending: true,
      create_people: [{ name: "Rae West", email: "rae@example.test", role: "Editor" }],
    });
  });

  it("ignores stale lookups that finish after newer results", async () => {
    const { sockets } = await open({ "people.resolve": () => NEVER_ANSWERED });
    const socket = sockets[0]!;
    const requests = () => socket.sent.filter((f) => f.method === "people.resolve");
    write("Call Lena");
    await waitFor(() => expect(requests()).toHaveLength(1));
    write("Call Lena and Kim");
    await waitFor(() => expect(requests()).toHaveLength(2));
    await act(async () => socket.replyOk(requests()[1]!.id, { results: [match("Kim")] }));
    await act(async () => socket.replyOk(requests()[0]!.id, { results: [match("Lena")] }));
    expect(sheet().getByRole("link", { name: "Kim" })).toBeInTheDocument();
    expect(sheet().queryByRole("link", { name: "Lena" })).toBeNull();
  });
});

function mockAudio() {
  const stop = vi.fn();
  const close = vi.fn();
  const recorded = vi.fn(() => new Blob(["opus"]));
  const getUserMedia = vi.fn().mockResolvedValue({ getTracks: () => [{ stop }] });
  Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia } });
  vi.stubGlobal("MediaRecorder", class {
    static isTypeSupported = (type: string) => type.includes("opus");
    state = "inactive";
    mimeType: string;
    ondataavailable?: (event: { data: Blob }) => void;
    onstop?: () => void;
    constructor(_stream: MediaStream, options: MediaRecorderOptions) {
      this.mimeType = options.mimeType!;
    }
    start() { this.state = "recording"; }
    stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: recorded() });
      queueMicrotask(() => this.onstop?.());
    }
  });
  const decode = vi.fn().mockResolvedValue({
    sampleRate: 48_000, numberOfChannels: 1, getChannelData: () => new Float32Array(48),
  });
  vi.stubGlobal("AudioContext", class {
    close = close;
    decodeAudioData = decode;
  });
  return { getUserMedia, stop, close, decode, recorded };
}

const transcript = { transcript: "Call Lena", duration_s: 3, people_matches: [match("Lena")] };

async function voice(mode: VoiceMode, overrides: RpcHandlers = {}) {
  const media = mockAudio();
  const view = await open({
    "voice.status": () => ({
      mode, api_key_set: true, whisper_detected: true, provider: "openai_compatible",
    }),
    "capture.audio_start": () => ({ upload_id: "upload", chunk_size: 40 }),
    "capture.audio_chunk": ({ offset, data_base64 }) => ({
      received_bytes: Number(offset) + atob(String(data_base64)).length,
    }),
    "capture.audio_finish": () => transcript,
    "capture.audio_abort": () => ({ aborted: true }),
    ...overrides,
  });
  await screen.findByText(mode === "local" ? "Local transcription" : "API transcription");
  const starts = () => view.calls.filter((c) => c.method === "capture.audio_start").map((c) => c.params.mime_type);
  return { ...view, ...media, starts };
}

async function record(elapsed = "00:00") {
  fireEvent.click(button("Record"));
  await sheet().findByText("Stop");
  expect(sheet().getByRole("timer")).toHaveTextContent(elapsed + " / 05:00");
  await act(async () => { fireEvent.click(button("Stop")); });
}

describe("voice capture", () => {
  it("reports an empty local recording before trying to decode it", async () => {
    const { recorded, decode, starts } = await voice("local");
    recorded.mockReturnValue(new Blob());
    await record();
    expect(await sheet().findByRole("alert")).toHaveTextContent("The recording was empty. Try recording again.");
    expect(decode).not.toHaveBeenCalled();
    expect(starts()).toEqual([]);
  });

  it("retains a voice match only while its name is a separate word", async () => {
    await voice("api", {
      "capture.audio_finish": () => ({ transcript: "Call Al", people_matches: [match("Al")] }),
    });
    await record();
    await sheet().findByRole("link", { name: "Al" });
    write("Also ask Éal and Al2");
    expect(sheet().queryByRole("link", { name: "Al" })).toBeNull();
    write("Also ask (Al).");
    expect(sheet().getByRole("link", { name: "Al" })).toBeInTheDocument();
  });

  it("sends local WAV in chunks, releases the microphone and appends the transcript and its people", async () => {
    const { calls, starts, stop, close } = await voice("local");
    write("Already typed");
    await record();
    await screen.findByDisplayValue("Already typed\n\nCall Lena", { normalizer: (s) => s });
    expect(stop).toHaveBeenCalledOnce();
    expect(close).toHaveBeenCalledOnce();
    expect(starts()).toEqual(["audio/wav"]);
    const chunks = calls.filter((c) => c.method === "capture.audio_chunk");
    expect(chunks).toHaveLength(2);
    expect(atob(String(chunks[0]!.params.data_base64)).slice(0, 4)).toBe("RIFF");
    expect(sheet().getByRole("link", { name: "Lena" })).toBeInTheDocument();
    fireEvent.click(button("Save"));
    await screen.findByText("Note saved");
    expect(calls.find((c) => c.method === "capture.create")?.params).toMatchObject({
      source: "web_voice", audio_duration_s: 3, text: "Already typed\n\nCall Lena",
      people_paths: ["people/Lena.md"], disambiguation_pending: false,
    });
  });

  it("discards and closes while recording without uploading", async () => {
    const { stop, starts } = await voice("api");
    for (const action of ["Discard", "Close"]) {
      fireEvent.click(button("Record"));
      await sheet().findByText("Stop");
      fireEvent.click(button(action));
    }
    expect(stop).toHaveBeenCalledTimes(2);
    expect(starts()).toEqual([]);
  });

  it("aborts an unanswered upload immediately when closed", async () => {
    const { calls, sockets } = await voice("api", { "capture.audio_chunk": () => NEVER_ANSWERED });
    await record();
    await waitFor(() => expect(calls.some((c) => c.method === "capture.audio_chunk")).toBe(true));
    expect(button("Record")).toBeDisabled();
    fireEvent.click(button("Close"));
    expect(calls).toContainEqual({ method: "capture.audio_abort", params: { upload_id: "upload" } });
    const socket = sockets[0]!;
    const chunk = socket.sent.find((f) => f.method === "capture.audio_chunk")!;
    await act(async () => socket.replyOk(chunk.id, { received_bytes: 4 }));
    expect(calls.some((c) => c.method === "capture.audio_finish")).toBe(false);
  });

  it("stops automatically after five minutes", async () => {
    const { stop, calls } = await voice("api");
    fireEvent.click(button("Record"));
    await sheet().findByText("Stop");
    const now = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(now + 300_000);
    await screen.findByDisplayValue("Call Lena");
    expect(stop).toHaveBeenCalledOnce();
    expect(calls.find((c) => c.method === "capture.audio_start")?.params.duration_s).toBe(300);
  });

  it("trims an overlong API retry to the remaining second and caps the combined duration", async () => {
    const finish = vi.fn().mockReturnValueOnce({ ...transcript, duration_s: 299 })
      .mockImplementationOnce(() => { throw new RpcFailure("invalid", tooLong); })
      .mockReturnValue(transcript);
    const { calls, decode, starts } = await voice("api", {
      "capture.audio_start": () => ({ upload_id: "upload", chunk_size: 512 * 1024 }),
      "capture.audio_finish": finish,
    });
    decode.mockResolvedValue({ sampleRate: 16_000, numberOfChannels: 1, getChannelData: () => new Float32Array(24_000) });
    await record();
    await screen.findByDisplayValue("Call Lena");
    await record("04:59");
    await sheet().findByText("Five-minute recording limit reached.");
    expect(button("Record")).toBeDisabled();
    expect(starts()).toEqual(["audio/webm;codecs=opus", "audio/webm;codecs=opus", "audio/wav"]);
    expect(calls.find((c) => c.params.mime_type === "audio/wav")?.params.total_bytes).toBe(32_044);
    fireEvent.click(button("Save"));
    await screen.findByText("Note saved");
    expect(calls.find((c) => c.method === "capture.create")?.params.audio_duration_s).toBe(300);
  });

  it("retries an unverifiable API recording once as WAV", async () => {
    const finish = vi.fn().mockImplementationOnce(() => { throw new RpcFailure("invalid", unverified); })
      .mockReturnValue(transcript);
    const { starts, close } = await voice("api", { "capture.audio_finish": finish });
    await record();
    await screen.findByDisplayValue("Call Lena");
    expect(starts()).toEqual(["audio/webm;codecs=opus", "audio/wav"]);
    expect(close).toHaveBeenCalledOnce();
    expect(finish).toHaveBeenCalledTimes(2);
  });

  it.each(["unsupported", "decode error", "repeat refusal", "too long", "other failure"])(
    "surfaces the refusal without looping (%s)", async (reason) => {
      const message = reason === "other failure" ? "No speech detected" : reason === "too long" ? tooLong : unverified;
      const { starts, decode } = await voice("api", {
        "capture.audio_finish": () => { throw new RpcFailure("internal", message); },
      });
      if (reason === "unsupported") vi.stubGlobal("AudioContext", undefined);
      if (reason === "decode error") decode.mockRejectedValue(new Error("bad codec"));
      await record();
      expect(await sheet().findByRole("alert")).toHaveTextContent(message);
      expect(starts()).toHaveLength(reason === "repeat refusal" || reason === "too long" ? 2 : 1);
    },
  );

  it.each([["NotAllowedError", /access was denied/], ["NotFoundError", /No microphone found/]] as const)(
    "explains %s and keeps the editor usable", async (name, message) => {
      const { getUserMedia } = await voice("local");
      getUserMedia.mockRejectedValue(new DOMException("", name));
      fireEvent.click(button("Record"));
      expect(await sheet().findByRole("alert")).toHaveTextContent(message);
      write("still here");
      expect(button("Save")).toBeEnabled();
    },
  );
});
