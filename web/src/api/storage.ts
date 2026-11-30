import type { CompanyId, DeviceId } from "./types";

const TOKEN_KEY = "zerohead.device_token";
const DEVICE_ID_KEY = "zerohead.device_id";
const COMPANY_ID_KEY = "zerohead.active_company_id";

export function readStorage(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

export function writeStorage(key: string, value: string | null): void {
  try {
    if (value === null) {
      window.localStorage.removeItem(key);
    } else {
      window.localStorage.setItem(key, value);
    }
  } catch {
    // Ignore storage errors (e.g. private mode quotas)
  }
}

export function getStoredToken(): string | null {
  return readStorage(TOKEN_KEY);
}

export function getStoredDeviceId(): DeviceId | null {
  return readStorage(DEVICE_ID_KEY);
}

export function setStoredCredentials(token: string, deviceId: DeviceId): void {
  writeStorage(TOKEN_KEY, token);
  writeStorage(DEVICE_ID_KEY, deviceId);
}

export function clearStoredCredentials(): void {
  writeStorage(TOKEN_KEY, null);
  writeStorage(DEVICE_ID_KEY, null);
}

export function getStoredCompanyId(): CompanyId | null {
  return readStorage(COMPANY_ID_KEY);
}

export function setStoredCompanyId(companyId: CompanyId | null): void {
  writeStorage(COMPANY_ID_KEY, companyId);
}

export function getDefaultDeviceName(): string {
  if (typeof navigator === "undefined") return "Web browser";
  const ua = navigator.userAgent;

  let browser = "Browser";
  if (/Edg\//.test(ua)) browser = "Edge";
  else if (/Chrome\//.test(ua) && !/Chromium\//.test(ua)) browser = "Chrome";
  else if (/Firefox\//.test(ua)) browser = "Firefox";
  else if (/Safari\//.test(ua) && !/Chrome\//.test(ua)) browser = "Safari";

  let device = "";
  if (/iPhone/.test(ua)) device = "iPhone";
  else if (/iPad/.test(ua)) device = "iPad";
  else if (/Android/.test(ua)) device = "Android";
  else if (/Mac OS X|Macintosh/.test(ua)) device = "Mac";
  else if (/Windows/.test(ua)) device = "Windows";
  else if (/Linux/.test(ua)) device = "Linux";

  return device ? `${browser} on ${device}` : browser;
}
