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

export const CloseReasons: Record<number, string> = {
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

export class DeviceClosed extends Error {
  readonly code: number;
  readonly reason: string;

  constructor(code: number, reason: string) {
    super(`channel closed ${code} ${reason}`);
    this.name = "DeviceClosed";
    this.code = code;
    this.reason = reason;
  }
}

export class DeviceRequestError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "DeviceRequestError";
    this.status = status;
    this.code = code;
  }
}
