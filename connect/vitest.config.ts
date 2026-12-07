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
  test: {
    projects: [
      {
        // The service, inside the local Workers runtime.
        plugins: [
          cloudflareTest({
            wrangler: {
              configPath: "./wrangler.jsonc",
            },
            miniflare: {
              // The tests serve a small fixture, not the real build, so they need no web build.
              assets: {
                directory: "./test/app-fixture",
                binding: "ASSETS",
                routerConfig: { invoke_user_worker_ahead_of_assets: true },
              },
              bindings: {
                TEST_MIGRATIONS: migrations,
                BETTER_AUTH_SECRET: testAuthSecret,
                BETTER_AUTH_URL: "https://connect.test",
                ACCESS_PASS_PRIVATE_KEY_JWK: testAccessPassJwk,
                VAPID_PRIVATE_KEY_JWK: testVapidJwk,
                VAPID_SUBJECT: "mailto:test-push@zerohead.example",
                DEVICE_AUTH_POLL_INTERVAL: "0s",
                PAIRING_ATTEMPTS_GLOBAL: "40",
                PAIRED_DEVICES_PER_COMPUTER: "3",
                RELAY_MAX_DEVICES_PER_COMPUTER: "4",
                RELAY_DEVICE_RATE_LIMIT_MAX: "25",
                RELAY_DEVICE_RATE_LIMIT_WINDOW_MS: "10000",
                RELAY_COMPUTER_RATE_LIMIT_MAX: "200",
                RELAY_COMPUTER_RATE_LIMIT_WINDOW_MS: "10000",
                HOOK_QUEUE_MAX: "5",
                HOOK_IN_FLIGHT: "2",
              },
            },
          }),
        ],
        test: {
          name: "service",
          include: ["test/*.test.ts"],
          setupFiles: ["./test/apply-migrations.ts"],
        },
      },
      {
        // The device library, in Node: it only uses standard Web APIs.
        test: {
          name: "device",
          include: ["test/device/*.test.ts"],
          environment: "node",
        },
      },
    ],
  },
});
