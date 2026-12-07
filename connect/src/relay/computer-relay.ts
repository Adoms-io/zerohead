import { DurableObject } from "cloudflare:workers";
import { utf8Encode } from "../crypto/encoding.js";
import type { Env } from "../env.js";
import { parsePositiveInt } from "../env.js";
import {
  decodeClosePayload,
  decodeRelayFrame,
  encodeClosePayload,
  encodeRelayFrame,
  findFreeConnId,
  RELAY_CLOSE,
  RELAY_MAX_CONN_ID,
  RELAY_MAX_FRAME_BYTES,
  RELAY_MAX_PAYLOAD_BYTES,
  RelayFrameType,
  sanitizeCloseCode,
} from "./framing.js";

interface ComputerAttachment {
  role: "computer";
  computerId: string;
  sessionId: string;
  /** The computer said it takes hook deliveries (PROTOCOL.md §12.4); only then are they sent. */
  hooks?: boolean;
  connectedAt: number;
  rateWindowStart: number;
  rateCount: number;
}

interface DeviceAttachment {
  role: "device";
  computerId: string;
  deviceId: string;
  connId: number;
  computerSessionId: string;
  connectedAt: number;
  rateWindowStart: number;
  rateCount: number;
  closeNotified?: boolean;
}

type SocketAttachment = ComputerAttachment | DeviceAttachment;

const DEFAULT_MAX_DEVICES = 16;
const DEFAULT_DEVICE_RATE_MAX = 120;
const DEFAULT_DEVICE_RATE_WINDOW_MS = 10_000;
const DEFAULT_COMPUTER_RATE_MAX = 600;
const DEFAULT_COMPUTER_RATE_WINDOW_MS = 10_000;
const DEFAULT_HOOK_QUEUE_MAX = 1000;
const DEFAULT_HOOK_QUEUE_TTL_MS = 72 * 60 * 60 * 1000;
const DEFAULT_HOOK_IN_FLIGHT = 16;

