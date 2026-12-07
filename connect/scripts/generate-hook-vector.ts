/**
 * Writes protocol/vectors/hook-delivery.json: one hook delivery sealed by the service's own code
 * (`src/hooks/seal.ts`) to the computer key of key-generation.json, with a fixed ephemeral seed.
 * The service's tests reproduce it byte for byte; `crates/link` opens it.
 */
import { writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import keyGen from "../protocol/vectors/key-generation.json" with { type: "json" };
import { hexDecode, hexEncode, utf8Encode } from "../src/crypto/encoding.js";
import { sealHook } from "../src/hooks/seal.js";

const COMPUTER_ID = "01950000-0000-7000-8000-000000000003";
const EPHEMERAL_IKM_HEX = "606162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f";
const HEADERS = {
  received_at: 1764350000123,
  webhook_id: "msg_vector_1",
  webhook_timestamp: "1764350000",
  webhook_signature: "v1,dmVjdG9yLXNpZ25hdHVyZQ",
};
const BODY = '{"type":"composio.trigger.message","data":{"subject":"héllo ✓"}}';

const sealed = await sealHook(
  hexDecode(keyGen.computer_key.public_key_hex),
  COMPUTER_ID,
  HEADERS,
  utf8Encode(BODY),
  hexDecode(EPHEMERAL_IKM_HEX),
);

const vector = {
  description:
    "One hook delivery sealed with HPKE base mode (DHKEM(P-256, HKDF-SHA256), HKDF-SHA256, AES-256-GCM) to key-generation.json's computer key (PROTOCOL.md §12.3)",
  computer_id: COMPUTER_ID,
  ephemeral_ikm_hex: EPHEMERAL_IKM_HEX,
  headers: HEADERS,
  body_utf8: BODY,
  sealed_hex: hexEncode(sealed),
};
await writeFile(
  resolve(import.meta.dirname, "../protocol/vectors/hook-delivery.json"),
  `${JSON.stringify(vector, null, 2)}\n`,
);
console.log("wrote protocol/vectors/hook-delivery.json");
