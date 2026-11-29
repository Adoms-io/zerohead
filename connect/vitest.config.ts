import { generateKeyPairSync, randomBytes } from "node:crypto";
import { defineConfig } from "vitest/config";
import { cloudflareTest, readD1Migrations } from "@cloudflare/vitest-plugin";

function generateTestEs256Jwk(kid?: string): string {
  const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const jwk = privateKey.export({ format: "jwk" });
  return JSON.stringify({
    kty: jwk.kty,
    crv: jwk.crv,
    ...(kid ? { alg: "ES256", use: "sig", kid } : {}),
    x: jwk.x,
    y: jwk.y,
    d: jwk.d,
  });
}

const migrations = await readD1Migrations("./migrations");
const testAuthSecret = randomBytes(32).toString("hex");
const testAccessPassJwk = generateTestEs256Jwk("test-key-1");
const testVapidJwk = generateTestEs256Jwk();

export default defineConfig({
  plugins: [
    cloudflareTest({
      wrangler: {
        configPath: "./wrangler.jsonc",
      },
      miniflare: {
        bindings: {
          TEST_MIGRATIONS: migrations,
          BETTER_AUTH_SECRET: testAuthSecret,
          BETTER_AUTH_URL: "https://connect.test",
          ACCESS_PASS_PRIVATE_KEY_JWK: testAccessPassJwk,
          VAPID_PRIVATE_KEY_JWK: testVapidJwk,
          VAPID_SUBJECT: "mailto:test-push@zerohead.example",
          DEVICE_AUTH_POLL_INTERVAL: "0s",
          RELAY_MAX_DEVICES_PER_COMPUTER: "4",
          RELAY_DEVICE_RATE_LIMIT_MAX: "25",
          RELAY_DEVICE_RATE_LIMIT_WINDOW_MS: "10000",
          RELAY_COMPUTER_RATE_LIMIT_MAX: "200",
          RELAY_COMPUTER_RATE_LIMIT_WINDOW_MS: "10000",
        },
      },
    }),
  ],
  test: {
    setupFiles: ["./test/apply-migrations.ts"],
  },
});
