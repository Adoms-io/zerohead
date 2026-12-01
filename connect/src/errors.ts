export class ConnectError extends Error {
  public readonly status: number;
  public readonly code: string;
  public readonly details?: Record<string, unknown>;

  constructor(
    status: number,
    code: string,
    message: string,
    details?: Record<string, unknown>,
  ) {
    super(message);
    this.name = "ConnectError";
    this.status = status;
    this.code = code;
    this.details = details;
  }
}

export interface ErrorEnvelope {
  error: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

export function errorBody(err: ConnectError): ErrorEnvelope {
  return {
    error: {
      code: err.code,
      message: err.message,
      ...(err.details !== undefined ? { details: err.details } : {}),
    },
  };
}

export function errorResponse(err: ConnectError): Response {
  // A refusal to go on for a while says for how long, as HTTP does.
  const wait = err.status === 429 ? err.details?.["retry_after_s"] : undefined;
  return Response.json(errorBody(err), {
    status: err.status,
    ...(typeof wait === "number" ? { headers: { "Retry-After": String(wait) } } : {}),
  });
}
