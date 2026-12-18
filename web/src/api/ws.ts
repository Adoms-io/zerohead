import { ApiError } from "./types";
import { isMutatingMethod } from "./methodKinds";
import { classifyClose, problemOf } from "./problems";
import { readServerInfo, versionProblem } from "./serverInfo";
import type { ServerInfo } from "./serverInfo";
import type { Problem, RetryClass } from "./problems";
import type {
  CompanyId,
  ConnectionState,
  Device,
  EventFrame,
  InstallEventFrame,
  JsonValue,
  MethodName,
  MethodParams,
  MethodResult,
  NoParamMethod,
  RemoteBinding,
  RemoteId,
  Request as RpcRequest,
  Response as RpcResponse,
} from "./types";

export interface WebSocketLike {
  readonly readyState: number;
  onopen: ((event: unknown) => void) | null;
  onclose: ((event: unknown) => void) | null;
  onerror: ((event: unknown) => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  send(data: string): void;
  close(code?: number, reason?: string): void;
}

export type WebSocketFactory = (url: string) => WebSocketLike;

/**
 * The second way to connect: through the Connect relay. There is no token and no `auth.login`:
 * the computer has verified the session before it reaches the request loop, and the first
 * request, `connect.status`, shows that it is being served.
 */
export interface RelayOptions {
  /** This device's ID at the Connect service, to find its own entry in `devices.list`. */
  deviceId: string;
  /**
   * The name it was registered under. The computer learns it from the service a moment after the
   * first session, and calls the device "Connect device" until then; this device knows better.
   */
  deviceName?: string;
  /**
   * Requests waiting for an answer at one time. The computer closes a session that has more than
   * 32 waiting, so the default stays well under that; the rest wait here, unsent.
   */
  maxInFlight?: number;
  /** The most one channel message carries; a request over it is sent as several and counts for each. */
  frameBytes?: number;
}

export interface ZeroheadClientOptions {
  url?: string;
  relay?: RelayOptions;
  /** Binds this `/ws` connection to a remembered computer (`auth.login { token, remote_id }`). */
  remoteId?: RemoteId;
  /** Caps in-flight requests in channel messages (defaults to 16 when `relay` or `remoteId` is set). */
  maxInFlight?: number;
  /** The most one channel message carries when proxied; defaults to 1,048,551 B. */
  frameBytes?: number;
  createSocket?: WebSocketFactory;
  baseReconnectMs?: number;
  maxReconnectMs?: number;
  requestTimeoutMs?: number;
  livenessTimeoutMs?: number;
  stableConnectionMs?: number;
  jitterRatio?: number;
  random?: () => number;
  /** Replaces the clock for `retryAt` (tests). */
  now?: () => number;
}

export interface ConnectionSnapshot {
  state: ConnectionState;
  device: Device | null;
  lastError: string | null;
  reconnectAttempt: number;
  lastConnectedAt: number | null;
  /** Through Connect or a local proxy: why the computer cannot be reached, while it cannot. */
  problem: Problem | null;
  /** When the next attempt starts (Unix ms), while one is scheduled. */
  retryAt: number | null;
  /** What the computer said about its version in its first answer. */
  server: ServerInfo | null;
  /** When bound to a remembered computer, what `auth.login` said about that remote. */
  remote: RemoteBinding | null;
}

interface PendingCall {
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
  method: string;
  /** How many channel messages the request takes, which is what the computer counts. */
  weight: number;
}

interface QueuedCall {
  method: string;
  params: unknown;
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

const WS_OPEN = 1;
/** Well under the 32 the computer allows (crates/server `connect`), and the relay's pacing. */
const DEFAULT_MAX_IN_FLIGHT = 16;
const DEFAULT_FRAME_BYTES = 1_048_551;
/** A pass the computer would not take is tried again this many times, quickly, before the app stops. */
const MAX_PASS_RETRIES = 2;

/** Reconnect waits by retry class: first wait, last wait. */
const BACKOFF: Record<Exclude<RetryClass, "never">, [number, number]> = {
  normal: [500, 15_000],
  slow: [5_000, 60_000],
  limit: [15_000, 120_000],
};

function buildSocketLossError(method: string, reason: string): ApiError {
  if (isMutatingMethod(method)) {
    return new ApiError({
      code: "internal",
      message:
        "Connection lost while sending your request. Your change may have been saved — check the latest state before retrying.",
    });
  }
  return new ApiError({
    code: "internal",
    message: `Connection lost (${reason}).`,
  });
}

function buildTimeoutError(method: string): ApiError {
  if (isMutatingMethod(method)) {
    return new ApiError({
      code: "internal",
      message: `Request ${method} timed out. Your change may have been saved — check the latest state before retrying.`,
    });
  }
  return new ApiError({
    code: "internal",
    message: `Request ${method} timed out.`,
  });
}

export function defaultWebSocketUrl(): string {
  if (typeof window === "undefined") {
    return "ws://127.0.0.1:4747/ws";
  }
  const protocol = window.location.protocol === "https:" ? "wss:" : "ws:";
  return `${protocol}//${window.location.host}/ws`;
}

export class ZeroheadClient {
  private readonly url: string;
  private readonly relay: RelayOptions | null;
  private readonly remoteId: RemoteId | null;
  private readonly maxInFlight: number;
  private readonly frameBytes: number;
  private readonly createSocket: WebSocketFactory;
  private readonly baseReconnectMs: number;
  private readonly maxReconnectMs: number;
  private readonly requestTimeoutMs: number;
  private readonly livenessTimeoutMs: number;
  private readonly stableConnectionMs: number;
  private readonly jitterRatio: number;
  private readonly random: () => number;
  private readonly now: () => number;

