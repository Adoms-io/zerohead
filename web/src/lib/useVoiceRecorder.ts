import { useEffect, useRef, useState } from "react";
import { useApi } from "../api/provider";
import type { CaptureAudioFinishResult, CompanyId, VoiceMode } from "../api/types";
import { MAX_CAPTURE_BYTES, uploadCaptureAudio } from "./captureUpload";
import { formatErrorMessage } from "./errors";
import { decodeBlobToWav16kMono } from "./wavEncode";

const UNVERIFIED = "could not verify audio duration; install ffprobe or ffmpeg, or send WAV/FLAC with known duration";
const TOO_LONG = "voice audio is too long (limit is 5 minutes)";
const FORMATS = ["audio/webm;codecs=opus", "audio/webm", "audio/mp4"];

type Phase = "idle" | "recording" | "processing";

function microphoneError(error: unknown) {
  if (error instanceof Error || error instanceof DOMException) {
    if (error.name === "NotAllowedError" || error.name === "SecurityError") {
      return "Microphone access was denied. Allow microphone access in your browser and try again.";
    }
    if (error.name === "NotFoundError") return "No microphone found. Connect a microphone and try again.";
  }
  return "Could not start the microphone. Check that it’s available and try again.";
}

export function useVoiceRecorder(
  companyId: CompanyId,
  mode: VoiceMode,
  onTranscript: (result: CaptureAudioFinishResult, duration: number) => void,
  remaining = 300,
) {
  const { client } = useApi();
  const [phase, setPhase] = useState<Phase>("idle");
  const [elapsed, setElapsed] = useState(0);
  const [progress, setProgress] = useState(0);
  const [label, setLabel] = useState("");
  const [error, setError] = useState("");
  const session = useRef<{ controller: AbortController; stop?: () => void } | null>(null);

  function cancel() {
    session.current?.controller.abort();
    session.current = null;
    setPhase("idle");
  }

  useEffect(() => {
    setPhase("idle");
    return () => {
      session.current?.controller.abort();
      session.current = null;
    };
  }, [companyId, client, mode]);

  async function start() {
    if (session.current || mode === "off" || remaining <= 0) return;
    if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined" ||
        (mode === "local" && typeof AudioContext === "undefined")) {
      setError("This browser can’t record in this mode. Use a supported browser on HTTPS or localhost.");
      return;
    }
    const controller = new AbortController();
    const { signal } = controller;
    session.current = { controller };
    setError("");
    setElapsed(0);
    setProgress(0);
    setLabel("Waiting for microphone access…");
    setPhase("processing");

    function fail(message: string) {
      if (signal.aborted) return;
      cancel();
      setError(message);
    }

    async function transcribe(blob: Blob, duration: number) {
      if (!blob.size) throw new Error("The recording was empty. Try recording again.");
      let finishing = false;
      const upload = (audio: Blob) => {
        signal.throwIfAborted();
        setLabel("Uploading…");
        setProgress(0);
        return uploadCaptureAudio({
          client, companyId, audio, duration, signal,
          onProgress(sent, total) {
            if (signal.aborted) return;
            setProgress(sent / total);
            finishing = sent === total;
            if (finishing) setLabel("Transcribing…");
          },
        });
      };
      if (mode === "local") {
        const wav = await decodeBlobToWav16kMono(blob, remaining).catch(() => null);
        if (!wav) throw new Error("This browser couldn’t convert the recording to WAV. Try a different browser.");
        return upload(wav);
      }
      try {
        return await upload(blob);
      } catch (err) {
        if (signal.aborted || !finishing || !(err instanceof Error)) throw err;
        if (err.message !== UNVERIFIED && err.message !== TOO_LONG) throw err;
        // Only retry a rejected duration check. Never repeat an ambiguous transcription request.
        setLabel("Converting to WAV…");
        const wav = await decodeBlobToWav16kMono(blob, remaining).catch(() => null);
        if (signal.aborted || !wav || wav.size > MAX_CAPTURE_BYTES) throw err;
        return upload(wav);
      }
    }

    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      const release = () => stream.getTracks().forEach((track) => track.stop());
      if (signal.aborted) return release();
      signal.addEventListener("abort", release, { once: true });
      const mimeType = FORMATS.find((type) => MediaRecorder.isTypeSupported?.(type));
      const recorder = new MediaRecorder(stream, mimeType ? { mimeType } : undefined);
      const parts: Blob[] = [];
      recorder.ondataavailable = ({ data }) => {
        if (!signal.aborted && data.size) parts.push(data);
      };
      recorder.onerror = () => fail("Recording stopped unexpectedly. Check your microphone and try again.");
      const started = Date.now();
      const seconds = () => Math.min(remaining, Math.floor((Date.now() - started) / 1000));
      let duration = 0;
      function finish() {
        window.clearInterval(timer);
        if (duration) return;
        duration = Math.max(1, seconds());
        setPhase("processing");
        setLabel("Preparing recording…");
        signal.removeEventListener("abort", release);
        release();
      }
      function stop() {
        if (signal.aborted || duration) return;
        if (recorder.state !== "inactive") recorder.stop();
        finish();
      }
      recorder.onstop = async () => {
        if (signal.aborted) return;
        finish();
        const blob = new Blob(parts, { type: recorder.mimeType || parts[0]?.type || mimeType });
        try {
          const result = await transcribe(blob, duration);
          if (signal.aborted) return;
          if (!result.transcript.trim()) return fail("No speech detected. Try recording again.");
          onTranscript(result, result.duration_s ?? duration);
          session.current = null;
          setPhase("idle");
        } catch (err) {
          fail(formatErrorMessage(err, "Could not transcribe the recording. Try again."));
        }
      };
      session.current!.stop = stop;
      const timer = window.setInterval(() => {
        setElapsed(seconds());
        if (seconds() >= remaining) stop();
      }, 250);
      signal.addEventListener("abort", () => {
        window.clearInterval(timer);
        if (recorder.state !== "inactive") recorder.stop();
      }, { once: true });
      recorder.start();
      setPhase("recording");
    } catch (err) {
      fail(microphoneError(err));
    }
  }

  return { phase, elapsed, label, progress, error, start, stop: () => session.current?.stop?.(), cancel };
}
