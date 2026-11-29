import { base64UrlDecode, utf8Decode, utf8Encode } from "./bytes.js";
import { CloseCodes, CloseReasons, DeviceClosed, DeviceRequestError } from "./close.js";
import {
  createDeviceKeyPair,
  describeDeviceKey,
  type KeyStore,
  type StoredDeviceKey,
} from "./keys.js";
import { E2eeSession, MAX_RELAY_FRAME, SessionError, sameKey } from "./session.js";
import { browserSocketOpener, type RelaySocket, type SocketOpener } from "./socket.js";

export interface ComputerPinStore {
  get(computerId: string): Uint8Array | null | Promise<Uint8Array | null>;
  pin(computerId: string, publicKey: Uint8Array): void | Promise<void>;
}

export class MemoryPinStore implements ComputerPinStore {
  private readonly pins = new Map<string, Uint8Array>();

  get(computerId: string): Uint8Array | null {
    const found = this.pins.get(computerId);
    return found ? new Uint8Array(found) : null;
  }

  pin(computerId: string, publicKey: Uint8Array): void {
    this.pins.set(computerId, new Uint8Array(publicKey));
  }
}

export interface DeviceRecord {
  id: string;
  user_id: string;
  name: string;
  public_key: string;
  public_key_hash: string;
  created_at: number;
  updated_at: number;
}

export interface ComputerSummary {
  id: string;
  user_id: string;
  name: string;
  public_key: string;
  online?: boolean;
  created_at: number;
  updated_at: number;
  last_seen_at: number | null;
}

export interface AccessPass {
  token: string;
  expires_at: number;
  computer_id: string;
  computer_public_key: string;
  device_id: string;
}

export interface DeviceClientOptions {
  baseUrl: string;
  keyStore: KeyStore;
  /** Account session token, sent as `Authorization: Bearer`. */
  sessionToken: string;
  fetch?: typeof fetch;
  socketOpener?: SocketOpener;
  pins?: ComputerPinStore;
}

export class DeviceChannel {
  readonly closed: Promise<DeviceClosed>;
  private readonly queue: Uint8Array[] = [];
  private readonly waiters: Array<{
    resolve: (value: Uint8Array) => void;
    reject: (err: DeviceClosed) => void;
  }> = [];
  private closedError: DeviceClosed | null = null;
  private resolveClosed!: (err: DeviceClosed) => void;

  constructor(private session: E2eeSession | null) {
    this.closed = new Promise((resolve) => {
      this.resolveClosed = resolve;
    });
  }

  private socket: RelaySocket | null = null;

  attach(socket: RelaySocket): void {
    this.socket = socket;
  }

  async send(plaintext: Uint8Array): Promise<void> {
    this.assertOpen();
    try {
      const frame = await this.session!.sealDevice(plaintext);
      if (frame.byteLength > MAX_RELAY_FRAME) {
        this.fail(CloseCodes.messageTooBig, "message_too_big");
        throw this.closedError!;
      }
      this.socket!.send(frame);
    } catch (err) {
      if (err instanceof DeviceClosed) throw err;
      const code = err instanceof SessionError ? err.code : CloseCodes.decryptionFailed;
      const reason = err instanceof SessionError ? err.reason : "decryption_failed";
      this.fail(code, reason);
      throw this.closedError!;
    }
  }

  async receive(): Promise<Uint8Array> {
    const queued = this.queue.shift();
    if (queued) return queued;
    if (this.closedError) throw this.closedError;
    return new Promise((resolve, reject) => {
      this.waiters.push({ resolve, reject });
    });
  }

  close(code: number = CloseCodes.normal, reason = CloseReasons[code] ?? "normal_closure"): void {
    this.fail(code, reason);
  }

  ingestBinary(frame: Uint8Array): void {
    if (this.closedError || !this.session) return;
    if (frame.byteLength > MAX_RELAY_FRAME) {
      this.fail(CloseCodes.messageTooBig, "message_too_big");
      return;
    }
    void this.session.openComputer(frame).then(
      (plain) => {
        if (this.closedError) return;
        const waiter = this.waiters.shift();
        if (waiter) waiter.resolve(plain);
        else this.queue.push(plain);
      },
      (err: unknown) => {
        if (err instanceof SessionError) this.fail(err.code, err.reason);
        else this.fail(CloseCodes.decryptionFailed, "decryption_failed");
      },
    );
  }

  ingestText(text: string): void {
    if (this.closedError) return;
    if (text === "ping") {
      this.socket?.sendText("pong");
      return;
    }
    this.fail(CloseCodes.unsupportedData, "unsupported_data");
  }

  observeClose(code: number, reason: string): void {
    if (this.closedError) return;
    this.finish(code, reason || CloseReasons[code] || "closed");
  }

  private assertOpen(): void {
    if (this.closedError || !this.session || !this.socket) {
      throw this.closedError ?? new DeviceClosed(CloseCodes.decryptionFailed, "decryption_failed");
    }
  }

  private fail(code: number, reason: string): void {
    if (this.closedError) return;
    const socket = this.socket;
    this.finish(code, reason);
    try {
      socket?.close(code, reason);
    } catch {
      // The peer may already be gone.
    }
  }

  private finish(code: number, reason: string): void {
    if (this.closedError) return;
    this.session?.wipe();
    this.session = null;
    this.socket = null;
    this.closedError = new DeviceClosed(code, reason);
    this.resolveClosed(this.closedError);
    while (this.waiters.length > 0) this.waiters.shift()!.reject(this.closedError);
  }
}