  private token: string | null = null;
  /** Through the relay there is no token: this says the owner wants a connection. */
  private relayWanted = false;
  private socket: WebSocketLike | null = null;
  private shouldReconnect = false;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private stableTimer: ReturnType<typeof setTimeout> | null = null;
  private livenessCheckPromise: Promise<boolean> | null = null;
  private nextId = 0;

  private pending = new Map<string, PendingCall>();
  /**
   * Requests whose time ran out. The computer may still answer, so they keep their place in the
   * count of requests waiting there until it does or the socket ends.
   */
  private orphans = new Map<string, number>();
  private passRetries = 0;
  /** Requests not sent yet: waiting for the connection, or for a free place under the cap. */
  private waitingForAuth: QueuedCall[] = [];
  private subscribedCompanies = new Set<CompanyId>();

  private stateListeners = new Set<(snapshot: ConnectionSnapshot) => void>();
  private eventListeners = new Set<(frame: EventFrame) => void>();
  private installListeners = new Set<(frame: InstallEventFrame) => void>();
  private reconnectListeners = new Set<() => void>();
  private outcomeUnknownListeners = new Set<() => void>();
  private hasConnectedOnce = false;
  private currentReconnectAttempt = 0;

  private snapshot: ConnectionSnapshot = {
    state: "unpaired",
    device: null,
    lastError: null,
    reconnectAttempt: 0,
    lastConnectedAt: null,
    problem: null,
    retryAt: null,
    server: null,
    remote: null,
  };

  constructor(options: ZeroheadClientOptions = {}) {
    this.url = options.url ?? defaultWebSocketUrl();
    this.relay = options.relay ?? null;
    this.remoteId = options.remoteId ?? null;
    const proxied = this.relay !== null || this.remoteId !== null;
    this.maxInFlight = proxied
      ? (options.relay?.maxInFlight ?? options.maxInFlight ?? DEFAULT_MAX_IN_FLIGHT)
      : Number.POSITIVE_INFINITY;
    this.frameBytes = options.relay?.frameBytes ?? options.frameBytes ?? DEFAULT_FRAME_BYTES;
    this.createSocket =
      options.createSocket ??
      ((wsUrl: string) => new WebSocket(wsUrl) as unknown as WebSocketLike);
    this.baseReconnectMs = options.baseReconnectMs ?? BACKOFF.normal[0];
    this.maxReconnectMs = options.maxReconnectMs ?? BACKOFF.normal[1];
    this.requestTimeoutMs = options.requestTimeoutMs ?? 20_000;
    this.livenessTimeoutMs = options.livenessTimeoutMs ?? 3_000;
    this.stableConnectionMs = options.stableConnectionMs ?? 5_000;
    this.jitterRatio = options.jitterRatio ?? 0.25;
    this.random = options.random ?? Math.random;
    this.now = options.now ?? Date.now;
  }

