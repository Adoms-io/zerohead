import { base64UrlDecode, base64UrlEncode, bytesEqual } from "./bytes.js";
import { CloseCodes, CloseReasons, DeviceClosed, DeviceRequestError } from "./close.js";
import {
  createDeviceKeyPair,
  exportPublicKey,
  MemoryPinStore,
  type ComputerPinStore,
  type DeviceKeyPair,
  type KeyStore,
} from "./keys.js";
import { MAX_FRAME_BYTES, Session, SessionError, startSession } from "./session.js";

/** The part of the standard `WebSocket` the library uses. */
export interface WebSocketLike {
  binaryType: string;
  send(data: string | Uint8Array<ArrayBuffer>): void;
  close(code?: number, reason?: string): void;
  addEventListener(
    type: "open" | "message" | "close" | "error",
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    listener: (event: any) => void,
  ): void;
}

export interface DeviceRecord {
  id: string;
  user_id: string;
  name: string;
  public_key: string;
  public_key_hash: string;
  /** The one computer a device paired with a code belongs to; `null` for an account device. */
  computer_id?: string | null;
  created_at: number;
  updated_at: number;
}

/** The computer a device paired with a code belongs to (`GET /v1/pairing/session`). */
export interface PairedComputerRecord {
  id: string;
  name: string;
  public_key: string;
  last_seen_at: number | null;
  online: boolean;
}

/** A device paired to one computer with a code, and the computer. */
export interface PairedSession {
  device: DeviceRecord;
  computer: PairedComputerRecord;
  /**
   * The device credential. Only a client that is not a browser is given it (keep it, and pass it
   * as `sessionToken`); a browser holds it in a cookie its scripts cannot read.
   */
  credential?: string;
}

export interface ComputerRecord {
  id: string;
  user_id: string;
  name: string;
  public_key: string;
  created_at: number;
  updated_at: number;
  last_seen_at: number | null;
  online: boolean;
}

export interface AccessPass {
  token: string;
  expires_at: number;
  computer_id: string;
  computer_public_key: string;
  device_id: string;
}

export interface DeviceClientOptions {
  /** The Connect service, for example `https://connect.example`. */
  baseUrl: string;
  keyStore: KeyStore;
  /** Defaults to memory, which forgets every pin when the page is closed. */
  pins?: ComputerPinStore;
  /**
   * Account session token, sent as `Authorization: Bearer`. Leave it out in a
   * browser that is signed in with the session cookie.
   */
  sessionToken?: string;
  fetch?: typeof fetch;
  /** Defaults to `new WebSocket(url)`. Node passes one that adds the bearer header. */
  webSocket?: (url: string) => WebSocketLike;
  /** How long to wait for the relay socket to open. Default 15 seconds. */
  connectTimeoutMs?: number;
}

/**
 * A browser may only send close codes 1000 and 3000–4999, so a refusal the
 * document numbers 1003 or 1009 goes on the wire as 4400 (PROTOCOL.md §9).
 */
function wireCloseCode(code: number): number {
  return code === CloseCodes.normal || code >= 3000 ? code : CloseCodes.decryptionFailed;
}

/** An open end-to-end encrypted channel to one computer. */
export class DeviceChannel {
  /** Resolves once, with the code and reason, when the channel ends for any reason. */
  readonly closed: Promise<DeviceClosed>;
  private end: DeviceClosed | null = null;
  /** Set when the other side closed while frames it sent earlier are still being opened. */
  private peerClosed: DeviceClosed | null = null;
  /** Settles when every frame received so far has been opened and delivered. */
  private delivered: Promise<void> = Promise.resolve();
  private resolveClosed!: (end: DeviceClosed) => void;
  private readonly inbox: Uint8Array[] = [];
  private readonly waiters: Array<{
    resolve: (message: Uint8Array) => void;
    reject: (end: DeviceClosed) => void;
  }> = [];

