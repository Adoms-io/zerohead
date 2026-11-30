import { DeviceClosed } from "../hosted/device";
import { MAX_PIECE_BYTES } from "../hosted/framing";
import type { RelayChannel } from "../hosted/relaySocket";

/** A channel the test drives: what the app sends is recorded, what the computer sends is queued. */
export class FakeChannel implements RelayChannel {
  sent: Uint8Array[] = [];
  closedByApp = false;
  private inbox: Uint8Array[] = [];
  private waiter: { resolve: (m: Uint8Array) => void; reject: (e: unknown) => void } | null = null;
  private end: DeviceClosed | null = null;

  async send(message: Uint8Array): Promise<void> {
    if (this.end) throw this.end;
    this.sent.push(message);
  }

  receive(): Promise<Uint8Array> {
    const next = this.inbox.shift();
    if (next) return Promise.resolve(next);
    if (this.end) return Promise.reject(this.end);
    return new Promise((resolve, reject) => {
      this.waiter = { resolve, reject };
    });
  }

  close(): void {
    this.closedByApp = true;
  }

  /** The computer sends a message (framed, in as many pieces as it takes; it may be larger than a request can be). */
  deliver(text: string): void {
    const bytes = new TextEncoder().encode(text);
    const pieces: Uint8Array[] = [];
    let offset = 0;
    do {
      const piece = bytes.subarray(offset, offset + MAX_PIECE_BYTES);
      offset += piece.length;
      const message = new Uint8Array(piece.length + 1);
      message[0] = offset >= bytes.length ? 0 : 1;
      message.set(piece, 1);
      pieces.push(message);
    } while (offset < bytes.length);
    for (const piece of pieces) {
      if (this.waiter) {
        const { resolve } = this.waiter;
        this.waiter = null;
        resolve(piece);
      } else this.inbox.push(piece);
    }
  }

  deliverRaw(message: Uint8Array): void {
    if (this.waiter) {
      const { resolve } = this.waiter;
      this.waiter = null;
      resolve(message);
    } else this.inbox.push(message);
  }

  /** The channel ends, after everything delivered so far has been read. */
  finish(code: number, reason = ""): void {
    this.end = new DeviceClosed(code, reason);
    if (this.waiter && this.inbox.length === 0) {
      const { reject } = this.waiter;
      this.waiter = null;
      reject(this.end);
    }
  }
}

