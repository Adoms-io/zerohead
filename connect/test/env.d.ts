/// <reference types="@cloudflare/vitest-plugin/types" />
import type { D1Migration } from "cloudflare:test";
import type { Env as ConnectEnv } from "../src/env.js";

declare global {
  namespace Cloudflare {
    interface Env extends ConnectEnv {
      TEST_MIGRATIONS: D1Migration[];
    }
    interface GlobalProps {
      mainModule: typeof import("../src/index.js");
      durableNamespaces: "ComputerRelay";
    }
  }
}

export {};
