import { readBlob } from "./attachmentUpload";

const RATE = 16_000;

/** Pack decoded channels into a canonical PCM RIFF file. No browser codecs needed on the host. */
export function encodeWav16kMono(channels: readonly Float32Array[], sampleRate: number): ArrayBuffer {
  const frames = channels[0]?.length ?? 0;
  if (!frames || channels.some((channel) => channel.length !== frames)) {
    throw new Error("The recording has no usable audio.");
  }
  if (!Number.isFinite(sampleRate) || sampleRate <= 0) throw new Error("Invalid audio sample rate.");

  const ratio = sampleRate / RATE;
  const count = Math.max(1, Math.round(frames / ratio));
  const buffer = new ArrayBuffer(44 + count * 2);
  const view = new DataView(buffer);
  function tag(offset: number, text: string) {
    for (let i = 0; i < text.length; i++) view.setUint8(offset + i, text.charCodeAt(i));
  }
  tag(0, "RIFF");
  view.setUint32(4, buffer.byteLength - 8, true);
  tag(8, "WAVE");
  tag(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, RATE, true);
  view.setUint32(28, RATE * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  tag(36, "data");
  view.setUint32(40, count * 2, true);

  function mono(index: number) {
    let sum = 0;
    for (const channel of channels) {
      const sample = channel[index]!;
      sum += Number.isNaN(sample) ? 0 : sample;
    }
    return sum / channels.length;
  }
  for (let i = 0; i < count; i++) {
    const start = i * ratio;
    const first = Math.floor(start);
    let value = 0;
    if (ratio > 1) {
      // Average the input interval, weighting partial frames at either edge.
      const end = Math.min(frames, (i + 1) * ratio);
      for (let j = first; j < end; j++) {
        value += mono(j) * (Math.min(end, j + 1) - Math.max(start, j));
      }
      value /= end - start;
    } else {
      const left = mono(first);
      value = left + (mono(Math.min(first + 1, frames - 1)) - left) * (start - first);
    }
    value = Math.max(-1, Math.min(1, value));
    view.setInt16(44 + i * 2, Math.round(value * (value < 0 ? 32768 : 32767)), true);
  }
  return buffer;
}

export async function decodeBlobToWav16kMono(blob: Blob, maxSeconds = 300): Promise<Blob> {
  if (typeof AudioContext === "undefined") throw new Error("This browser cannot convert recordings to WAV.");
  const context = new AudioContext();
  try {
    const audio = await context.decodeAudioData(await readBlob(blob));
    // Stop timers can run late and compressed recordings can include codec padding.
    const channels = Array.from({ length: audio.numberOfChannels }, (_, i) =>
      audio.getChannelData(i).subarray(0, audio.sampleRate * maxSeconds),
    );
    return new Blob([encodeWav16kMono(channels, audio.sampleRate)], { type: "audio/wav" });
  } finally {
    await context.close();
  }
}
