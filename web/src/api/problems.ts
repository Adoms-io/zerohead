/**
 * Why the app cannot reach the computer through Connect, in words, and what a client may do
 * about it. Every close code of connect/PROTOCOL.md §6.6, and the refusals the service itself
 * gives before a socket opens, ends up here: nothing is left to a spinner.
 */

export type ProblemKind =
  | "signed_out"
  | "computer_offline"
  | "computer_replaced"
  | "computer_unlinked"
  | "refused"
  | "device_removed"
  | "limit"
  | "key_changed"
  | "server_outdated"
  | "app_outdated"
  | "pass_rejected"
  | "pass_not_accepted"
  | "lagged"
  | "restarting"
  | "network"
  | "service_error"
  | "protocol";

/**
 * `never` stops reconnecting until the owner acts. The others retry on their own, with growing
 * waits: `normal` is the local app's backoff, `slow` is for a computer that is not there right
 * now, `limit` is for a limit the service or the computer applied.
 */
export type RetryClass = "never" | "normal" | "slow" | "limit";

export interface Problem {
  kind: ProblemKind;
  title: string;
  message: string;
  retry: RetryClass;
}

/** Close codes the app makes up for what the service answers before a socket opens. */
export const SyntheticClose = {
  signedOut: 4900,
  deviceNotFound: 4901,
  computerNotFound: 4902,
  network: 4903,
  serviceError: 4904,
} as const;

const PROBLEMS: Record<ProblemKind, Omit<Problem, "kind">> = {
  signed_out: {
    title: "You are signed out",
    message: "Sign in again to reach your computer.",
    retry: "never",
  },
  computer_offline: {
    title: "Your computer is offline",
    message:
      "zerohead is not connected to Connect on that computer. Check that the computer is on, awake and online, and that zerohead is running. This page tries again by itself.",
    retry: "slow",
  },
  computer_replaced: {
    title: "The computer's connection was replaced",
    message:
      "The computer opened a newer connection to Connect, so the old one was closed. Connecting again.",
    retry: "slow",
  },
  computer_unlinked: {
    title: "This computer was unlinked",
    message:
      "It is no longer linked to your account, so it cannot be reached from here. Link it again on the computer with zerohead connect, or pick another computer.",
    retry: "never",
  },
  refused: {
    title: "This device was refused by the computer",
    message:
      "The computer turned this device away: it was refused or revoked in zerohead's settings. It stays refused until you allow it again, from another device in Settings → Remote access, or on the computer with zerohead connect allow.",
    retry: "never",
  },
  device_removed: {
    title: "This device was removed from your account",
    message:
      "It has to be registered again before it can reach a computer. Register this device again to continue.",
    retry: "never",
  },
  limit: {
    title: "Too many connections",
    message:
      "Connect or the computer limited the connections. This page waits a while and tries again.",
    retry: "limit",
  },
  key_changed: {
    title: "The computer's encryption key changed",
    message:
      "This device remembers a different key for this computer, so it did not connect. If you did not unlink and link the computer again, someone may be interfering. Forget this device and register it again only if you expected the change.",
    retry: "never",
  },
  server_outdated: {
    title: "zerohead on the computer is too old",
    message:
      "This app needs a newer zerohead than the one on the computer. Update zerohead on the computer, restart it, then try again.",
    retry: "never",
  },
  app_outdated: {
    title: "This app is too old",
    message:
      "The zerohead on your computer needs a newer version of this app than the one loaded here. Reload this page to get the latest.",
    retry: "never",
  },
  pass_rejected: {
    title: "The computer did not take this device's pass",
    message: "Trying again with a fresh one.",
    retry: "normal",
  },
  pass_not_accepted: {
    title: "The computer did not accept this device's pass",
    message:
      "It was tried again with fresh passes and the computer still would not take them. Restart zerohead on the computer, and check that its clock is right (within a few seconds of the real time). Then try again.",
    retry: "never",
  },
  lagged: {
    title: "Catching up",
    message: "The connection fell behind and was restarted. Reloading what you missed.",
    retry: "normal",
  },
  restarting: {
    title: "zerohead on the computer is stopping",
    message: "It may be restarting. This page tries again by itself.",
    retry: "slow",
  },
  network: {
    title: "Connection lost",
    message: "The connection to Connect dropped. Reconnecting.",
    retry: "normal",
  },
  service_error: {
    title: "Connect had a problem",
    message: "The service answered with an error. This page tries again by itself.",
    retry: "slow",
  },
  protocol: {
    title: "The encrypted session failed",
    message: "The session with the computer could not continue. Reconnecting with a fresh one.",
    retry: "normal",
  },
};

export function problemOf(kind: ProblemKind): Problem {
  return { kind, ...PROBLEMS[kind] };
}

/** What a socket closed with, as a problem. */
export function classifyClose(code: number, reason: string): Problem {
  switch (code) {
    case SyntheticClose.signedOut:
      return problemOf("signed_out");
    case SyntheticClose.deviceNotFound:
    case 4004:
      return problemOf("device_removed");
    case SyntheticClose.computerNotFound:
    case 4003:
      return problemOf("computer_unlinked");
    case SyntheticClose.network:
    case 1006:
      return problemOf("network");
    case SyntheticClose.serviceError:
      return problemOf("service_error");
    case 4002:
      return problemOf("computer_offline");
    case 4001:
    case 4005:
      return problemOf("computer_replaced");
    case 4008:
    case 4009:
    case 4010:
      return problemOf("limit");
    case 4401:
      // Only `device_refused` is a refusal of this device. Any other reason is a pass or a handshake
      // the computer would not take (expired, not yet valid, from before it started, used, late), and
      // a computer that still says `unauthorized` for a real refusal costs two more attempts.
      return reason === "device_refused" ? problemOf("refused") : problemOf("pass_rejected");
    case 4400:
      return reason === "computer_key_mismatch" || reason === "invalid_computer_key"
        ? problemOf("key_changed")
        : problemOf("protocol");
    case 1000:
      if (reason === "events_lagged") return problemOf("lagged");
      if (reason === "server_stopping") return problemOf("restarting");
      return problemOf("network");
    case 1011:
      return problemOf("restarting");
    default:
      return problemOf("protocol");
  }
}