export class ComputerRelay extends DurableObject<Env> {
  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);

    // Answer application-level "ping" text frames with "pong" at the edge
    // without waking the hibernated Durable Object.
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));

    this.ctx.blockConcurrencyWhile(async () => {
      this.ctx.storage.sql.exec(`
        CREATE TABLE IF NOT EXISTS relay_meta (
          key TEXT PRIMARY KEY,
          value INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO relay_meta (key, value) VALUES ('next_conn_id', 1);
        CREATE TABLE IF NOT EXISTS hook_queue (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          sealed BLOB NOT NULL,
          received_at INTEGER NOT NULL,
          sent_session TEXT
        );
      `);
    });
  }

  private allocateConnId(): number | null {
    const row = this.ctx.storage.sql
      .exec<{ value: number }>(`SELECT value FROM relay_meta WHERE key = 'next_conn_id'`)
      .one();

    const maxConnId = Math.min(
      parsePositiveInt(this.env.RELAY_MAX_CONN_ID, RELAY_MAX_CONN_ID),
      RELAY_MAX_CONN_ID,
    );

    const liveIds = new Set<number>();
    for (const devWs of this.ctx.getWebSockets("device")) {
      const att = devWs.deserializeAttachment() as DeviceAttachment | null;
      if (att?.role === "device" && Number.isInteger(att.connId) && att.connId >= 1) {
        liveIds.add(att.connId);
      }
    }

    let start = row.value;
    while (true) {
      const allocation = findFreeConnId(start, liveIds, maxConnId);
      if (!allocation) {
        return null;
      }
      // Double-check against tag lookup so we never collide with a socket tagged `conn:<id>`.
      if (this.ctx.getWebSockets(`conn:${allocation.connId}`).length > 0) {
        liveIds.add(allocation.connId);
        start = allocation.next;
        continue;
      }
      this.ctx.storage.sql.exec(
        `UPDATE relay_meta SET value = ? WHERE key = 'next_conn_id'`,
        allocation.next,
      );
      return allocation.connId;
    }
  }

  private getActiveComputerSocket(): { ws: WebSocket; attachment: ComputerAttachment } | null {
    const sockets = this.ctx.getWebSockets("computer");
    for (let i = sockets.length - 1; i >= 0; i--) {
      const ws = sockets[i]!;
      const attachment = ws.deserializeAttachment() as ComputerAttachment | null;
      if (attachment?.role === "computer") {
        return { ws, attachment };
      }
    }
    return null;
  }

  private getComputerSocketBySession(sessionId: string): WebSocket | null {
    const sockets = this.ctx.getWebSockets(`csess:${sessionId}`);
    return sockets[0] ?? null;
  }

  private safeClose(ws: WebSocket, code: number, reason: string): void {
    try {
      ws.close(sanitizeCloseCode(code), reason);
    } catch {
      // Socket may already be closing or closed.
    }
  }

  private closeDevicesForSession(sessionId: string, code: number, reason: string): void {
    for (const devWs of this.ctx.getWebSockets("device")) {
      const att = devWs.deserializeAttachment() as DeviceAttachment | null;
      if (att?.role === "device" && att.computerSessionId === sessionId) {
        this.safeClose(devWs, code, reason);
      }
    }
  }

  private checkRateLimit(ws: WebSocket, att: SocketAttachment): boolean {
    const now = Date.now();
    const maxCount =
      att.role === "computer"
        ? parsePositiveInt(this.env.RELAY_COMPUTER_RATE_LIMIT_MAX, DEFAULT_COMPUTER_RATE_MAX)
        : parsePositiveInt(this.env.RELAY_DEVICE_RATE_LIMIT_MAX, DEFAULT_DEVICE_RATE_MAX);
    const windowMs =
      att.role === "computer"
        ? parsePositiveInt(
            this.env.RELAY_COMPUTER_RATE_LIMIT_WINDOW_MS,
            DEFAULT_COMPUTER_RATE_WINDOW_MS,
          )
        : parsePositiveInt(
            this.env.RELAY_DEVICE_RATE_LIMIT_WINDOW_MS,
            DEFAULT_DEVICE_RATE_WINDOW_MS,
          );

    if (now - att.rateWindowStart >= windowMs) {
      att.rateWindowStart = now;
      att.rateCount = 1;
    } else {
      att.rateCount += 1;
    }
    ws.serializeAttachment(att);
    return att.rateCount <= maxCount;
  }

  override async fetch(request: Request): Promise<Response> {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return new Response("Expected WebSocket upgrade", { status: 426 });
    }

    const role = request.headers.get("x-relay-role");
    const computerId = request.headers.get("x-relay-computer-id") ?? "";

    if (role === "computer") {
      return this.handleComputerConnect(computerId, request.headers.get("x-zerohead-hooks") === "1");
    }
    if (role === "device") {
      const deviceId = request.headers.get("x-relay-device-id") ?? "";
      return this.handleDeviceConnect(computerId, deviceId);
    }

    return new Response("Invalid relay role", { status: 400 });
  }

  private handleComputerConnect(computerId: string, hooks: boolean): Response {
    const newSessionId = crypto.randomUUID();

    // Replace any existing computer socket and close devices tied to the old session.
    for (const existingWs of this.ctx.getWebSockets("computer")) {
      const existingAtt = existingWs.deserializeAttachment() as ComputerAttachment | null;
      if (existingAtt?.sessionId) {
        this.closeDevicesForSession(
          existingAtt.sessionId,
          RELAY_CLOSE.COMPUTER_RECONNECTED.code,
          RELAY_CLOSE.COMPUTER_RECONNECTED.reason,
        );
      }
      this.safeClose(existingWs, RELAY_CLOSE.REPLACED.code, RELAY_CLOSE.REPLACED.reason);
    }

    const pair = new WebSocketPair();
    const client = pair[0];
    const server = pair[1];

    this.ctx.acceptWebSocket(server, ["computer", `csess:${newSessionId}`]);
    const attachment: ComputerAttachment = {
      role: "computer",
      computerId,
      sessionId: newSessionId,
      hooks,
      connectedAt: Date.now(),
      rateWindowStart: Date.now(),
      rateCount: 0,
    };
    server.serializeAttachment(attachment);

    // Everything handed to an earlier socket and not acknowledged is handed over again.
    this.ctx.storage.sql.exec(`UPDATE hook_queue SET sent_session = NULL`);
    if (hooks) this.pumpHooks();

    return new Response(null, { status: 101, webSocket: client });
  }

  private handleDeviceConnect(computerId: string, deviceId: string): Response {
    const pair = new WebSocketPair();
    const client = pair[0];
    const server = pair[1];

    const activeComputer = this.getActiveComputerSocket();
    if (!activeComputer) {
      server.accept();
      server.close(RELAY_CLOSE.COMPUTER_OFFLINE.code, RELAY_CLOSE.COMPUTER_OFFLINE.reason);
      return new Response(null, { status: 101, webSocket: client });
    }

    const maxDevices = parsePositiveInt(
      this.env.RELAY_MAX_DEVICES_PER_COMPUTER,
      DEFAULT_MAX_DEVICES,
    );
    const currentDeviceSockets = this.ctx.getWebSockets("device");
    if (currentDeviceSockets.length >= maxDevices) {
      server.accept();
      server.close(
        RELAY_CLOSE.TOO_MANY_CONNECTIONS.code,
        RELAY_CLOSE.TOO_MANY_CONNECTIONS.reason,
      );
      return new Response(null, { status: 101, webSocket: client });
    }

    const connId = this.allocateConnId();
    if (connId === null) {
      server.accept();
      server.close(
        RELAY_CLOSE.CONN_ID_EXHAUSTED.code,
        RELAY_CLOSE.CONN_ID_EXHAUSTED.reason,
      );
      return new Response(null, { status: 101, webSocket: client });
    }
    this.ctx.acceptWebSocket(server, ["device", `conn:${connId}`, `dev:${deviceId}`]);
    const attachment: DeviceAttachment = {
      role: "device",
      computerId,
      deviceId,
      connId,
      computerSessionId: activeComputer.attachment.sessionId,
      connectedAt: Date.now(),
      rateWindowStart: Date.now(),
      rateCount: 0,
    };
    server.serializeAttachment(attachment);

    try {
      activeComputer.ws.send(
        encodeRelayFrame(RelayFrameType.OPEN, connId, utf8Encode(deviceId)),
      );
    } catch {
      this.safeClose(
        server,
        RELAY_CLOSE.COMPUTER_OFFLINE.code,
        RELAY_CLOSE.COMPUTER_OFFLINE.reason,
      );
    }

    return new Response(null, { status: 101, webSocket: client });
  }

  override async webSocketMessage(
    ws: WebSocket,
    message: string | ArrayBuffer,
  ): Promise<void> {
    const att = ws.deserializeAttachment() as SocketAttachment | null;
    if (!att) {
      this.safeClose(ws, RELAY_CLOSE.PROTOCOL_ERROR.code, RELAY_CLOSE.PROTOCOL_ERROR.reason);
      return;
    }

    if (!this.checkRateLimit(ws, att)) {
      if (att.role === "device") {
        this.notifyComputerDeviceClosed(
          ws,
          att,
          RELAY_CLOSE.RATE_LIMITED.code,
          RELAY_CLOSE.RATE_LIMITED.reason,
        );
      } else {
        this.closeDevicesForSession(
          att.sessionId,
          RELAY_CLOSE.COMPUTER_OFFLINE.code,
          RELAY_CLOSE.COMPUTER_OFFLINE.reason,
        );
      }
      this.safeClose(ws, RELAY_CLOSE.RATE_LIMITED.code, RELAY_CLOSE.RATE_LIMITED.reason);
      return;
    }

    if (typeof message === "string") {
      // Auto-response handles "ping" -> "pong" before waking the DO.
      // Any other text frame violates the binary relay protocol.
      if (att.role === "device") {
        this.notifyComputerDeviceClosed(
          ws,
          att,
          RELAY_CLOSE.UNSUPPORTED_DATA.code,
          RELAY_CLOSE.UNSUPPORTED_DATA.reason,
        );
      } else {
        this.closeDevicesForSession(
          att.sessionId,
          RELAY_CLOSE.COMPUTER_OFFLINE.code,
          RELAY_CLOSE.COMPUTER_OFFLINE.reason,
        );
      }
      this.safeClose(
        ws,
        RELAY_CLOSE.UNSUPPORTED_DATA.code,
        RELAY_CLOSE.UNSUPPORTED_DATA.reason,
      );
      return;
    }

    if (att.role === "device") {
      this.handleDeviceMessage(ws, att, message);
    } else {
      this.handleComputerMessage(ws, att, message);
    }
  }

  private handleDeviceMessage(
    ws: WebSocket,
    att: DeviceAttachment,
    message: ArrayBuffer,
  ): void {
    if (message.byteLength > RELAY_MAX_PAYLOAD_BYTES) {
      this.notifyComputerDeviceClosed(
        ws,
        att,
        RELAY_CLOSE.MESSAGE_TOO_BIG.code,
        RELAY_CLOSE.MESSAGE_TOO_BIG.reason,
      );
      this.safeClose(
        ws,
        RELAY_CLOSE.MESSAGE_TOO_BIG.code,
        RELAY_CLOSE.MESSAGE_TOO_BIG.reason,
      );
      return;
    }

    const computerWs = this.getComputerSocketBySession(att.computerSessionId);
    if (!computerWs) {
      this.safeClose(
        ws,
        RELAY_CLOSE.COMPUTER_OFFLINE.code,
        RELAY_CLOSE.COMPUTER_OFFLINE.reason,
      );
      return;
    }

    try {
      computerWs.send(
        encodeRelayFrame(RelayFrameType.DATA, att.connId, new Uint8Array(message)),
      );
    } catch {
      this.safeClose(
        ws,
        RELAY_CLOSE.COMPUTER_OFFLINE.code,
        RELAY_CLOSE.COMPUTER_OFFLINE.reason,
      );
    }
  }

  private handleComputerMessage(
    ws: WebSocket,
    att: ComputerAttachment,
    message: ArrayBuffer,
  ): void {
    if (message.byteLength > RELAY_MAX_FRAME_BYTES) {
      this.closeDevicesForSession(
        att.sessionId,
        RELAY_CLOSE.COMPUTER_OFFLINE.code,
        RELAY_CLOSE.COMPUTER_OFFLINE.reason,
      );
      this.safeClose(
        ws,
        RELAY_CLOSE.MESSAGE_TOO_BIG.code,
        RELAY_CLOSE.MESSAGE_TOO_BIG.reason,
      );
      return;
    }

    let frame;
    try {
      frame = decodeRelayFrame(message);
    } catch {
      this.closeDevicesForSession(
        att.sessionId,
        RELAY_CLOSE.COMPUTER_OFFLINE.code,
        RELAY_CLOSE.COMPUTER_OFFLINE.reason,
      );
      this.safeClose(
        ws,
        RELAY_CLOSE.PROTOCOL_ERROR.code,
        RELAY_CLOSE.PROTOCOL_ERROR.reason,
      );
      return;
    }

    if (frame.type === RelayFrameType.HOOK_ACK) {
      this.ackHook(frame.connId, att.sessionId);
      return;
    }

    if (frame.type === RelayFrameType.OPEN || frame.type === RelayFrameType.HOOK) {
      this.closeDevicesForSession(
        att.sessionId,
        RELAY_CLOSE.COMPUTER_OFFLINE.code,
        RELAY_CLOSE.COMPUTER_OFFLINE.reason,
      );
      this.safeClose(
        ws,
        RELAY_CLOSE.PROTOCOL_ERROR.code,
        RELAY_CLOSE.PROTOCOL_ERROR.reason,
      );
      return;
    }

    const deviceWs = this.ctx.getWebSockets(`conn:${frame.connId}`)[0];
    if (!deviceWs) {
      // Device already disconnected; ignore stale in-flight frame from computer.
      return;
    }

    const deviceAtt = deviceWs.deserializeAttachment() as DeviceAttachment | null;
    if (!deviceAtt || deviceAtt.computerSessionId !== att.sessionId) {
      return;
    }

    if (frame.type === RelayFrameType.DATA) {
      try {
        deviceWs.send(frame.payload);
      } catch {
        this.safeClose(deviceWs, 1011, "send_failed");
      }
    } else if (frame.type === RelayFrameType.CLOSE) {
      const { code, reason } = decodeClosePayload(frame.payload);
      // Computer initiated this close; mark notified so webSocketClose does not echo CLOSE back.
      deviceAtt.closeNotified = true;
      deviceWs.serializeAttachment(deviceAtt);
      this.safeClose(deviceWs, code, reason);
    }
  }

  private notifyComputerDeviceClosed(
    deviceWs: WebSocket,
    att: DeviceAttachment,
    code: number,
    reason: string,
  ): void {
    if (att.closeNotified) return;
    att.closeNotified = true;
    try {
      deviceWs.serializeAttachment(att);
    } catch {
      // Socket may already be closed.
    }
    const computerWs = this.getComputerSocketBySession(att.computerSessionId);
    if (!computerWs) return;
    try {
      computerWs.send(
        encodeRelayFrame(RelayFrameType.CLOSE, att.connId, encodeClosePayload(code, reason)),
      );
    } catch {
      // Computer socket already closing.
    }
  }

  override async webSocketClose(
    ws: WebSocket,
    code: number,
    reason: string,
    _wasClean: boolean,
  ): Promise<void> {
    const att = ws.deserializeAttachment() as SocketAttachment | null;
    if (att?.role === "computer") {
      this.closeDevicesForSession(
        att.sessionId,
        RELAY_CLOSE.COMPUTER_OFFLINE.code,
        RELAY_CLOSE.COMPUTER_OFFLINE.reason,
      );
    } else if (att?.role === "device") {
      this.notifyComputerDeviceClosed(
        ws,
        att,
        code || 1000,
        reason || "",
      );
    }
    this.safeClose(ws, code || 1000, reason || "");
  }

  override async webSocketError(ws: WebSocket, _error: unknown): Promise<void> {
    const att = ws.deserializeAttachment() as SocketAttachment | null;
    if (att?.role === "computer") {
      this.closeDevicesForSession(
        att.sessionId,
        RELAY_CLOSE.COMPUTER_OFFLINE.code,
        RELAY_CLOSE.COMPUTER_OFFLINE.reason,
      );
    } else if (att?.role === "device") {
      this.notifyComputerDeviceClosed(
        ws,
        att,
        1011,
        "socket_error",
      );
    }
    this.safeClose(ws, 1011, "socket_error");
  }

  // --- Hook deliveries (PROTOCOL.md §12) ---
  // Only ciphertext is kept: the Worker seals each delivery to the computer before it gets here.

  private hookLimits() {
    return {
      max: parsePositiveInt(this.env.HOOK_QUEUE_MAX, DEFAULT_HOOK_QUEUE_MAX),
      ttlMs: parsePositiveInt(this.env.HOOK_QUEUE_TTL_MS, DEFAULT_HOOK_QUEUE_TTL_MS),
      inFlight: parsePositiveInt(this.env.HOOK_IN_FLIGHT, DEFAULT_HOOK_IN_FLIGHT),
    };
  }

  private purgeHooks(now: number): void {
    this.ctx.storage.sql.exec(
      `DELETE FROM hook_queue WHERE received_at < ?`,
      now - this.hookLimits().ttlMs,
    );
  }

  /** Queues one sealed delivery. `false` when the queue is full: the delivery is not kept. */
  async enqueueHook(sealed: Uint8Array, receivedAt: number): Promise<boolean> {
    this.purgeHooks(receivedAt);
    const { max, ttlMs } = this.hookLimits();
    const count = this.ctx.storage.sql
      .exec<{ n: number }>(`SELECT COUNT(*) AS n FROM hook_queue`)
      .one().n;
    if (count >= max) return false;
    this.ctx.storage.sql.exec(
      `INSERT INTO hook_queue (sealed, received_at) VALUES (?, ?)`,
      sealed,
      receivedAt,
    );
    if ((await this.ctx.storage.getAlarm()) === null) {
      await this.ctx.storage.setAlarm(receivedAt + ttlMs);
    }
    this.pumpHooks();
    return true;
  }

  /** How many deliveries wait (for tests and status). */
  async queuedHooks(): Promise<number> {
    return this.ctx.storage.sql.exec<{ n: number }>(`SELECT COUNT(*) AS n FROM hook_queue`).one()
      .n;
  }

  /** Drops every queued delivery: the computer turned its hook off or was unlinked. */
  async clearHooks(): Promise<void> {
    this.ctx.storage.sql.exec(`DELETE FROM hook_queue`);
  }

  override async alarm(): Promise<void> {
    const now = Date.now();
    this.purgeHooks(now);
    const oldest = this.ctx.storage.sql
      .exec<{ t: number | null }>(`SELECT MIN(received_at) AS t FROM hook_queue`)
      .one().t;
    if (oldest !== null) {
      await this.ctx.storage.setAlarm(oldest + this.hookLimits().ttlMs);
    }
  }

  /** Hands queued deliveries to the computer, at most `inFlight` unacknowledged at a time. */
  private pumpHooks(): void {
    const active = this.getActiveComputerSocket();
    if (!active?.attachment.hooks) return;
    const session = active.attachment.sessionId;
    const { inFlight } = this.hookLimits();
    const sent = this.ctx.storage.sql
      .exec<{ n: number }>(
        `SELECT COUNT(*) AS n FROM hook_queue WHERE sent_session = ?`,
        session,
      )
      .one().n;
    if (sent >= inFlight) return;
    const rows = this.ctx.storage.sql
      .exec<{ id: number; sealed: ArrayBuffer }>(
        `SELECT id, sealed FROM hook_queue WHERE sent_session IS NULL ORDER BY id LIMIT ?`,
        inFlight - sent,
      )
      .toArray();
    for (const row of rows) {
      try {
        active.ws.send(encodeRelayFrame(RelayFrameType.HOOK, row.id, new Uint8Array(row.sealed)));
      } catch {
        return;
      }
      this.ctx.storage.sql.exec(
        `UPDATE hook_queue SET sent_session = ? WHERE id = ?`,
        session,
        row.id,
      );
    }
  }

  /** The computer handled delivery `id`: it is removed, and the next one goes out. */
  private ackHook(id: number, session: string): void {
    const removed = this.ctx.storage.sql.exec(
      `DELETE FROM hook_queue WHERE id = ? AND sent_session = ?`,
      id,
      session,
    ).rowsWritten;
    if (removed > 0) this.pumpHooks();
  }

  async isComputerOnline(): Promise<boolean> {
    return this.getActiveComputerSocket() !== null;
  }

  async getStatus(): Promise<{ online: boolean; device_connections: number }> {
    const active = this.getActiveComputerSocket();
    if (!active) {
      return { online: false, device_connections: 0 };
    }
    let count = 0;
    for (const devWs of this.ctx.getWebSockets("device")) {
      const att = devWs.deserializeAttachment() as DeviceAttachment | null;
      if (att?.computerSessionId === active.attachment.sessionId) {
        count += 1;
      }
    }
    return { online: true, device_connections: count };
  }

  /**
   * Called when the computer is unlinked from the account.
   * Immediately closes the computer socket and all connected device sockets.
   */
  async unlink(): Promise<void> {
    this.ctx.storage.sql.exec(`DELETE FROM hook_queue`);
    for (const devWs of this.ctx.getWebSockets("device")) {
      this.safeClose(
        devWs,
        RELAY_CLOSE.COMPUTER_UNLINKED.code,
        RELAY_CLOSE.COMPUTER_UNLINKED.reason,
      );
    }
    for (const compWs of this.ctx.getWebSockets("computer")) {
      this.safeClose(
        compWs,
        RELAY_CLOSE.COMPUTER_UNLINKED.code,
        RELAY_CLOSE.COMPUTER_UNLINKED.reason,
      );
    }
  }

  /**
   * Called when a device is removed from the account.
   * Immediately closes all active sockets for that device and informs the computer.
   */
  async disconnectDevice(deviceId: string): Promise<void> {
    for (const devWs of this.ctx.getWebSockets(`dev:${deviceId}`)) {
      const att = devWs.deserializeAttachment() as DeviceAttachment | null;
      if (att?.role === "device") {
        this.notifyComputerDeviceClosed(
          devWs,
          att,
          RELAY_CLOSE.DEVICE_REMOVED.code,
          RELAY_CLOSE.DEVICE_REMOVED.reason,
        );
      }
      this.safeClose(
        devWs,
        RELAY_CLOSE.DEVICE_REMOVED.code,
        RELAY_CLOSE.DEVICE_REMOVED.reason,
      );
    }
  }
}
