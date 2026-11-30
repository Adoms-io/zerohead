import type { WebSocketLike } from "../api/ws";
import { SyntheticClose } from "../api/problems";
import { DeviceClosed, DeviceRequestError } from "./device";
import { FramingError, MessageAssembler, splitMessage } from "./framing";

/** The part of a device channel this file uses (connect/device `DeviceChannel`). */
export interface RelayChannel {
  send(message: Uint8Array): Promise<void>;
  receive(): Promise<Uint8Array>;
  close(): void;
}

/** Opens a channel to the chosen computer. A new access pass is fetched for every call. */
export type RelayConnector = () => Promise<RelayChannel>;

export interface PacerOptions {
  /**
   * Frames allowed in any `windowMs`. The relay closes a device at 120 per fixed 10 s, counted on
   * arrival: frames held up on the way can land in the next window together with the following
   * burst, so two windows' worth must fit under 120 with the handshake frame too: 2 × 59 + 1.
   */
  maxFrames?: number;
  windowMs?: number;
  now?: () => number;
  sleep?: (ms: number) => Promise<void>;
}

/**
 * Holds frames back so a screen that asks for a lot at once is spread over time instead of
 * getting the session closed (`4009`). Shared by every message sent on a channel.
 */
export class FramePacer {
  private readonly stamps: number[] = [];
  private readonly maxFrames: number;
  private readonly windowMs: number;
  private readonly now: () => number;
  private readonly sleep: (ms: number) => Promise<void>;

  constructor(options: PacerOptions = {}) {
    this.maxFrames = options.maxFrames ?? 59;
    this.windowMs = options.windowMs ?? 10_000;
    this.now = options.now ?? Date.now;
    this.sleep = options.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  }

  /** Counts a frame that was sent without waiting (the handshake, which the library sends itself). */
  record(): void {
    this.stamps.push(this.now());
  }

  /** Resolves when one more frame may be sent, and counts it. */
  async take(): Promise<void> {
    for (;;) {
      const now = this.now();
      while (this.stamps.length > 0 && this.stamps[0]! <= now - this.windowMs) this.stamps.shift();
      if (this.stamps.length < this.maxFrames) {
        this.stamps.push(now);
        return;
      }
      await this.sleep(Math.max(1, this.stamps[0]! + this.windowMs - now));
    }
  }
}

/** What a failed attempt to open a channel is called, as a close code (see `SyntheticClose`). */
export function closeOf(error: unknown): { code: number; reason: string } {
  if (error instanceof DeviceClosed) return { code: error.code, reason: error.reason };
  if (error instanceof DeviceRequestError) {
    if (error.status === 401) return { code: SyntheticClose.signedOut, reason: error.code };
    if (error.code === "device_not_found" || error.code === "device_not_registered") {
      return { code: SyntheticClose.deviceNotFound, reason: error.code };
    }
    if (error.code === "computer_not_found") {
      return { code: SyntheticClose.computerNotFound, reason: error.code };
    }
    return { code: SyntheticClose.serviceError, reason: error.code };
  }
  // `fetch` itself failed: no network, or the service is unreachable.
  return { code: SyntheticClose.network, reason: "network" };
}

/**
 * The encrypted channel, shaped like a WebSocket carrying text, so the one API client (`ws.ts`)
 * connects through it without a second copy of its logic. It opens when the handshake has been
 * sent (the computer does not acknowledge it), splits each text message into channel messages,
 * paces them, and joins what the computer sends. A close, the service's refusal to open one, or
 * a malformed message ends it with a close code the client turns into a state.
 */
export class RelaySocket implements WebSocketLike {
  readyState = 0;
  onopen: ((event: unknown) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;

  private channel: RelayChannel | null = null;
  private ended = false;
  private writing: Promise<void> = Promise.resolve();
  private readonly assembler = new MessageAssembler();

  constructor(
    connect: RelayConnector,
    private readonly pacer: FramePacer = new FramePacer(),
  ) {
    void this.open(connect);
  }

  private async open(connect: RelayConnector): Promise<void> {
    let channel: RelayChannel;
    try {
      channel = await connect();
    } catch (error) {
      this.end(closeOf(error));
      return;
    }
    if (this.ended) {
      // Closed while it was opening: nothing was sent that matters, and nobody listens.
      channel.close();
      return;
    }
    this.channel = channel;
    // The handshake frame went out when the channel opened, and the relay counts it.
    this.pacer.record();
    this.readyState = 1;
    this.onopen?.({});
    void this.pump(channel);
  }

  /** Delivers what arrives, in order, until the channel ends. */
  private async pump(channel: RelayChannel): Promise<void> {
    for (;;) {
      let message: Uint8Array;
      try {
        message = await channel.receive();
      } catch (error) {
        this.end(closeOf(error));
        return;
      }
      if (this.ended) return;
      let text: string | null;
      try {
        text = this.assembler.push(message);
      } catch (error) {
        if (!(error instanceof FramingError)) throw error;
        channel.close();
        this.end({ code: 1003, reason: "unsupported_data" });
        return;
      }
      if (text !== null) this.onmessage?.({ data: text });
    }
  }

  send(data: string): void {
    const channel = this.channel;
    if (this.ended || !channel) throw new Error("The channel is not open.");
    const messages = splitMessage(data);
    // One writer, in order: the frames of one message stay together and messages never overtake.
    this.writing = this.writing.then(async () => {
      for (const message of messages) {
        await this.pacer.take();
        if (this.ended) return;
        await channel.send(message);
      }
    });
    // A refused write ends the channel, which is reported through `receive`.
    this.writing = this.writing.catch(() => undefined);
  }

  close(): void {
    if (this.ended) return;
    this.ended = true;
    this.readyState = 3;
    this.channel?.close();
  }

  private end(end: { code: number; reason: string }): void {
    if (this.ended) return;
    this.ended = true;
    this.readyState = 3;
    this.onclose?.({ code: end.code, reason: end.reason });
  }
}