  private get isProxied(): boolean {
    return this.relay !== null || this.remoteId !== null;
  }

  getRemoteId(): RemoteId | null {
    return this.remoteId;
  }

  /** Creates a sibling client bound to a remembered remote computer through the same local `/ws`. */
  createRemote(remoteId: RemoteId): ZeroheadClient {
    return new ZeroheadClient({
      url: this.url,
      remoteId,
      createSocket: this.createSocket,
      baseReconnectMs: this.baseReconnectMs,
      maxReconnectMs: this.maxReconnectMs,
      requestTimeoutMs: this.requestTimeoutMs,
      livenessTimeoutMs: this.livenessTimeoutMs,
      stableConnectionMs: this.stableConnectionMs,
      jitterRatio: this.jitterRatio,
      random: this.random,
      now: this.now,
    });
  }

  getSnapshot(): ConnectionSnapshot {
    return this.snapshot;
  }

  getUrl(): string {
    return this.url;
  }

  onStateChange(listener: (snapshot: ConnectionSnapshot) => void): () => void {
    this.stateListeners.add(listener);
    return () => {
      this.stateListeners.delete(listener);
    };
  }

  onEvent(listener: (frame: EventFrame) => void): () => void {
    this.eventListeners.add(listener);
    return () => {
      this.eventListeners.delete(listener);
    };
  }

  /** Events about the whole install (`connect.changed`), which have no company. */
  onInstallEvent(listener: (frame: InstallEventFrame) => void): () => void {
    this.installListeners.add(listener);
    return () => {
      this.installListeners.delete(listener);
    };
  }

  onReconnect(listener: () => void): () => void {
    this.reconnectListeners.add(listener);
    return () => {
      this.reconnectListeners.delete(listener);
    };
  }

  /**
   * A request that changes something got no answer, so nobody knows whether it was applied. The
   * app reloads what it shows. The request is never sent again.
   */
  onOutcomeUnknown(listener: () => void): () => void {
    this.outcomeUnknownListeners.add(listener);
    return () => {
      this.outcomeUnknownListeners.delete(listener);
    };
  }

  /** Whether there is something to connect with: a token, or, through the relay, the owner's wish. */
  private get wantsConnection(): boolean {
    return this.relay ? this.relayWanted : this.token !== null;
  }

  connect(token: string): void {
    this.token = token;
    this.start();
  }

  /** Through the relay: connect, signed in by the verified session. */
  connectRelay(): void {
    if (!this.relay) throw new Error("This client was not made for the relay.");
    this.relayWanted = true;
    this.start();
  }

  private start(): void {
    this.passRetries = 0;
    this.shouldReconnect = true;
    this.currentReconnectAttempt = 0;
    this.clearReconnectTimer();
    this.clearStableTimer();
    this.closeSocketOnly();
    this.updateSnapshot({
      state: "connecting",
      lastError: null,
      reconnectAttempt: 0,
      problem: null,
      retryAt: null,
    });
    this.openSocket();
  }

  disconnect(nextState: "unpaired" | "disconnected" = "disconnected"): void {
    this.shouldReconnect = false;
    this.currentReconnectAttempt = 0;
    this.clearReconnectTimer();
    this.clearStableTimer();
    if (nextState === "unpaired") {
      this.token = null;
      this.relayWanted = false;
      this.subscribedCompanies.clear();
      this.hasConnectedOnce = false;
    }
    this.closeSocketOnly();
    const reason =
      nextState === "unpaired"
        ? new ApiError({ code: "unauthenticated", message: "Device is not paired." })
        : new ApiError({ code: "internal", message: "Disconnected from server." });
    this.rejectAllInFlight(reason);
    this.updateSnapshot({
      state: nextState,
      device: nextState === "unpaired" ? null : this.snapshot.device,
      lastError: null,
      reconnectAttempt: 0,
      problem: null,
      retryAt: null,
    });
  }

