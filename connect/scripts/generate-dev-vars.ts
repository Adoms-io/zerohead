import { writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { hexEncode } from "../src/crypto/encoding.js";

async function generateEs256PrivateJwk(kid?: string): Promise<string> {
  const keyPair = (await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  )) as CryptoKeyPair;
  const jwk = await crypto.subtle.exportKey("jwk", keyPair.privateKey);
  return JSON.stringify({
    kty: jwk.kty,
    crv: jwk.crv,
    ...(kid ? { alg: "ES256", use: "sig", kid } : {}),
    x: jwk.x,
    y: jwk.y,
    d: jwk.d,
  });
}

async function main() {
  const authSecretBytes = new Uint8Array(32);
  crypto.getRandomValues(authSecretBytes);

  const accessPassJwk = await generateEs256PrivateJwk(`dev-${Date.now()}`);
  const vapidJwk = await generateEs256PrivateJwk();

  const content = [
    "# Generated locally for `wrangler dev`. Do not commit.",
    `BETTER_AUTH_SECRET=${hexEncode(authSecretBytes)}`,
    `BETTER_AUTH_URL=http://127.0.0.1:8787`,
    `ACCESS_PASS_PRIVATE_KEY_JWK=${accessPassJwk}`,
    `VAPID_PRIVATE_KEY_JWK=${vapidJwk}`,
    `VAPID_SUBJECT=mailto:push@zerohead.example`,
    "",
  ].join("\n");

  const outPath = resolve(process.cwd(), ".dev.vars");
  await writeFile(outPath, content, { encoding: "utf8", mode: 0o600 });
  console.log(`Wrote local secrets to ${outPath}`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
