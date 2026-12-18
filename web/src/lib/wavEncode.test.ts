import { afterEach, describe, expect, it, vi } from "vitest";
import { decodeBlobToWav16kMono, encodeWav16kMono } from "./wavEncode";

afterEach(() => vi.unstubAllGlobals());

describe("16 kHz mono WAV", () => {
  it("writes one standard PCM format chunk and the exact RIFF and data sizes", () => {
    const file = encodeWav16kMono([new Float32Array(48_000)], 48_000);
    const view = new DataView(file);
    const tag = (offset: number) => String.fromCharCode(...new Uint8Array(file, offset, 4));
    expect([0, 8, 12, 36].map(tag)).toEqual(["RIFF", "WAVE", "fmt ", "data"]);
    expect(file.byteLength).toBe(32_044);
    expect([4, 16, 24, 28, 40].map((at) => view.getUint32(at, true)))
      .toEqual([32_036, 16, 16_000, 32_000, 32_000]);
    expect([20, 22, 32, 34].map((at) => view.getUint16(at, true))).toEqual([1, 1, 2, 16]);
  });

  it("averages 48 kHz input and mixes channels before clamping to signed PCM", () => {
    const left = Float32Array.of(1, 1, 1, 0, 0, 0, -3, -3, -3, 4, 4, 4);
    const right = Float32Array.of(-1, -1, -1, 1, 1, 1, 0, 0, 0, 0, 0, 0);
    const view = new DataView(encodeWav16kMono([left, right], 48_000));
    expect([44, 46, 48, 50].map((at) => view.getInt16(at, true))).toEqual([0, 16384, -32768, 32767]);
    const box = new DataView(encodeWav16kMono([Float32Array.of(1, 0, -1)], 48_000));
    expect(box.getInt16(44, true)).toBe(0);
  });

  it("interpolates lower rates and rejects empty recordings", () => {
    const file = encodeWav16kMono([Float32Array.of(0, 1)], 8000);
    expect(new DataView(file).getInt16(46, true)).toBe(16384);
    expect(() => encodeWav16kMono([], 16000)).toThrow(/no usable audio/);
    expect(() => encodeWav16kMono([new Float32Array()], 16000)).toThrow(/no usable audio/);
  });

  it("treats NaN as silence without losing adjacent samples", () => {
    const pcm = new DataView(encodeWav16kMono([Float32Array.of(1, NaN, -1)], 16_000));
    expect([44, 46, 48].map((at) => pcm.getInt16(at, true))).toEqual([32767, 0, -32768]);
  });

  it.each([undefined, 2])("trims decoded audio to the available seconds (%s)", async (maxSeconds) => {
    vi.stubGlobal("AudioContext", class {
      close = vi.fn();
      decodeAudioData = vi.fn().mockResolvedValue({
        sampleRate: 16_000, numberOfChannels: 1,
        getChannelData: () => new Float32Array(16_000 * (maxSeconds ?? 300) + 8000),
      });
    });
    const wav = await decodeBlobToWav16kMono(new Blob(["audio"]), maxSeconds);
    expect(wav.size).toBe(44 + 32_000 * (maxSeconds ?? 300));
  });

  it("closes the audio context on decoder failure", async () => {
    const close = vi.fn();
    vi.stubGlobal("AudioContext", class {
      close = close;
      decodeAudioData = vi.fn().mockRejectedValue(new Error("bad codec"));
    });
    await expect(decodeBlobToWav16kMono(new Blob(["bad"]))).rejects.toThrow("bad codec");
    expect(close).toHaveBeenCalledOnce();
  });
});