  /** The owner asks to try again. It also lifts a stop (`blocked`). */
  reconnectNow(): void {
    if (!this.wantsConnection) return;
    this.passRetries = 0;
    this.shouldReconnect = true;
    this.currentReconnectAttempt = 0;
    this.clearReconnectTimer();
    this.clearStableTimer();
    this.closeSocketOnly();
    this.rejectPendingOnLoss("Reconnecting");
    this.updateSnapshot({
      state: "connecting",
      lastError: null,
      reconnectAttempt: 0,
      problem: null,
      retryAt: null,
    });
    this.openSocket();
  }

  /**
   * Probes whether the active connection can still answer a cheap RPC.
   * Reconnects immediately if disconnected or unresponsive.
   */
  checkLiveness(timeoutMs = this.livenessTimeoutMs): Promise<boolean> {
    if (!this.wantsConnection) return Promise.resolve(false);
    const { state } = this.snapshot;
    // A stop is lifted only by the owner (`reconnectNow`), never by the page becoming visible.
    if (state === "unpaired" || state === "revoked" || state === "blocked") {
      return Promise.resolve(false);
    }
    if (state === "reconnecting" || state === "disconnected") {
      // Waiting out a slow retry (an offline computer) is not cut short by a focus event.
      if (this.snapshot.problem && this.snapshot.problem.retry !== "normal") {
        return Promise.resolve(false);
      }
      this.reconnectNow();
      return Promise.resolve(false);
    }
    if (state !== "connected") {
      return Promise.resolve(false);
    }

    const ws = this.socket;
    if (!ws || ws.readyState !== WS_OPEN) {
      this.reconnectNow();
      return Promise.resolve(false);
    }

    if (this.livenessCheckPromise) {
      return this.livenessCheckPromise;
    }

    const probe = this.sendFrame("devices.list", undefined, ws, timeoutMs)
      .then(() => this.socket === ws && this.snapshot.state === "connected")
      .catch(() => {
        if (this.socket === ws) {
          const currentState = this.snapshot.state;
          if (
            currentState !== "revoked" &&
            currentState !== "unpaired" &&
            currentState !== "blocked"
          ) {
            this.closeSocketOnly();
            this.rejectPendingOnLoss("Connection unresponsive");
            this.reconnectNow();
          }
        }
        return false;
      })
      .finally(() => {
        if (this.livenessCheckPromise === probe) {
          this.livenessCheckPromise = null;
        }
      });

    this.livenessCheckPromise = probe;
    return probe;
  }

  subscribeCompany(companyId: CompanyId): void {
    if (this.subscribedCompanies.has(companyId)) return;
    this.subscribedCompanies.add(companyId);
    if (this.snapshot.state === "connected") {
      void this.rpc("events.subscribe", { company_id: companyId }).catch(() => {
        // Ignore if company no longer exists or socket drops mid-flight
      });
    }
  }

  unsubscribeCompany(companyId: CompanyId): void {
    if (!this.subscribedCompanies.has(companyId)) return;
    this.subscribedCompanies.delete(companyId);
    if (this.snapshot.state === "connected") {
      void this.rpc("events.unsubscribe", { company_id: companyId }).catch(() => {
        // Ignore on disconnect
      });
    }
  }

  rpc<M extends NoParamMethod>(method: M): Promise<MethodResult<M>>;
  rpc<M extends Exclude<MethodName, NoParamMethod>>(
    method: M,
    params: MethodParams<M>,
  ): Promise<MethodResult<M>>;
  rpc<M extends MethodName>(
    method: M,
    params?: MethodParams<M>,
  ): Promise<MethodResult<M>> {
    if (this.snapshot.state === "unpaired" || this.snapshot.state === "revoked") {
      return Promise.reject(
        new ApiError({
          code: "unauthenticated",
          message:
            this.snapshot.state === "revoked"
              ? "This device was revoked. Pair again to continue."
              : "Device is not paired.",
        }),
      );
    }
    if (this.snapshot.state === "blocked") {
      return Promise.reject(
        new ApiError({
          code: "internal",
          message: this.snapshot.problem?.title ?? "The computer cannot be reached.",
        }),
      );
    }

    if (
      this.snapshot.state === "connected" &&
      this.socket?.readyState === WS_OPEN &&
      this.waitingForAuth.length === 0 &&
      this.fits(this.weigh(method, params))
    ) {
      return this.sendFrame(method, params) as Promise<MethodResult<M>>;
    }

    return this.queueCall(method, params) as Promise<MethodResult<M>>;
  }

