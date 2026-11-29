import { base64UrlEncode, sha256Base64Url, toArrayBuffer } from "./bytes.js";

export const P256_PUBLIC_BYTES = 65;

export interface DeviceKeyPair {
  publicKey: CryptoKey;
  privateKey: CryptoKey;
}

export interface StoredDeviceKey {
  pair: DeviceKeyPair;
  publicKeyRaw: Uint8Array;
  publicKeyB64: string;
  publicKeyHash: string;
}

export interface KeyStore {
  load(): Promise<DeviceKeyPair | null>;
  save(pair: DeviceKeyPair): Promise<void>;
}

/** Test and non-browser stand-in. A browser page uses {@link IndexedDbKeyStore}. */
export class MemoryKeyStore implements KeyStore {
  private pair: DeviceKeyPair | null = null;

  async load(): Promise<DeviceKeyPair | null> {
    return this.pair;
  }

  async save(pair: DeviceKeyPair): Promise<void> {
    this.pair = pair;
  }
}

/**
 * Stores the non-extractable CryptoKeyPair. IndexedDB can hold CryptoKey
 * objects; the private key never becomes bytes the page can read.
 */
export class IndexedDbKeyStore implements KeyStore {
  constructor(
    private readonly dbName = "zerohead-connect",
    private readonly storeName = "device-key",
  ) {}

  async load(): Promise<DeviceKeyPair | null> {
    const db = await openDb(this.dbName, this.storeName);
    try {
      return await requestToPromise<DeviceKeyPair | undefined>(
        db.transaction(this.storeName, "readonly").objectStore(this.storeName).get("device"),
      ).then((value) => value ?? null);
    } finally {
      db.close();
    }
  }

  async save(pair: DeviceKeyPair): Promise<void> {
    const db = await openDb(this.dbName, this.storeName);
    try {
      await requestToPromise(
        db.transaction(this.storeName, "readwrite").objectStore(this.storeName).put(pair, "device"),
      );
    } finally {
      db.close();
    }
  }
}

function openDb(dbName: string, storeName: string): Promise<IDBDatabase> {
  if (typeof indexedDB === "undefined") {
    throw new Error("IndexedDB is not available");
  }
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(dbName, 1);
    request.onupgradeneeded = () => {
      const db = request.result;
      if (!db.objectStoreNames.contains(storeName)) db.createObjectStore(storeName);
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("IndexedDB open failed"));
  });
}

function requestToPromise<T>(request: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("IndexedDB request failed"));
  });
}

/** P-256 ECDH key pair. The private key is non-extractable. */
export async function createDeviceKeyPair(): Promise<DeviceKeyPair> {
  const pair = (await crypto.subtle.generateKey(
    { name: "ECDH", namedCurve: "P-256" },
    false,
    ["deriveBits"],
  )) as CryptoKeyPair;
  if (pair.privateKey.extractable) {
    throw new Error("device private key must be non-extractable");
  }
  return { publicKey: pair.publicKey, privateKey: pair.privateKey };
}

export async function exportUncompressedPublicKey(key: CryptoKey): Promise<Uint8Array> {
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw", key));
  if (raw.byteLength !== P256_PUBLIC_BYTES || raw[0] !== 0x04) {
    throw new Error("expected an uncompressed P-256 public key");
  }
  return raw;
}

export async function describeDeviceKey(pair: DeviceKeyPair): Promise<StoredDeviceKey> {
  const publicKeyRaw = await exportUncompressedPublicKey(pair.publicKey);
  return {
    pair,
    publicKeyRaw,
    publicKeyB64: base64UrlEncode(publicKeyRaw),
    publicKeyHash: await sha256Base64Url(publicKeyRaw),
  };
}

export async function importUncompressedPublicKey(raw: Uint8Array): Promise<CryptoKey> {
  if (raw.byteLength !== P256_PUBLIC_BYTES || raw[0] !== 0x04) {
    throw new Error("expected an uncompressed P-256 public key");
  }
  return crypto.subtle.importKey(
    "raw",
    toArrayBuffer(raw),
    { name: "ECDH", namedCurve: "P-256" },
    true,
    [],
  );
}