  /** @internal Use `DeviceClient.connect`. */
  constructor(
    private readonly socket: WebSocketLike,
    private readonly session: Session,
  ) {
    this.closed = new Promise((resolve) => {
      this.resolveClosed = resolve;
    });
    socket.binaryType = "arraybuffer";
    socket.addEventListener("message", (event) => this.onMessage(event.data));
    socket.addEventListener("close", (event) => {
      if (this.end || this.peerClosed) return;
      const code = typeof event.code === "number" && event.code > 0 ? event.code : 1006;
      // What arrived before the close is still delivered, in order. Only then
      // are the keys dropped and the close reported.
      this.peerClosed = new DeviceClosed(code, event.reason || CloseReasons[code] || "");
      void this.delivered.then(() => this.finish(code, this.peerClosed!.reason));
    });
  }

  /** @internal True once the channel has ended, or the other side has closed it. */
  get ended(): boolean {
    return this.end !== null || this.peerClosed !== null;
  }

  /** Encrypts and sends one message. Messages go out in the order `send` was called. */
  async send(message: Uint8Array): Promise<void> {
    this.assertOpen();
    let frame: Uint8Array<ArrayBuffer>;
    try {
      frame = await this.session.seal(message);
    } catch (err) {
      if (err instanceof RangeError) throw err;
      this.abort(CloseCodes.decryptionFailed);
      throw this.end ?? err;
    }
    this.assertOpen();
    this.put(frame);
    // The frame was sealed, so its sequence number is spent. If it did not go
    // out, the channel has ended and no later frame can follow it.
    this.assertOpen();
  }

  /** The next decrypted message, in order. Rejects with `DeviceClosed` once none are left. */
  receive(): Promise<Uint8Array> {
    const queued = this.inbox.shift();
    if (queued) return Promise.resolve(queued);
    if (this.end) return Promise.reject(this.end);
    return new Promise((resolve, reject) => this.waiters.push({ resolve, reject }));
  }

  close(): void {
    this.abort(CloseCodes.normal);
  }

  /** @internal Ends the channel from this side with a documented code. */
  abort(code: number, reason = CloseReasons[code] ?? ""): void {
    if (this.end) return;
    this.finish(code, reason);
    try {
      if (code === 1006) this.socket.close();
      else this.socket.close(wireCloseCode(code), reason);
    } catch {
      // The socket is already gone.
    }
  }

  private assertOpen(): void {
    const over = this.end ?? this.peerClosed;
    if (over) throw over;
  }

  /** Writes to the socket. A socket that refuses the write ends the channel. */
  private put(data: string | Uint8Array<ArrayBuffer>): void {
    try {
      this.socket.send(data);
    } catch {
      this.abort(1006, "send_failed");
    }
  }

  private onMessage(data: unknown): void {
    if (this.ended) return;
    if (typeof data === "string") {
      // §6.4 keepalive. Any other text frame is not part of the protocol.
      if (data === "ping") this.put("pong");
      else if (data !== "pong") this.abort(CloseCodes.unsupportedData);
      return;
    }
    if (!(data instanceof ArrayBuffer)) {
      this.abort(CloseCodes.unsupportedData);
      return;
    }
    if (data.byteLength > MAX_FRAME_BYTES) {
      this.abort(CloseCodes.messageTooBig);
      return;
    }
    this.delivered = this.session.open(new Uint8Array(data)).then(
      (message) => {
        if (this.end) return;
        const waiter = this.waiters.shift();
        if (waiter) waiter.resolve(message);
        else this.inbox.push(message);
      },
      (err: unknown) => {
        this.abort(err instanceof SessionError ? err.code : CloseCodes.decryptionFailed);
      },
    );
  }

  private finish(code: number, reason: string): void {
    if (this.end) return;
    this.session.wipe();
    this.end = this.peerClosed?.code === code ? this.peerClosed : new DeviceClosed(code, reason);
    this.resolveClosed(this.end);
    for (const waiter of this.waiters.splice(0)) waiter.reject(this.end);
  }
}

