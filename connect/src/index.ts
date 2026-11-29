import { createApp } from "./app.js";
import type { Env } from "./env.js";

export { ComputerRelay } from "./relay/computer-relay.js";
export { createApp } from "./app.js";
export type { Env } from "./env.js";

const app = createApp();

export default {
  fetch(request: Request, env: Env, ctx: ExecutionContext): Response | Promise<Response> {
    return app.fetch(request, env, ctx);
  },
} satisfies ExportedHandler<Env>;
