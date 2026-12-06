import type { CompanyId, DeviceId, RemoteId } from "./types";

const TOKEN_KEY = "zerohead.device_token";
const DEVICE_ID_KEY = "zerohead.device_id";
const COMPANY_ID_KEY = "zerohead.active_company_id";
const ACTIVE_COMPUTER_KEY = "zerohead.active_computer";
export const LOCAL_COMPUTER_STORAGE_VALUE = "local";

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

function companyIdKey(remoteId?: RemoteId | null): string {
  return remoteId ? `${COMPANY_ID_KEY}.${remoteId}` : COMPANY_ID_KEY;
}

export function getStoredCompanyId(remoteId?: RemoteId | null): CompanyId | null {
  return readStorage(companyIdKey(remoteId));
}

export function setStoredCompanyId(
  companyId: CompanyId | null,
  remoteId?: RemoteId | null,
): void {
  writeStorage(companyIdKey(remoteId), companyId);
}

export function clearStoredRemoteCompanyId(remoteId: RemoteId): void {
  writeStorage(companyIdKey(remoteId), null);
}

export function getStoredActiveComputer(): RemoteId | null {
  const value = readStorage(ACTIVE_COMPUTER_KEY);
  if (!value || value === LOCAL_COMPUTER_STORAGE_VALUE) return null;
  return value;
}

export function setStoredActiveComputer(remoteId: RemoteId | null): void {
  writeStorage(ACTIVE_COMPUTER_KEY, remoteId ?? LOCAL_COMPUTER_STORAGE_VALUE);
}

export function clearStoredActiveComputer(): void {
  writeStorage(ACTIVE_COMPUTER_KEY, null);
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
