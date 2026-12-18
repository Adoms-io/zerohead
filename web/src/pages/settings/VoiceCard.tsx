import { Mic } from "lucide-react";
import { useState } from "react";
import { useConfigureVoice, useTestVoice, useVoiceStatus } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasQuickCapture } from "../../api/serverInfo";
import type { VoiceConfigureParams, VoiceMode, VoiceStatus } from "../../api/types";
import { Button, Card, Field, Input } from "../../components/ui";
import { formatErrorMessage } from "../../lib/errors";

const endpoint = "https://api.openai.com/v1/audio/transcriptions";
const modes = {
  off: "Off",
  local: "Local (whisper-cli)",
  api: "API (OpenAI-compatible HTTPS)",
} as const;

export function VoiceCard() {
  const { connection, hosted, isRemote } = useApi();
  const { data: status, error } = useVoiceStatus();
  if (!hasQuickCapture(connection.server)) return null;
  return (
    <Card id="voice" className="space-y-3 p-4 scroll-mt-4 text-sm">
      <h2 className="flex items-center gap-2 font-semibold">
        <Mic className="h-4 w-4" aria-hidden="true" /> Voice
      </h2>
      {error ? <p role="alert">{formatErrorMessage(error, "Could not check voice settings.")}</p>
        : !status ? <p>Checking voice settings…</p>
        : hosted || isRemote ? (
          <>
            <p>{modes[status.mode]}</p>
            {status.mode === "local" && <p>{status.whisper_detected ? "whisper-cli detected" : "whisper-cli not detected"}</p>}
            {status.mode === "api" && <p>{status.api_key_set ? "Key saved" : "No key saved"}</p>}
            <p>Change voice settings on this computer.</p>
          </>
        ) : <VoiceForm status={status} />}
    </Card>
  );
}

function VoiceForm({ status }: { status: VoiceStatus }) {
  const configure = useConfigureVoice();
  const test = useTestVoice();
  const [draft, setDraft] = useState<VoiceConfigureParams>({});
  const [key, setKey] = useState("");
  const [replace, setReplace] = useState(false);
  const [notice, setNotice] = useState("");
  const [problem, setProblem] = useState("");
  const busy = configure.isPending || test.isPending;
  const mode = draft.mode ?? status.mode;
  const path = draft.whisper_path ?? status.whisper_path ?? "";
  const url = draft.api_url ?? status.api_url ?? "";
  const dirty = mode !== status.mode ||
    path.trim() !== (status.whisper_path ?? "") ||
    url.trim() !== (status.api_url ?? "") ||
    !!key.trim();

  function resetFeedback() {
    setNotice("");
    setProblem("");
  }

  async function save(clear = false) {
    resetFeedback();
    try {
      await configure.mutateAsync(clear ? { clear_api_key: true } : {
        mode,
        ...(mode === "local" && { whisper_path: path.trim() || null }),
        ...(mode === "api" && {
          provider: "openai_compatible",
          api_url: url.trim() || null,
          ...(key.trim() && { api_key: key.trim() }),
        }),
      });
      if (!clear) setDraft({});
      setKey("");
      setReplace(false);
      setNotice(clear ? "Key cleared." : "Voice settings saved.");
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not save voice settings."));
    } finally {
      configure.reset();
    }
  }

  async function runTest() {
    resetFeedback();
    try {
      const result = await test.mutateAsync();
      if (result.ok) setNotice(result.message);
      else setProblem(result.message);
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not test voice settings."));
    }
  }

  return (
    <form className="space-y-3" onChange={resetFeedback} onSubmit={(event) => {
      event.preventDefault();
      if (!busy) void save();
    }}>
      <fieldset disabled={busy} className="space-y-3">
        <legend className="text-[var(--text-secondary)]">Transcription for Quick Capture and chat voice notes</legend>
        <div className="flex flex-wrap gap-x-4 border-y border-[var(--line)]">
          {(Object.keys(modes) as VoiceMode[]).map((value) => (
            <label key={value} className="flex min-h-11 items-center gap-2 cursor-pointer">
              <input type="radio" name="voice-mode" checked={mode === value} onChange={() => {
                setDraft({ mode: value });
                setKey("");
                setReplace(false);
              }} />
              {modes[value]}
            </label>
          ))}
        </div>
        {mode === "local" && (
          <>
            <Field label="Binary path" htmlFor="voice-path">
              <Input id="voice-path" placeholder="whisper-cli" value={path}
                onChange={(e) => setDraft({ ...draft, whisper_path: e.target.value })} />
            </Field>
            <span className="inline-block rounded-full border border-[var(--line)] px-2 py-1 text-xs">
              {path.trim() !== (status.whisper_path ?? "") ? "Save to check this path"
                : status.whisper_detected ? "whisper-cli detected" : "whisper-cli not detected"}
            </span>
            <p>Audio stays on this computer and is deleted right after transcription.</p>
          </>
        )}
        {mode === "api" && (
          <>
            <Field label="Endpoint URL" htmlFor="voice-url">
              <Input id="voice-url" type="url" pattern="https://.+" placeholder={endpoint} value={url}
                onChange={(e) => setDraft({ ...draft, api_url: e.target.value })} />
            </Field>
            {status.api_key_set && (
              <div className="flex flex-wrap items-center gap-2">
                Key saved
                <Button size="sm" onClick={() => { setReplace(!replace); setKey(""); }}>
                  {replace ? "Cancel replacement" : "Replace key"}
                </Button>
                <Button size="sm" variant="ghost" onClick={() => void save(true)}>Clear key</Button>
              </div>
            )}
            {(!status.api_key_set || replace) && (
              <Field label="API key" htmlFor="voice-key">
                <Input id="voice-key" type="password" autoComplete="new-password"
                  value={key} onChange={(e) => setKey(e.target.value)} />
              </Field>
            )}
            <p>Audio is sent to your configured HTTPS endpoint for transcription, then deleted locally.</p>
          </>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <Button type="submit" variant="primary" size="sm">Save</Button>
          <Button size="sm" disabled={dirty} onClick={() => void runTest()}>
            {test.isPending ? "Testing…" : "Test setup"}
          </Button>
          {dirty && <span className="text-xs">Save changes before testing.</span>}
        </div>
      </fieldset>
      {notice && <p role="status">{notice}</p>}
      {problem && <p role="alert">{problem}</p>}
    </form>
  );
}
