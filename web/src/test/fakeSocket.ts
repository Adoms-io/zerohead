import type { WebSocketLike } from "../api/ws";

export interface SentFrame {
  id: string;
  method: string;
  params?: Record<string, unknown>;
}

export class FakeWebSocket implements WebSocketLike {
  readyState = 0; // CONNECTING
  onopen: ((event: unknown) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  sent: SentFrame[] = [];
  closed = false;

  onSend?: (frame: SentFrame, ws: FakeWebSocket) => void;

  send(data: string): void {
    const frame = JSON.parse(data) as SentFrame;
    this.sent.push(frame);
    this.onSend?.(frame, this);
  }

  close(): void {
    this.closed = true;
    this.readyState = 3; // CLOSED
  }

  triggerOpen(): void {
    this.readyState = 1; // OPEN
    this.onopen?.({});
  }

  triggerMessage(frame: unknown): void {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }

  triggerRawMessage(raw: string): void {
    this.onmessage?.({ data: raw });
  }

  triggerClose(event: { code?: number; reason?: string } = {}): void {
    this.readyState = 3;
    this.onclose?.(event);
  }

  replyOk(id: string, result: unknown): void {
    this.triggerMessage({ id, ok: true, result });
  }

  replyError(id: string, code: string, message: string): void {
    this.triggerMessage({ id, ok: false, error: { code, message } });
  }
}

export const SAMPLE_DEVICE = {
  id: "dev-1",
  name: "Phone",
  created_at: 1000,
  last_seen_at: 2000,
};