  /** Holds a request until the connection is up and there is room under the cap. Nothing is sent yet. */
  private queueCall(method: string, params: unknown, front = false): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        const index = this.waitingForAuth.findIndex((entry) => entry.timer === timer);
        if (index !== -1) {
          this.waitingForAuth.splice(index, 1);
        }
        reject(
          new ApiError({
            code: "internal",
            message: `Could not reach the server in time to send ${method}. Your request was not sent.`,
          }),
        );
      }, this.requestTimeoutMs);

      const call = { method, params, resolve, reject, timer };
      if (front) this.waitingForAuth.unshift(call);
      else this.waitingForAuth.push(call);
    });
  }

  /** How many channel messages a request takes: the computer counts those, not requests. */
  private weigh(method: string, params: unknown): number {
    if (!this.isProxied) return 1;
    const text = JSON.stringify({ id: String(this.nextId + 1), method, params });
    // UTF-8 takes at most 3 bytes for a UTF-16 unit, so a short text cannot be over one frame.
    if (text.length * 3 <= this.frameBytes) return 1;
    return Math.max(1, Math.ceil(new TextEncoder().encode(text).length / this.frameBytes));
  }

  /** Requests the computer may still be working on, or has not answered, in channel messages. */
  private inFlight(): number {
    let total = 0;
    for (const call of this.pending.values()) total += call.weight;
    for (const weight of this.orphans.values()) total += weight;
    return total;
  }

  /** Room for one more request of this weight. A request heavier than the cap goes alone, never starved. */
  private fits(weight: number): boolean {
    const used = this.inFlight();
    return used === 0 || used + weight <= this.maxInFlight;
  }

  /** Sends what waited, in order, while the connection is up and there is room under the cap. */
  private flushQueue(): void {
    const ws = this.socket;
    while (
      this.waitingForAuth.length > 0 &&
      this.snapshot.state === "connected" &&
      ws &&
      ws.readyState === WS_OPEN &&
      this.fits(this.weigh(this.waitingForAuth[0]!.method, this.waitingForAuth[0]!.params))
    ) {
      const item = this.waitingForAuth.shift()!;
      clearTimeout(item.timer);
      this.sendFrame(item.method, item.params, ws).then(item.resolve, item.reject);
    }
  }

  private openSocket(): void {
    if (!this.wantsConnection) return;

    let ws: WebSocketLike;
    try {
      ws = this.createSocket(this.url);
    } catch (error) {
      const message = error instanceof Error ? error.message : "Could not open WebSocket";
      this.handleSocketLoss(message);
      return;
    }
    this.socket = ws;

    ws.onopen = () => {
      if (this.socket !== ws || !this.wantsConnection) return;
      this.updateSnapshot({ state: "authenticating", lastError: null });
      if (this.relay) this.verifySession(ws, this.relay);
      else if (this.token) this.authenticate(ws, this.token);
    };

    ws.onmessage = (event) => {
      if (this.socket !== ws) return;
      if (typeof event.data !== "string") return;
      this.handleMessage(event.data);
    };

    ws.onerror = () => {
      // onclose handles cleanup and reconnect scheduling
    };

    ws.onclose = (event) => {
      if (this.socket !== ws) return;
      this.socket = null;
      const { code, reason } = (event ?? {}) as { code?: unknown; reason?: unknown };
      if (this.isProxied && typeof code === "number") {
        this.handleRelayClose(code, typeof reason === "string" ? reason : "");
      } else {
        this.handleSocketLoss("Connection closed");
      }
    };
  }

  private authenticate(ws: WebSocketLike, token: string): void {
    const params = this.remoteId ? { token, remote_id: this.remoteId } : { token };
    this.sendFrame("auth.login", params, ws)
      .then((result) => {
        if (this.socket !== ws) return;
        const login = result as MethodResult<"auth.login">;
        if (this.remoteId) {
          const remote = login.remote ?? null;
          this.updateSnapshot({ remote });
          // Local proxy entered proxy mode after Message 0; verifySession reads the remote's own
          // ServerInfo and Device record, and checks version compatibility.
          this.verifySession(ws, { deviceId: remote?.connect_device_id ?? "" });
          return;
        }
        this.becomeConnected(ws, login.device, readServerInfo(login));
      })
      .catch((error: unknown) => {
        if (this.socket !== ws) return;
        if (error instanceof ApiError && error.code === "unauthenticated") {
          this.handleRevoked(error.message);
          return;
        }
        if (this.remoteId && error instanceof ApiError && error.code === "not_found") {
          this.stop(problemOf("device_removed"));
          return;
        }
        const message = error instanceof Error ? error.message : "Authentication failed";
        this.closeSocketOnly();
        this.handleSocketLoss(message);
      });
  }

  /**
   * Through the relay the computer has already verified this session, and says nothing about it
   * (connect/PROTOCOL.md §9.3): a refusal arrives as a close. So the session counts as open
   * once the computer answers a first request. Those two requests are also what the app shows
   * first, and they find this device's own entry in the computer's device list.
   */
  private verifySession(ws: WebSocketLike, relay: RelayOptions): void {
    Promise.all([this.sendFrame("connect.status", undefined, ws), this.sendFrame("devices.list", undefined, ws)])
      .then(([status, listed]) => {
        if (this.socket !== ws) return;
        // The computer's first answer says which version it is. Too old for this app, or this app
        // too old for it: stop and say which side to update, rather than failing screen by screen.
        const server = readServerInfo(status);
        const mismatch = versionProblem(server);
        if (mismatch) {
          this.updateSnapshot({ server });
          this.stop(problemOf(mismatch));
          return;
        }
        const devices = (listed as MethodResult<"devices.list">).devices;
        const found = relay.deviceId
          ? devices.find((device) => device.connect_device_id === relay.deviceId)
          : undefined;
        this.becomeConnected(ws, found ? { ...found, name: relay.deviceName ?? found.name } : null, server);
      })
      .catch((error: unknown) => {
        if (this.socket !== ws) return;
        if (error instanceof ApiError && error.code === "unauthenticated") {
          this.stop(problemOf("refused"));
          return;
        }
        // A refusal shows up as a close, which `handleRelayClose` handles; anything else retries.
        const message = error instanceof Error ? error.message : "The computer did not answer";
        this.closeSocketOnly();
        this.handleSocketLoss(message);
      });
  }

  private becomeConnected(ws: WebSocketLike, device: Device | null, server: ServerInfo): void {
    const wasReconnect = this.hasConnectedOnce;
    this.hasConnectedOnce = true;
    this.passRetries = 0;

    this.updateSnapshot({
      state: "connected",
      device,
      lastError: null,
      lastConnectedAt: this.now(),
      problem: null,
      retryAt: null,
      server,
    });

    // Only reset the reconnect backoff counter once the socket stays healthy
    this.clearStableTimer();
    if (this.currentReconnectAttempt > 0) {
      this.stableTimer = setTimeout(() => {
        this.stableTimer = null;
        if (this.socket === ws && this.snapshot.state === "connected") {
          this.currentReconnectAttempt = 0;
          this.updateSnapshot({ reconnectAttempt: 0 });
        }
      }, this.stableConnectionMs);
    }

    // Re-subscribe to all active companies first
    // They go through the same queue as every request, at the front, so they obey the cap too.
    const subscriptions = Array.from(this.subscribedCompanies).reverse();
    for (const companyId of subscriptions) {
      void this.queueCall("events.subscribe", { company_id: companyId }, true).catch(() => {
        // Company may no longer exist
      });
    }

    // Flush any requests queued while connecting/authenticating
    this.flushQueue();

    if (wasReconnect) {
      for (const listener of this.reconnectListeners) {
        listener();
      }
    }
  }

  private sendFrame(
    method: string,
    params?: unknown,
    explicitSocket?: WebSocketLike,
    timeoutMs?: number,
  ): Promise<unknown> {
    const ws = explicitSocket ?? this.socket;
    if (!ws || ws.readyState !== WS_OPEN) {
      return Promise.reject(
        new ApiError({ code: "internal", message: "Socket is not open." }),
      );
    }

    this.nextId += 1;
    const id = String(this.nextId);
    const frame: RpcRequest =
      params === undefined
        ? { id, method }
        : { id, method, params: params as JsonValue };
    const weight = this.weigh(method, params);
    // Local transcription can run for two minutes before the server times out.
    const requestTimeout = method === "capture.audio_finish"
      ? Math.max(this.requestTimeoutMs, 130_000)
      : this.requestTimeoutMs;

    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        // The computer may still answer, and may still be working on it.
        if (this.socket === ws) this.orphans.set(id, weight);
        if (isMutatingMethod(method)) this.notifyOutcomeUnknown();
        reject(buildTimeoutError(method));
        this.flushQueue();
      }, timeoutMs ?? requestTimeout);

      this.pending.set(id, { resolve, reject, timer, method, weight });
      try {
        ws.send(JSON.stringify(frame));
      } catch (error) {
        clearTimeout(timer);
        this.pending.delete(id);
        reject(
          new ApiError({
            code: "internal",
            message: error instanceof Error ? error.message : "Failed to send request.",
          }),
        );
      }
    });
  }

  private notifyOutcomeUnknown(): void {
    for (const listener of this.outcomeUnknownListeners) listener();
  }

  private handleMessage(raw: string): void {
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return;
    }
    // One envelope, or a batch: an array of envelopes handled in order, each as if it had arrived
    // alone. The computer sends a batch when several answers or events wait for the same session.
    // A handler that ends the connection ends the batch too.
    if (Array.isArray(parsed)) {
      const socket = this.socket;
      for (const envelope of parsed) {
        if (this.socket !== socket) return;
        this.handleEnvelope(envelope);
      }
      return;
    }
    this.handleEnvelope(parsed);
  }

  private handleEnvelope(parsed: unknown): void {
    if (!parsed || typeof parsed !== "object") return;

    if ("event" in parsed && "seq" in parsed) {
      if ("company_id" in parsed) {
        const eventFrame = parsed as EventFrame;
        for (const listener of this.eventListeners) {
          listener(eventFrame);
        }
      } else {
        // An event about the whole install, such as `connect.changed`.
        const installFrame = parsed as InstallEventFrame;
        for (const listener of this.installListeners) {
          listener(installFrame);
        }
      }
      return;
    }

    if ("id" in parsed && "ok" in parsed) {
      const response = parsed as RpcResponse;
      if (this.orphans.delete(response.id)) {
        // Too late for whoever asked, but it frees the place.
        this.flushQueue();
        return;
      }
      const pending = this.pending.get(response.id);
      if (!pending) return;
      clearTimeout(pending.timer);
      this.pending.delete(response.id);

      if (response.ok) {
        pending.resolve(response.result);
      } else {
        const apiError = new ApiError(response.error);
        pending.reject(apiError);
        if (apiError.code === "unauthenticated" && pending.method !== "auth.login") {
          // Through the relay or a local proxy there is no local pairing to redo: the remote
          // computer says this device is no longer one of its devices (refused or revoked).
          if (this.isProxied) this.stop(problemOf("refused"));
          else this.handleRevoked(apiError.message);
        }
      }
      this.flushQueue();
    }
  }

  private handleRevoked(message: string): void {
    this.shouldReconnect = false;
    this.currentReconnectAttempt = 0;
    this.clearReconnectTimer();
    this.clearStableTimer();
    this.closeSocketOnly();
    const error = new ApiError({ code: "unauthenticated", message });
    this.rejectAllInFlight(error);
    this.updateSnapshot({
      state: "revoked",
      device: null,
      lastError: message,
      reconnectAttempt: 0,
      problem: null,
      retryAt: null,
    });
  }

  /** Stops reconnecting until the owner acts, and says why. */
  private stop(problem: Problem): void {
    this.shouldReconnect = false;
    this.currentReconnectAttempt = 0;
    this.clearReconnectTimer();
    this.clearStableTimer();
    this.closeSocketOnly();
    this.rejectAllInFlight(new ApiError({ code: "internal", message: problem.title }));
    this.updateSnapshot({
      state: "blocked",
      lastError: problem.title,
      reconnectAttempt: 0,
      problem,
      retryAt: null,
    });
  }

  /** The relay socket closed, or never opened: say why, and retry only if that makes sense. */
  private handleRelayClose(code: number, reason: string): void {
    let problem = classifyClose(code, reason);
    if (problem.kind === "pass_rejected") {
      // A pass the computer would not take: a fresh one, a short wait, at most twice. The reasons
      // are mostly passing (a restart, a late handshake); a computer whose clock is off never accepts.
      if (this.passRetries >= MAX_PASS_RETRIES) problem = problemOf("pass_not_accepted");
      else this.passRetries += 1;
    }
    if (problem.retry === "never") {
      this.clearStableTimer();
      this.rejectPendingOnLoss(problem.title);
      this.stop(problem);
      return;
    }
    this.handleSocketLoss(problem.title, problem);
  }

  private handleSocketLoss(reason: string, problem: Problem | null = null): void {
    this.clearStableTimer();
    // Reject requests that were already sent over the dead socket
    this.rejectPendingOnLoss(reason);

    if (!this.shouldReconnect || !this.wantsConnection) {
      if (this.snapshot.state !== "unpaired" && this.snapshot.state !== "revoked") {
        this.updateSnapshot({ state: "disconnected", lastError: reason });
      }
      return;
    }

    const attempt = this.currentReconnectAttempt + 1;
    this.currentReconnectAttempt = attempt;
    const delay = this.backoff(
      attempt,
      problem && problem.retry !== "never" ? problem.retry : "normal",
    );

    this.updateSnapshot({
      state: "reconnecting",
      lastError: reason,
      reconnectAttempt: attempt,
      problem,
      retryAt: this.now() + delay,
    });

    this.clearReconnectTimer();
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      if (!this.shouldReconnect || !this.wantsConnection) return;
      this.updateSnapshot({ state: "connecting", retryAt: null });
      this.openSocket();
    }, delay);
  }

  private backoff(attempt: number, retry: Exclude<RetryClass, "never">): number {
    // The classes scale with the configured first wait, so tests can use short ones.
    const scale = this.baseReconnectMs / BACKOFF.normal[0];
    const [first, last] = BACKOFF[retry];
    const base = Math.min(first * scale * Math.pow(2, attempt - 1), retry === "normal" ? this.maxReconnectMs : last * scale);
    const jitter = base * this.jitterRatio * this.random();
    return Math.max(0, Math.round(base - jitter));
  }

  private rejectPendingOnLoss(reason: string): void {
    this.orphans.clear();
    for (const [id, pending] of this.pending.entries()) {
      clearTimeout(pending.timer);
      this.pending.delete(id);
      pending.reject(buildSocketLossError(pending.method, reason));
    }
  }

  private closeSocketOnly(): void {
    const ws = this.socket;
    this.socket = null;
    if (!ws) return;
    ws.onopen = null;
    ws.onclose = null;
    ws.onerror = null;
    ws.onmessage = null;
    try {
      ws.close();
    } catch {
      // Ignore close errors
    }
  }

  private rejectAllInFlight(error: Error): void {
    this.orphans.clear();
    for (const [id, pending] of this.pending.entries()) {
      clearTimeout(pending.timer);
      this.pending.delete(id);
      pending.reject(error);
    }
    const queued = this.waitingForAuth.splice(0, this.waitingForAuth.length);
    for (const item of queued) {
      clearTimeout(item.timer);
      item.reject(error);
    }
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private clearStableTimer(): void {
    if (this.stableTimer !== null) {
      clearTimeout(this.stableTimer);
      this.stableTimer = null;
    }
  }

  private updateSnapshot(partial: Partial<ConnectionSnapshot>): void {
    this.snapshot = { ...this.snapshot, ...partial };
    for (const listener of this.stateListeners) {
      listener(this.snapshot);
    }
  }
}
