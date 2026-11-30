/** The device's long-lived key pair. `privateKey` is never extractable. */
export interface DeviceKeyPair {
  publicKey: CryptoKey;
  privateKey: CryptoKey;
}

/** Where the device key pair is kept. */
export interface KeyStore {
  load(): Promise<DeviceKeyPair | null>;
  save(pair: DeviceKeyPair): Promise<void>;
}

/** Where the device remembers each computer's public key (PROTOCOL.md §9). */
export interface ComputerPinStore {
  get(computerId: string): Promise<Uint8Array | null>;
  pin(computerId: string, publicKey: Uint8Array): Promise<void>;
}

/** P-256 ECDH key pair with a non-extractable private key (PROTOCOL.md §7.1). */
export async function createDeviceKeyPair(): Promise<DeviceKeyPair> {
  const pair = (await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, false, [
    "deriveBits",
  ])) as CryptoKeyPair;
  return { publicKey: pair.publicKey, privateKey: pair.privateKey };
}

/** The 65-byte uncompressed SEC1 form the service and the computer expect. */
export async function exportPublicKey(key: CryptoKey): Promise<Uint8Array<ArrayBuffer>> {
  const raw = new Uint8Array((await crypto.subtle.exportKey("raw", key)) as ArrayBuffer);
  if (raw.byteLength !== 65 || raw[0] !== 0x04) {
    throw new Error("expected an uncompressed P-256 public key");
  }
  return raw;
}

/** For tests and for runtimes without IndexedDB. Nothing survives the process. */
export class MemoryKeyStore implements KeyStore {
  private pair: DeviceKeyPair | null = null;

  async load(): Promise<DeviceKeyPair | null> {
    return this.pair;
  }

  async save(pair: DeviceKeyPair): Promise<void> {
    this.pair = pair;
  }
}

export class MemoryPinStore implements ComputerPinStore {
  private readonly pins = new Map<string, Uint8Array>();

  async get(computerId: string): Promise<Uint8Array | null> {
    return this.pins.get(computerId) ?? null;
  }

  async pin(computerId: string, publicKey: Uint8Array): Promise<void> {
    this.pins.set(computerId, publicKey.slice());
  }
}

const DB_NAME = "zerohead-connect";
const KEY_STORE = "device-key";
const PIN_STORE = "computer-pins";

function request<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("IndexedDB request failed"));
  });
}

async function withStore<T>(
  dbName: string,
  storeName: string,
  mode: IDBTransactionMode,
  run: (store: IDBObjectStore) => IDBRequest<T>,
): Promise<T> {
  const open = indexedDB.open(dbName, 1);
  open.onupgradeneeded = () => {
    open.result.createObjectStore(KEY_STORE);
    open.result.createObjectStore(PIN_STORE);
  };
  const db = await request(open);
  try {
    return await request(run(db.transaction(storeName, mode).objectStore(storeName)));
  } finally {
    db.close();
  }
}

/**
 * Keeps the `CryptoKey` pair itself in IndexedDB. Structured cloning stores a
 * non-extractable key without ever turning the private key into bytes.
 */
export class IndexedDbKeyStore implements KeyStore {
  constructor(private readonly dbName = DB_NAME) {}

  async load(): Promise<DeviceKeyPair | null> {
    const found = await withStore<DeviceKeyPair | undefined>(
      this.dbName,
      KEY_STORE,
      "readonly",
      (store) => store.get("device"),
    );
    return found ?? null;
  }

  async save(pair: DeviceKeyPair): Promise<void> {
    await withStore(this.dbName, KEY_STORE, "readwrite", (store) => store.put(pair, "device"));
  }
}

export class IndexedDbPinStore implements ComputerPinStore {
  constructor(private readonly dbName = DB_NAME) {}

  async get(computerId: string): Promise<Uint8Array | null> {
    const found = await withStore<Uint8Array | undefined>(
      this.dbName,
      PIN_STORE,
      "readonly",
      (store) => store.get(computerId),
    );
    return found ?? null;
  }

  async pin(computerId: string, publicKey: Uint8Array): Promise<void> {
    await withStore(this.dbName, PIN_STORE, "readwrite", (store) =>
      store.put(publicKey.slice(), computerId),
    );
  }
}

/**
 * Deletes everything the library keeps in IndexedDB: the device key pair and every pin. This is
 * "forget this device": the next `DeviceClient` makes a new key, and the device has to be
 * registered again.
 */
export async function deleteDeviceStorage(dbName = DB_NAME): Promise<void> {
  const req = indexedDB.deleteDatabase(dbName);
  await new Promise<void>((resolve, reject) => {
    req.onsuccess = () => resolve();
    req.onerror = () => reject(req.error ?? new Error("could not delete the device key storage"));
    req.onblocked = () => reject(new Error("the device key storage is in use by another tab"));
  });
}
