import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { applyEventToQueryCache, invalidateCompanyQueries } from "./events";
import { pairDevice } from "./http";
import {
  clearStoredCredentials,
  getStoredCompanyId,
  getStoredDeviceId,
  getStoredToken,
  setStoredCompanyId,
  setStoredCredentials,
} from "./storage";
import type { CompanyId, DeviceId, PairRequest } from "./types";
import { ZeroheadClient } from "./ws";
import type { ConnectionSnapshot } from "./ws";

export interface ApiContextValue {
  client: ZeroheadClient;
  connection: ConnectionSnapshot;
  token: string | null;
  deviceId: DeviceId | null;
  activeCompanyId: CompanyId | null;
  setActiveCompanyId: (companyId: CompanyId | null) => void;
  pairWithCode: (request: PairRequest) => Promise<void>;
  unpairLocal: () => void;
  reconnectNow: () => void;
}

const ApiContext = createContext<ApiContextValue | null>(null);

export interface ApiProviderProps {
  children: ReactNode;
  client?: ZeroheadClient;
}

export function ApiProvider({ children, client: providedClient }: ApiProviderProps) {
  const queryClient = useQueryClient();
  const clientRef = useRef<ZeroheadClient | null>(providedClient ?? null);
  if (!clientRef.current) {
    clientRef.current = new ZeroheadClient();
  }
  const client = clientRef.current;

  const [token, setToken] = useState<string | null>(() => getStoredToken());
  const [deviceId, setDeviceId] = useState<DeviceId | null>(() => getStoredDeviceId());
  const [activeCompanyId, setActiveCompanyIdState] = useState<CompanyId | null>(() =>
    getStoredCompanyId(),
  );
  const [connection, setConnection] = useState<ConnectionSnapshot>(() =>
    client.getSnapshot(),
  );

  const setActiveCompanyId = useCallback((companyId: CompanyId | null) => {
    setStoredCompanyId(companyId);
    setActiveCompanyIdState(companyId);
  }, []);

  // Wire client state, live events, reconnect invalidation, and resume/liveness checks
  useEffect(() => {
    const offState = client.onStateChange((snap) => {
      setConnection(snap);
      if (snap.device?.id) {
        setDeviceId(snap.device.id);
      }
      if (snap.state === "revoked") {
        clearStoredCredentials();
        setToken(null);
        setDeviceId(null);
      }
    });

    const offEvent = client.onEvent((frame) => {
      applyEventToQueryCache(queryClient, frame);
    });

    const offReconnect = client.onReconnect(() => {
      void queryClient.invalidateQueries();
    });

    const onOnline = () => {
      void client.checkLiveness();
    };

    const onOffline = () => {
      if (client.getSnapshot().state === "connected") {
        void client.checkLiveness(2_000);
      }
    };

    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") {
        void client.checkLiveness();
      }
    };

    const onPageShow = (event: PageTransitionEvent) => {
      if (event.persisted) {
        void client.checkLiveness();
      }
    };

    window.addEventListener("online", onOnline);
    window.addEventListener("offline", onOffline);
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("pageshow", onPageShow);

    return () => {
      offState();
      offEvent();
      offReconnect();
      window.removeEventListener("online", onOnline);
      window.removeEventListener("offline", onOffline);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("pageshow", onPageShow);
    };
  }, [client, queryClient]);

  // Connect whenever a token is present
  useEffect(() => {
    if (token) {
      client.connect(token);
    } else if (client.getSnapshot().state !== "revoked") {
      client.disconnect("unpaired");
    }
    return () => {
      // Keep socket alive across minor re-renders unless unmounting provider
    };
  }, [client, token]);

  // Subscribe to the active company's events and reload any data missed while unsubscribed
  useEffect(() => {
    if (!activeCompanyId) return;
    client.subscribeCompany(activeCompanyId);
    void invalidateCompanyQueries(queryClient, activeCompanyId);
    return () => {
      client.unsubscribeCompany(activeCompanyId);
    };
  }, [client, queryClient, activeCompanyId]);

  const pairWithCode = useCallback(
    async (request: PairRequest) => {
      const response = await pairDevice(request);
      setStoredCredentials(response.token, response.device_id);
      setDeviceId(response.device_id);
      queryClient.clear();
      setToken(response.token);
    },
    [queryClient],
  );

  const unpairLocal = useCallback(() => {
    clearStoredCredentials();
    setStoredCompanyId(null);
    setActiveCompanyIdState(null);
    setDeviceId(null);
    setToken(null);
    client.disconnect("unpaired");
    queryClient.clear();
  }, [client, queryClient]);

  const reconnectNow = useCallback(() => {
    client.reconnectNow();
  }, [client]);

  const value = useMemo<ApiContextValue>(
    () => ({
      client,
      connection,
      token,
      deviceId,
      activeCompanyId,
      setActiveCompanyId,
      pairWithCode,
      unpairLocal,
      reconnectNow,
    }),
    [
      client,
      connection,
      token,
      deviceId,
      activeCompanyId,
      setActiveCompanyId,
      pairWithCode,
      unpairLocal,
      reconnectNow,
    ],
  );

  return <ApiContext.Provider value={value}>{children}</ApiContext.Provider>;
}

export function useApi(): ApiContextValue {
  const ctx = useContext(ApiContext);
  if (!ctx) {
    throw new Error("useApi must be used inside ApiProvider");
  }
  return ctx;
}
