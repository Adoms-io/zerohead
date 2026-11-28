import { ApiError } from "./types";
import type {
  CompanyId,
  ConnectionState,
  Device,
  EventFrame,
  JsonValue,
  MethodName,
  MethodParams,
  MethodResult,
  NoParamMethod,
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

export interface ZeroheadClientOptions {
  url?: string;
  createSocket?: WebSocketFactory;
  baseReconnectMs?: number;
  maxReconnectMs?: number;
  requestTimeoutMs?: number;
  livenessTimeoutMs?: number;
  stableConnectionMs?: number;
  jitterRatio?: number;
  random?: () => number;
}

export interface ConnectionSnapshot {
  state: ConnectionState;
  device: Device | null;
  lastError: string | null;
  reconnectAttempt: number;
  lastConnectedAt: number | null;
}

interface PendingCall {
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
  method: string;
}

interface QueuedCall {
  method: string;
  params: unknown;
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

const WS_OPEN = 1;

const MUTATING_METHODS = new Set<string>([
  "companies.create",
  "companies.update",
  "projects.create",
  "projects.update",
  "agents.create",
  "agents.update",
  "agents.run_now",
  "tasks.create",
  "tasks.update",
  "tasks.comment",
  "runs.cancel",
  "devices.revoke",
]);

function isMutatingMethod(method: string): boolean {
  return MUTATING_METHODS.has(method);
}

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
  private readonly createSocket: WebSocketFactory;
  private readonly baseReconnectMs: number;
  private readonly maxReconnectMs: number;
  private readonly requestTimeoutMs: number;
  private readonly livenessTimeoutMs: number;
  private readonly stableConnectionMs: number;
  private readonly jitterRatio: number;
  private readonly random: () => number;

  private token: string | null = null;
  private socket: WebSocketLike | null = null;
  private shouldReconnect = false;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private stableTimer: ReturnType<typeof setTimeout> | null = null;
  private livenessCheckPromise: Promise<boolean> | null = null;
  private nextId = 0;

  private pending = new Map<string, PendingCall>();
  private waitingForAuth: QueuedCall[] = [];
  private subscribedCompanies = new Set<CompanyId>();

  private stateListeners = new Set<(snapshot: ConnectionSnapshot) => void>();
  private eventListeners = new Set<(frame: EventFrame) => void>();
  private reconnectListeners = new Set<() => void>();
  private hasConnectedOnce = false;
  private currentReconnectAttempt = 0;

  private snapshot: ConnectionSnapshot = {
    state: "unpaired",
    device: null,
    lastError: null,
    reconnectAttempt: 0,
    lastConnectedAt: null,
  };

  constructor(options: ZeroheadClientOptions = {}) {
    this.url = options.url ?? defaultWebSocketUrl();
    this.createSocket =
      options.createSocket ??
      ((wsUrl: string) => new WebSocket(wsUrl) as unknown as WebSocketLike);
    this.baseReconnectMs = options.baseReconnectMs ?? 500;
    this.maxReconnectMs = options.maxReconnectMs ?? 15_000;
    this.requestTimeoutMs = options.requestTimeoutMs ?? 20_000;
    this.livenessTimeoutMs = options.livenessTimeoutMs ?? 3_000;
    this.stableConnectionMs = options.stableConnectionMs ?? 5_000;
    this.jitterRatio = options.jitterRatio ?? 0.25;
    this.random = options.random ?? Math.random;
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

  onReconnect(listener: () => void): () => void {
    this.reconnectListeners.add(listener);
    return () => {
      this.reconnectListeners.delete(listener);
    };
  }

  connect(token: string): void {
    this.token = token;
    this.shouldReconnect = true;
    this.currentReconnectAttempt = 0;
    this.clearReconnectTimer();
    this.clearStableTimer();
    this.closeSocketOnly();
    this.updateSnapshot({
      state: "connecting",
      lastError: null,
      reconnectAttempt: 0,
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
    });
  }

  reconnectNow(): void {
    if (!this.token) return;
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
    });
    this.openSocket();
  }

  /**
   * Probes whether the active connection can still answer a cheap RPC.
   * Reconnects immediately if disconnected or unresponsive.
   */
  checkLiveness(timeoutMs = this.livenessTimeoutMs): Promise<boolean> {
    if (!this.token) return Promise.resolve(false);
    const { state } = this.snapshot;
    if (state === "unpaired" || state === "revoked") {
      return Promise.resolve(false);
    }
    if (state === "reconnecting" || state === "disconnected") {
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
          if (currentState !== "revoked" && currentState !== "unpaired") {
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

    if (this.snapshot.state === "connected" && this.socket?.readyState === WS_OPEN) {
      return this.sendFrame(method, params) as Promise<MethodResult<M>>;
    }

    return new Promise<MethodResult<M>>((resolve, reject) => {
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

      this.waitingForAuth.push({
        method,
        params,
        resolve: resolve as (value: unknown) => void,
        reject,
        timer,
      });
    });
  }

  private openSocket(): void {
    if (!this.token) return;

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
      if (this.socket !== ws || !this.token) return;
      this.updateSnapshot({ state: "authenticating", lastError: null });
      this.authenticate(ws, this.token);
    };

    ws.onmessage = (event) => {
      if (this.socket !== ws) return;
      if (typeof event.data !== "string") return;
      this.handleMessage(event.data);
    };

    ws.onerror = () => {
      // onclose handles cleanup and reconnect scheduling
    };

    ws.onclose = () => {
      if (this.socket !== ws) return;
      this.socket = null;
      this.handleSocketLoss("Connection closed");
    };
  }

  private authenticate(ws: WebSocketLike, token: string): void {
    this.sendFrame("auth.login", { token }, ws)
      .then((result) => {
        if (this.socket !== ws) return;
        const login = result as MethodResult<"auth.login">;
        const wasReconnect = this.hasConnectedOnce;
        this.hasConnectedOnce = true;

        this.updateSnapshot({
          state: "connected",
          device: login.device,
          lastError: null,
          lastConnectedAt: Date.now(),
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
        const subscriptions = Array.from(this.subscribedCompanies);
        for (const companyId of subscriptions) {
          void this.sendFrame("events.subscribe", { company_id: companyId }, ws).catch(
            () => {
              // Company may no longer exist
            },
          );
        }

        // Flush any requests queued while connecting/authenticating
        const queued = this.waitingForAuth.splice(0, this.waitingForAuth.length);
        for (const item of queued) {
          clearTimeout(item.timer);
          this.sendFrame(item.method, item.params, ws).then(item.resolve, item.reject);
        }

        if (wasReconnect) {
          for (const listener of this.reconnectListeners) {
            listener();
          }
        }
      })
      .catch((error: unknown) => {
        if (this.socket !== ws) return;
        if (error instanceof ApiError && error.code === "unauthenticated") {
          this.handleRevoked(error.message);
          return;
        }
        const message = error instanceof Error ? error.message : "Authentication failed";
        this.closeSocketOnly();
        this.handleSocketLoss(message);
      });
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

    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(buildTimeoutError(method));
      }, timeoutMs ?? this.requestTimeoutMs);

      this.pending.set(id, { resolve, reject, timer, method });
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

  private handleMessage(raw: string): void {
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      return;
    }
    if (!parsed || typeof parsed !== "object") return;

    if ("event" in parsed && "company_id" in parsed && "seq" in parsed) {
      const eventFrame = parsed as EventFrame;
      for (const listener of this.eventListeners) {
        listener(eventFrame);
      }
      return;
    }

    if ("id" in parsed && "ok" in parsed) {
      const response = parsed as RpcResponse;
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
          this.handleRevoked(apiError.message);
        }
      }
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
    });
  }

  private handleSocketLoss(reason: string): void {
    this.clearStableTimer();
    // Reject requests that were already sent over the dead socket
    this.rejectPendingOnLoss(reason);

    if (!this.shouldReconnect || !this.token) {
      if (this.snapshot.state !== "unpaired" && this.snapshot.state !== "revoked") {
        this.updateSnapshot({ state: "disconnected", lastError: reason });
      }
      return;
    }

    const attempt = this.currentReconnectAttempt + 1;
    this.currentReconnectAttempt = attempt;
    const baseDelay = Math.min(
      this.baseReconnectMs * Math.pow(2, attempt - 1),
      this.maxReconnectMs,
    );
    const jitter = baseDelay * this.jitterRatio * this.random();
    const delay = Math.max(0, Math.round(baseDelay - jitter));

    this.updateSnapshot({
      state: "reconnecting",
      lastError: reason,
      reconnectAttempt: attempt,
    });

    this.clearReconnectTimer();
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      if (!this.shouldReconnect || !this.token) return;
      this.updateSnapshot({ state: "connecting" });
      this.openSocket();
    }, delay);
  }

  private rejectPendingOnLoss(reason: string): void {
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
