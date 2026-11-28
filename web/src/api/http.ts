import { ApiError } from "./types";
import type { ErrorBody, Health, PairRequest, PairResponse } from "./types";

async function parseError(response: Response): Promise<ApiError> {
  try {
    const body = (await response.json()) as Partial<ErrorBody>;
    if (body.error && typeof body.error.code === "string" && typeof body.error.message === "string") {
      return new ApiError(body.error);
    }
  } catch {
    // Fall through to generic error
  }
  return new ApiError({
    code: response.status === 401 ? "unauthenticated" : "internal",
    message: `Request failed with status ${response.status}`,
  });
}

export async function pairDevice(request: PairRequest): Promise<PairResponse> {
  const response = await fetch("/api/pair", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(request),
  });
  if (!response.ok) {
    throw await parseError(response);
  }
  return (await response.json()) as PairResponse;
}

export async function fetchHealth(): Promise<Health> {
  const response = await fetch("/api/health", {
    method: "GET",
    headers: { Accept: "application/json" },
  });
  if (!response.ok) {
    throw await parseError(response);
  }
  return (await response.json()) as Health;
}