export class DeviceClient {
  private readonly baseUrl: string;
  private readonly fetchImpl: typeof fetch;
  private readonly opener: SocketOpener;
  private readonly pins: ComputerPinStore;
  private stored: StoredDeviceKey | null = null;

  constructor(private readonly options: DeviceClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.fetchImpl = options.fetch ?? fetch;
    this.opener = options.socketOpener ?? browserSocketOpener;
    this.pins = options.pins ?? new MemoryPinStore();
  }

  async ensureKey(): Promise<StoredDeviceKey> {
    if (this.stored) return this.stored;
    const existing = await this.options.keyStore.load();
    const pair = existing ?? (await createDeviceKeyPair());
    if (!existing) await this.options.keyStore.save(pair);
    if (pair.privateKey.extractable) throw new Error("refusing an extractable device private key");
    this.stored = await describeDeviceKey(pair);
    return this.stored;
  }

  async register(name: string): Promise<DeviceRecord> {
    const key = await this.ensureKey();
    const body = await this.requestJson<{ device: DeviceRecord }>("POST", "v1/devices", {
      name,
      public_key: key.publicKeyB64,
    });
    return body.device;
  }

  async listComputers(): Promise<ComputerSummary[]> {
    const body = await this.requestJson<{ computers: ComputerSummary[] }>("GET", "v1/computers");
    return body.computers;
  }

  async fetchAccessPass(deviceId: string, computerId: string): Promise<AccessPass> {
    return this.requestJson<AccessPass>(
      "POST",
      `v1/computers/${encodeURIComponent(computerId)}/access-pass`,
      { device_id: deviceId },
    );
  }

  async putPushSubscription(deviceId: string, endpoint: string): Promise<void> {
    await this.requestJson("PUT", `v1/devices/${encodeURIComponent(deviceId)}/push-subscription`, {
      endpoint,
    });
  }

  /**
   * Opens an E2EE channel. A pinned computer key that differs from the pass
   * is refused before a socket is opened and before Message 0 is built.
   * Pass `accessPass` to present a token this call did not just fetch.
   */
  async openChannel(input: {
    computerId: string;
    deviceId: string;
    accessPass?: AccessPass;
  }): Promise<DeviceChannel> {
    const key = await this.ensureKey();
    const pass =
      input.accessPass ?? (await this.fetchAccessPass(input.deviceId, input.computerId));
    const computerKey = decodeComputerKey(pass.computer_public_key);
    const pinned = await this.pins.get(input.computerId);
    if (pinned && !sameKey(pinned, computerKey)) {
      throw new DeviceClosed(CloseCodes.decryptionFailed, "decryption_failed");
    }

    const established = await E2eeSession.establish(key.pair, computerKey, input.computerId);
    const handshake = await established.handshake(pass.token);
    const channel = new DeviceChannel(established.session);
    let opened = false;
    let failed: DeviceClosed | null = null;
    const socket = this.opener.open(
      this.relayUrl(input.computerId, pass.device_id),
      { Authorization: `Bearer ${this.options.sessionToken}` },
      {
        onOpen: () => {
          opened = true;
        },
        onBinary: (data) => channel.ingestBinary(data),
        onText: (text) => channel.ingestText(text),
        onClose: (code, reason) => {
          failed = new DeviceClosed(code, reason);
          channel.observeClose(code, reason);
        },
        onError: () => {
          failed = new DeviceClosed(1006, "abnormal");
          channel.observeClose(1006, "abnormal");
        },
      },
    );
    channel.attach(socket);
    socket.send(handshake);
    const deadline = Date.now() + 15_000;
    while (!opened && !failed && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    if (failed) throw failed;
    if (!opened) {
      channel.close(1006, "abnormal");
      throw new DeviceClosed(1006, "abnormal");
    }
    if (!pinned) await this.pins.pin(input.computerId, computerKey);
    return channel;
  }

  private relayUrl(computerId: string, deviceId: string): string {
    const url = new URL(this.baseUrl);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    url.pathname = `/v1/relay/device/${encodeURIComponent(computerId)}`;
    url.search = `?device_id=${encodeURIComponent(deviceId)}`;
    return url.toString();
  }

  private async requestJson<T>(method: string, path: string, body?: unknown): Promise<T> {
    const response = await this.fetchImpl(`${this.baseUrl}/${path}`, {
      method,
      headers: {
        Authorization: `Bearer ${this.options.sessionToken}`,
        ...(body === undefined ? {} : { "Content-Type": "application/json" }),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    const text = await response.text();
    const parsed: unknown = text.length === 0 ? {} : JSON.parse(text);
    if (!response.ok) {
      const envelope = parsed as { error?: { code?: string; message?: string } };
      throw new DeviceRequestError(
        response.status,
        envelope.error?.code ?? "request_failed",
        envelope.error?.message ?? response.statusText,
      );
    }
    return parsed as T;
  }
}

function decodeComputerKey(encoded: string): Uint8Array {
  let raw: Uint8Array;
  try {
    raw = base64UrlDecode(encoded);
  } catch {
    throw new DeviceClosed(CloseCodes.decryptionFailed, "decryption_failed");
  }
  if (raw.byteLength !== 65 || raw[0] !== 0x04) {
    throw new DeviceClosed(CloseCodes.decryptionFailed, "decryption_failed");
  }
  return raw;
}

export function encodeJson(value: unknown): Uint8Array {
  return utf8Encode(JSON.stringify(value));
}

export function decodeJson(bytes: Uint8Array): unknown {
  return JSON.parse(utf8Decode(bytes));
}
