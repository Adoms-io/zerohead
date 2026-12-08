/**
 * Resend, the service that sends zerohead's email (plan/18 §5, PROTOCOL.md §13). Its API as read
 * on 2026-12-08 is in plan/18 §2.
 */
import type { Env } from "../env.js";

export interface ResendSettings {
  apiKey: string;
  webhookSecret: string;
  from: string;
  segmentId: string;
  /** `https://api.resend.com`, or a loopback stand-in for a local run. */
  baseUrl: string;
}

const RESEND_API = "https://api.resend.com";
const LOOPBACK = /^http:\/\/(127\.0\.0\.1|localhost|\[::1\]):\d{1,5}$/;

/** The four settings, or `null`: with any of them missing, nothing is sent and nothing is taken. */
export function resendSettings(env: Env): ResendSettings | null {
  const apiKey = env.RESEND_API_KEY?.trim();
  const webhookSecret = env.RESEND_WEBHOOK_SECRET?.trim();
  const from = env.RESEND_FROM?.trim();
  const segmentId = env.RESEND_SEGMENT_ID?.trim();
  if (!apiKey || !webhookSecret || !from || !segmentId) return null;
  const local = env.RESEND_API_URL?.trim().replace(/\/+$/, "");
  return { apiKey, webhookSecret, from, segmentId, baseUrl: local && LOOPBACK.test(local) ? local : RESEND_API };
}
