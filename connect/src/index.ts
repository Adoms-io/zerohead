import { createApp } from "./app.js";
import type { Env } from "./env.js";
import { runMarketingCron } from "./marketing/resend.js";

export { ComputerRelay } from "./relay/computer-relay.js";
export { createApp } from "./app.js";
export type { Env } from "./env.js";

const app = createApp();

export default {
  fetch(request: Request, env: Env, ctx: ExecutionContext): Response | Promise<Response> {
    return app.fetch(request, env, ctx);
  },
  // The Cron Trigger (wrangler.jsonc): what the email service has not taken yet is tried again,
  // so an opt-out always arrives (plan/18 §5).
  scheduled(_controller: ScheduledController, env: Env, ctx: ExecutionContext): void {
    ctx.waitUntil(runMarketingCron(env, (url, init) => fetch(url, init)));
  },
} satisfies ExportedHandler<Env>;
