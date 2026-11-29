/**
 * A recording proxy for the end-to-end run. The device and the computer reach
 * the service only through it, so it sees every HTTP body and every WebSocket
 * frame that enters or leaves the service, and it can alter a frame the way a
 * hostile relay could.
 */
import http from "node:http";
import type { AddressInfo } from "node:net";
import type { Duplex } from "node:stream";
import { WebSocket, WebSocketServer, type RawData } from "ws";

/** Every request the run itself makes carries this header; the proxy strips it. */
export const HARNESS_HEADER = "x-interop-harness";

export interface HttpRecord {
  /** `computer` is anything that did not carry the harness header. */
  from: "harness" | "computer";
  method: string;
  path: string;
  status: number;
  requestBody: Buffer;
  responseBody: Buffer;
}

export interface FrameRecord {
  socket: "device" | "computer";
  direction: "to-service" | "from-service";
  binary: boolean;
  /** The bytes as the service received or sent them. */
  data: Buffer;
}

export interface CloseRecord {
  socket: "device" | "computer";
  by: "client" | "service";
  code: number;
  reason: string;
}

const HOP_HEADERS = new Set([
  "host",
  "connection",
  "upgrade",
  "content-length",
  "transfer-encoding",
  "content-encoding",
  "accept-encoding",
  "keep-alive",
  HARNESS_HEADER,
]);

function forwardHeaders(incoming: http.IncomingHttpHeaders): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [name, value] of Object.entries(incoming)) {
    if (value === undefined || HOP_HEADERS.has(name) || name.startsWith("sec-websocket-")) continue;
    out[name] = Array.isArray(value) ? value.join(", ") : value;
  }
  return out;
}

function toBuffer(data: RawData): Buffer {
  if (Array.isArray(data)) return Buffer.concat(data);
  return data instanceof ArrayBuffer ? Buffer.from(data) : data;
}

/** Close codes a WebSocket endpoint is allowed to send. */
function sendable(code: number): boolean {
  return (code >= 1000 && code <= 1014 && ![1004, 1005, 1006].includes(code)) || code >= 3000;
}

export class RecordingProxy {
  readonly requests: HttpRecord[] = [];
  readonly frames: FrameRecord[] = [];
  readonly closes: CloseRecord[] = [];
  /** Requests the proxy itself could not forward. A healthy run has none. */
  readonly errors: string[] = [];
  /**
   * One-shot. Called for each frame; the first time it returns bytes, those
   * bytes go on the wire instead and the hook is cleared.
   */
  tamper: ((frame: FrameRecord) => Buffer | null) | null = null;

  private readonly server = http.createServer((req, res) => void this.forward(req, res));
  private readonly sockets = new WebSocketServer({ noServer: true, maxPayload: 2 * 1024 * 1024 });
  private readonly open = new Set<WebSocket>();

  constructor(private readonly upstreamPort: number) {
    this.server.on("upgrade", (req, socket, head) => this.upgrade(req, socket, head));
    // A real edge keeps an idle connection far longer than Node's default 5 seconds.
    this.server.keepAliveTimeout = 120_000;
  }

  async listen(): Promise<number> {
    await new Promise<void>((resolve) => this.server.listen(0, "127.0.0.1", resolve));
    return (this.server.address() as AddressInfo).port;
  }

  async close(): Promise<void> {
    for (const socket of this.open) socket.terminate();
    this.server.closeAllConnections();
    await new Promise((resolve) => this.server.close(resolve));
  }

  private async forward(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    const chunks: Buffer[] = [];
    for await (const chunk of req) chunks.push(chunk as Buffer);
    const requestBody = Buffer.concat(chunks);
    const method = req.method ?? "GET";
    try {
      const upstream = await fetch(`http://127.0.0.1:${this.upstreamPort}${req.url}`, {
        method,
        headers: forwardHeaders(req.headers),
        redirect: "manual",
        ...(method === "GET" || method === "HEAD" ? {} : { body: requestBody }),
      });
      const responseBody = Buffer.from(await upstream.arrayBuffer());
      this.requests.push({
        from: req.headers[HARNESS_HEADER] ? "harness" : "computer",
        method,
        path: req.url ?? "",
        status: upstream.status,
        requestBody,
        responseBody,
      });
      upstream.headers.forEach((value, name) => {
        if (!HOP_HEADERS.has(name) && name !== "set-cookie") res.setHeader(name, value);
      });
      const cookies = upstream.headers.getSetCookie();
      if (cookies.length > 0) res.setHeader("set-cookie", cookies);
      res.writeHead(upstream.status).end(responseBody);
    } catch (err) {
      const cause = err instanceof Error && err.cause ? ` (${String(err.cause)})` : "";
      this.errors.push(`${method} ${req.url}: ${String(err)}${cause}`);
      res.writeHead(502).end(String(err));
    }
  }

  private upgrade(req: http.IncomingMessage, socket: Duplex, head: Buffer): void {
    const path = req.url ?? "";
    const role = path.startsWith("/v1/relay/device/") ? "device" : "computer";
    const record = (status: number, responseBody = Buffer.alloc(0)) =>
      this.requests.push({
        from: req.headers[HARNESS_HEADER] ? "harness" : "computer",
        method: "GET",
        path,
        status,
        requestBody: Buffer.alloc(0),
        responseBody,
      });
    const upstream = new WebSocket(`ws://127.0.0.1:${this.upstreamPort}${path}`, {
      headers: forwardHeaders(req.headers),
      perMessageDeflate: false,
      maxPayload: 2 * 1024 * 1024,
    });
    upstream.once("error", () => socket.destroy());
    // The service refused the upgrade: hand its answer back unchanged.
    upstream.once("unexpected-response", (_request, response) => {
      const chunks: Buffer[] = [];
      response.on("data", (chunk: Buffer) => chunks.push(chunk));
      response.on("end", () => {
        const body = Buffer.concat(chunks);
        record(response.statusCode ?? 502, body);
        socket.end(
          `HTTP/1.1 ${response.statusCode} ${response.statusMessage}\r\n` +
            `content-type: ${response.headers["content-type"] ?? "text/plain"}\r\n` +
            `content-length: ${body.length}\r\nconnection: close\r\n\r\n` +
            body.toString("latin1"),
          "latin1",
        );
      });
    });
    upstream.once("open", () => {
      record(101);
      this.sockets.handleUpgrade(req, socket, head, (client) => {
        this.pipe(client, upstream, role, "to-service");
        this.pipe(upstream, client, role, "from-service");
      });
    });
  }

  private pipe(
    from: WebSocket,
    to: WebSocket,
    socket: FrameRecord["socket"],
    direction: FrameRecord["direction"],
  ): void {
    this.open.add(from);
    from.on("message", (raw, binary) => {
      const frame: FrameRecord = { socket, direction, binary, data: toBuffer(raw) };
      const altered = this.tamper?.(frame) ?? null;
      if (altered) this.tamper = null;
      // Record what the service itself handled: after tampering on the way in,
      // before tampering on the way out.
      this.frames.push(direction === "to-service" && altered ? { ...frame, data: altered } : frame);
      if (to.readyState === WebSocket.OPEN) to.send(altered ?? frame.data, { binary });
    });
    from.on("close", (code, reason) => {
      this.open.delete(from);
      this.closes.push({
        socket,
        by: direction === "to-service" ? "client" : "service",
        code,
        reason: reason.toString(),
      });
      if (to.readyState !== WebSocket.OPEN) return;
      if (sendable(code)) to.close(code, reason);
      else to.terminate();
    });
    from.on("error", () => to.terminate());
  }
}