/** The device's side of the Connect service: its key, its account calls, its channels. */
export class DeviceClient {
  private readonly baseUrl: string;
  private readonly pins: ComputerPinStore;
  private keyPair: Promise<DeviceKeyPair> | null = null;

  constructor(private readonly options: DeviceClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.pins = options.pins ?? new MemoryPinStore();
  }

  /** The device's 65-byte public key. Creates and stores the key pair on first use. */
  async publicKey(): Promise<Uint8Array<ArrayBuffer>> {
    return exportPublicKey((await this.key()).publicKey);
  }

  /** `POST /v1/devices`. Keep the returned `id`: every later call needs it. */
  async register(name: string): Promise<DeviceRecord> {
    const body = await this.request<{ device: DeviceRecord }>("POST", "/v1/devices", {
      name,
      public_key: base64UrlEncode(await this.publicKey()),
    });
    return body.device;
  }

  /**
   * `POST /v1/pairing/redeem`: uses a pairing code the computer shows, and makes this device a
   * device of that computer, with no account. Registers the key this client holds. Rejects with
   * `DeviceRequestError` `invalid_pairing_code` for a code that is wrong, used or expired (the
   * service does not say which), and `rate_limited` after too many wrong ones.
   */
  async pair(code: string, name: string): Promise<PairedSession> {
    return this.request<PairedSession>("POST", "/v1/pairing/redeem", {
      code,
      name,
      public_key: base64UrlEncode(await this.publicKey()),
    });
  }

  /** `GET /v1/pairing/session`: the computer this device was paired with, or `null`. */
  async pairedSession(): Promise<PairedSession | null> {
    const body = await this.request<{ paired: PairedSession | null }>("GET", "/v1/pairing/session");
    return body.paired ?? null;
  }

  /** `DELETE /v1/devices/me`: a paired device removes itself at the service. */
  async forgetPaired(): Promise<void> {
    await this.request("DELETE", "/v1/devices/me");
  }

  /** `GET /v1/computers`. */
  async listComputers(): Promise<ComputerRecord[]> {
    return (await this.request<{ computers: ComputerRecord[] }>("GET", "/v1/computers")).computers;
  }

  /** `POST /v1/computers/:computerId/access-pass`. A pass lasts 60 seconds and works once. */
  async fetchAccessPass(computerId: string, deviceId: string): Promise<AccessPass> {
    const pass = await this.request<AccessPass>(
      "POST",
      `/v1/computers/${encodeURIComponent(computerId)}/access-pass`,
      { device_id: deviceId },
    );
    if (typeof pass?.token !== "string" || typeof pass.computer_public_key !== "string") {
      throw new DeviceRequestError(200, "invalid_response", "malformed access pass response");
    }
    return pass;
  }

  /** `PUT /v1/devices/:deviceId/push-subscription`. Only the endpoint URL goes to the service. */
  async setPushSubscription(deviceId: string, endpoint: string): Promise<void> {
    await this.request("PUT", `/v1/devices/${encodeURIComponent(deviceId)}/push-subscription`, {
      endpoint,
    });
  }

