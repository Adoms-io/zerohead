declare module "http_ece" {
  import type { ECDH } from "node:crypto";

  /** RFC 8188 content coding; with a private key and auth secret, RFC 8291 Web Push. */
  export function decrypt(
    buffer: Buffer,
    params: { version: "aes128gcm"; privateKey: ECDH; authSecret: Buffer },
  ): Buffer;
}
