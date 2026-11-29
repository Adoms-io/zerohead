/** Close codes from connect/PROTOCOL.md §6.6. */
export const CloseCodes = {
  normal: 1000,
  protocolError: 1002,
  unsupportedData: 1003,
  messageTooBig: 1009,
  replaced: 4001,
  computerOffline: 4002,
  computerUnlinked: 4003,
  deviceRemoved: 4004,
  computerReconnected: 4005,
  tooManyConnections: 4008,
  rateLimited: 4009,
  connIdExhausted: 4010,
  decryptionFailed: 4400,
  unauthorized: 4401,
} as const;

export const CloseReasons: Readonly<Record<number, string>> = {
  1000: "normal_closure",
  1002: "protocol_error",
  1003: "unsupported_data",
  1009: "message_too_big",
  4001: "replaced_by_new_connection",
  4002: "computer_offline",
  4003: "computer_unlinked",
  4004: "device_removed",
  4005: "computer_reconnected",
  4008: "too_many_connections",
  4009: "rate_limited",
  4010: "conn_id_exhausted",
  4400: "decryption_failed",
  4401: "unauthorized",
};

/** Why a channel ended, or why it could not be opened. */
export class DeviceClosed extends Error {
  constructor(
    readonly code: number,
    readonly reason: string,
  ) {
    super(`channel closed: ${code} ${reason}`);
    this.name = "DeviceClosed";
  }
}

/** A `/v1/*` request the service refused. `code` is the service's error code. */
export class DeviceRequestError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "DeviceRequestError";
  }
}