  /**
   * Opens a channel to a computer: fetches a pass unless one is given, checks
   * the computer's key against the pin, opens the relay socket and sends
   * Message 0. Rejects with `DeviceClosed` when the channel cannot be opened.
   *
   * The computer does not acknowledge the handshake. If it refuses it, the
   * channel closes with 4400 or 4401 soon after this resolves.
   */
  async connect(input: {
    computerId: string;
    deviceId: string;
    accessPass?: AccessPass;
  }): Promise<DeviceChannel> {
    const deviceKey = await this.key();
    const pass =
      input.accessPass ?? (await this.fetchAccessPass(input.computerId, input.deviceId));

    // Refuse a wrong computer key before anything is sent anywhere.
    let computerKey: Uint8Array<ArrayBuffer>;
    try {
      computerKey = base64UrlDecode(pass.computer_public_key);
    } catch {
      throw new DeviceClosed(CloseCodes.decryptionFailed, "invalid_computer_key");
    }
    const pinned = await this.pins.get(input.computerId);
    if (pinned && !bytesEqual(pinned, computerKey)) {
      throw new DeviceClosed(CloseCodes.decryptionFailed, "computer_key_mismatch");
    }
    let started: Awaited<ReturnType<typeof startSession>>;
    try {
      started = await startSession({
        deviceKey,
        computerPublicKey: computerKey,
        computerId: input.computerId,
        accessPass: pass.token,
      });
    } catch (err) {
      if (err instanceof SessionError) throw new DeviceClosed(err.code, err.reason);
      throw new DeviceClosed(CloseCodes.decryptionFailed, "invalid_computer_key");
    }

    const url = new URL(
      `${this.baseUrl}/v1/relay/device/${encodeURIComponent(input.computerId)}`,
    );
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    url.searchParams.set("device_id", input.deviceId);
    const openSocket =
      this.options.webSocket ?? ((target) => new WebSocket(target) as unknown as WebSocketLike);

    return new Promise<DeviceChannel>((resolve, reject) => {
      let socket: WebSocketLike;
      try {
        socket = openSocket(url.toString());
      } catch {
        started.session.wipe();
        reject(new DeviceClosed(1006, "connect_failed"));
        return;
      }
      const channel = new DeviceChannel(socket, started.session);
      let opened = false;
      const timer = setTimeout(
        () => channel.abort(1006, "connect_timeout"),
        this.options.connectTimeoutMs ?? 15_000,
      );
      void channel.closed.then((end) => {
        clearTimeout(timer);
        if (!opened) reject(end);
      });
      socket.addEventListener("open", () => {
        clearTimeout(timer);
        // A connect that already failed (it timed out, or the socket closed) is
        // over: nothing is sent, nothing is remembered, and the socket is closed.
        if (channel.ended) {
          try {
            socket.close();
          } catch {
            // Already closed.
          }
          return;
        }
        try {
          socket.send(started.handshake);
        } catch {
          channel.abort(1006, "send_failed");
          return;
        }
        opened = true;
        Promise.resolve(pinned ? undefined : this.pins.pin(input.computerId, computerKey)).then(
          () => resolve(channel),
          (err: unknown) => {
            channel.close();
            reject(err);
          },
        );
      });
    });
  }

  private key(): Promise<DeviceKeyPair> {
    if (this.keyPair) return this.keyPair;
    const lookup = (async () => {
      let pair = await this.options.keyStore.load();
      if (!pair) {
        pair = await createDeviceKeyPair();
        await this.options.keyStore.save(pair);
      }
      if (pair.privateKey.extractable) {
        throw new Error("the device private key must be non-extractable");
      }
      return pair;
    })();
    this.keyPair = lookup;
    // A lookup that failed is not remembered: the next call asks the store again.
    lookup.catch(() => {
      if (this.keyPair === lookup) this.keyPair = null;
    });
    return lookup;
  }

  private async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    const token = this.options.sessionToken;
    const doFetch = this.options.fetch ?? ((input, init) => fetch(input, init));
    const response = await doFetch(`${this.baseUrl}${path}`, {
      method,
      headers: {
        ...(token ? { authorization: `Bearer ${token}` } : {}),
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      ...(token ? {} : { credentials: "include" }),
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    } as RequestInit);
    const parsed = (await response.json().catch(() => null)) as {
      error?: { code?: unknown; message?: unknown };
    } | null;
    if (!response.ok) {
      const code = parsed?.error?.code;
      const message = parsed?.error?.message;
      throw new DeviceRequestError(
        response.status,
        typeof code === "string" ? code : "request_failed",
        typeof message === "string" ? message : `HTTP ${response.status}`,
      );
    }
    return parsed as T;
  }
}
