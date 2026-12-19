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
import {
  applyEventToQueryCache,
  applyStandaloneChatAttachmentCreated,
  applyStandaloneChatAttachmentDeleted,
  applyStandaloneChatDeleted,
  applyStandaloneChatDelta,
  applyStandaloneChatUpdated,
  invalidateCompanyQueries,
  queryKeys,
} from "./events";
import { pairDevice } from "./http";
import { clearAttachmentMediaCache } from "../lib/useAttachmentMedia";
import { hasRemotes } from "./serverInfo";
import {
  clearStoredActiveComputer,
  clearStoredCredentials,
  clearStoredRemoteCompanyId,
  getStoredActiveComputer,
  getStoredCompanyId,
  getStoredDeviceId,
  getStoredToken,
  setStoredActiveComputer,
  setStoredCompanyId,
  setStoredCredentials,
} from "./storage";
import type {
  CompanyId,
  DeviceId,
  PairRequest,
  RemoteComputer,
  RemoteId,
  RemotesAddByCodeParams,
} from "./types";
import { ZeroheadClient } from "./ws";
import type { ConnectionSnapshot } from "./ws";

export interface ApiContextValue {
  /** Active computer's client (this computer, or the proxied remote). */
  client: ZeroheadClient;
  /** Active computer's connection state. */
  connection: ConnectionSnapshot;
  /** Always this computer's client (identical to `client` when local or hosted). */
  localClient: ZeroheadClient;
  /** Always this computer's connection state. */
  localConnection: ConnectionSnapshot;
  /** Active remote computer ID, or `null` for this computer (or hosted). */
  activeRemoteId: RemoteId | null;
  /** Active remembered computer record when viewing a remote, else `null`. */
  activeRemote: RemoteComputer | null;
  /** True when viewing a remembered remote computer through this computer's `/ws` proxy. */
  isRemote: boolean;
  /** This computer's display name from `remotes.list` (fallback: "This computer"). */
  localName: string;
  /** Remembered computers saved on this computer (empty in hosted mode or below API level 7). */
  remotes: RemoteComputer[];
  /** Whether the initial `remotes.list` check on this computer has completed. */
  remotesLoaded: boolean;
  /** Error message if `remotes.list` failed. */
  remotesError: string | null;
  /** Reloads `remotes.list` from this computer. */
  refreshRemotes: () => Promise<void>;
  /** Switches active computer in the same window (`null` = This computer). */
  selectComputer: (remoteId: RemoteId | null) => void;
  /** Adds a remembered computer by pairing code on this computer. */
  addRemoteByCode: (params: RemotesAddByCodeParams) => Promise<RemoteComputer>;
  /** Renames a remembered computer on this computer. */
  renameRemote: (remoteId: RemoteId, name: string) => Promise<RemoteComputer>;
  /** Removes a remembered computer from this computer (and switches back if active). */
  removeRemote: (remoteId: RemoteId) => Promise<void>;
  /** Monotonic generation incremented on every computer switch or local sign-out. */
  getSwitchGen: () => number;
  token: string | null;
  /** Whether this app can talk to a computer: a paired token, or, through Connect, the session. */
  paired: boolean;
  /** Reached through Connect (the hosted app) rather than served by the computer itself. */
  hosted: boolean;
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
  /** Creates a remote-bound client for `remoteId` (injectable for tests). */
  createRemoteClient?: (remoteId: RemoteId) => ZeroheadClient;
  /**
   * Hosted mode: the client connects through the Connect relay, signed in by the verified
   * session. There is no pairing token, and nothing about the connection is stored here.
   */
  hosted?: boolean;
}

const CONNECTING_PLACEHOLDER: ConnectionSnapshot = {
  state: "connecting",
  device: null,
  lastError: null,
  reconnectAttempt: 0,
  lastConnectedAt: null,
  problem: null,
  retryAt: null,
  server: null,
  remote: null,
};

export function ApiProvider({
  children,
  client: providedClient,
  createRemoteClient,
  hosted = false,
}: ApiProviderProps) {
  const queryClient = useQueryClient();
  const localClientRef = useRef<ZeroheadClient | null>(providedClient ?? null);
  if (!localClientRef.current) {
    localClientRef.current = new ZeroheadClient();
  }
  const localClient = localClientRef.current;

  const [token, setToken] = useState<string | null>(() => (hosted ? null : getStoredToken()));
  const [localDeviceId, setLocalDeviceId] = useState<DeviceId | null>(() =>
    hosted ? null : getStoredDeviceId(),
  );
  const [activeRemoteId, setActiveRemoteId] = useState<RemoteId | null>(() =>
    hosted ? null : getStoredActiveComputer(),
  );
  const activeRemoteIdRef = useRef<RemoteId | null>(activeRemoteId);
  activeRemoteIdRef.current = activeRemoteId;

  const [remoteClient, setRemoteClient] = useState<ZeroheadClient | null>(null);
  const remoteClientRef = useRef<ZeroheadClient | null>(remoteClient);
  remoteClientRef.current = remoteClient;

  const switchGenRef = useRef(0);
  const getSwitchGen = useCallback(() => switchGenRef.current, []);

  const [activeCompanyId, setActiveCompanyIdState] = useState<CompanyId | null>(() =>
    getStoredCompanyId(hosted ? null : getStoredActiveComputer()),
  );

  const [localConnection, setLocalConnection] = useState<ConnectionSnapshot>(() =>
    localClient.getSnapshot(),
  );
  const localConnectionRef = useRef<ConnectionSnapshot>(localConnection);
  localConnectionRef.current = localConnection;

  const [connection, setConnection] = useState<ConnectionSnapshot>(() =>
    activeRemoteId ? CONNECTING_PLACEHOLDER : localClient.getSnapshot(),
  );

  const [remotes, setRemotes] = useState<RemoteComputer[]>([]);
  const [localName, setLocalName] = useState("This computer");
  const [remotesLoaded, setRemotesLoaded] = useState(hosted);
  const [remotesError, setRemotesError] = useState<string | null>(null);
  const remotesFetchInFlight = useRef(false);
  const wasLocalConnectedRef = useRef(localClient.getSnapshot().state === "connected");
  const [localConnectSeq, setLocalConnectSeq] = useState(() =>
    localClient.getSnapshot().state === "connected" ? 1 : 0,
  );
  const lastFetchedConnectSeq = useRef(0);

  const isRemote = !hosted && activeRemoteId !== null;
  const client = remoteClient ?? localClient;
  const deviceId = isRemote
    ? (connection.device?.id ?? null)
    : (localConnection.device?.id ?? localDeviceId);

  const makeRemoteClient = useCallback(
    (remoteId: RemoteId) =>
      createRemoteClient ? createRemoteClient(remoteId) : localClient.createRemote(remoteId),
    [createRemoteClient, localClient],
  );

  const setActiveCompanyId = useCallback((companyId: CompanyId | null) => {
    setStoredCompanyId(companyId, activeRemoteIdRef.current);
    setActiveCompanyIdState(companyId);
  }, []);

  const selectComputer = useCallback(
    (nextRemoteId: RemoteId | null) => {
      if (hosted) return;
      if (nextRemoteId === activeRemoteIdRef.current) return;
      if (nextRemoteId !== null && !hasRemotes(localConnectionRef.current.server)) {
        return;
      }
      clearAttachmentMediaCache();

      switchGenRef.current += 1;

      // Close any previous proxied socket cleanly before switching.
      if (remoteClientRef.current) {
        remoteClientRef.current.disconnect("disconnected");
        remoteClientRef.current = null;
      }

      // Update active refs synchronously before clearing the cache so any still-attached
      // listener on the previous client ignores frames arriving before React commits cleanup.
      activeRemoteIdRef.current = nextRemoteId;
      const nextClient = nextRemoteId === null ? null : makeRemoteClient(nextRemoteId);
      remoteClientRef.current = nextClient;

      // Wipe all cached queries and reset page state tint before mounting the new computer.
      queryClient.clear();
      if (typeof document !== "undefined") {
        document.documentElement.removeAttribute("data-agents-state");
      }

      setStoredActiveComputer(nextRemoteId);
      setActiveRemoteId(nextRemoteId);
      setActiveCompanyIdState(getStoredCompanyId(nextRemoteId));
      setRemoteClient(nextClient);
      setConnection(nextClient ? nextClient.getSnapshot() : localClient.getSnapshot());
    },
    [hosted, localClient, makeRemoteClient, queryClient],
  );

  const fetchRemotesList = useCallback(async () => {
    if (hosted) return;
    if (!hasRemotes(localConnectionRef.current.server)) {
      setRemotes([]);
      setRemotesLoaded(true);
      setRemotesError(null);
      if (activeRemoteIdRef.current !== null) {
        clearStoredActiveComputer();
        selectComputer(null);
      }
      return;
    }
    if (remotesFetchInFlight.current) return;
    remotesFetchInFlight.current = true;
    setRemotesError(null);
    try {
      const result = await localClient.rpc("remotes.list");
      setRemotes(result.remotes);
      setLocalName(result.local_name || "This computer");
      setRemotesLoaded(true);
      setRemotesError(null);

      // If we restored a stored remote_id on startup, validate it before dialing.
      const currentRemoteId = activeRemoteIdRef.current;
      if (currentRemoteId !== null) {
        if (!result.remotes.some((r) => r.id === currentRemoteId)) {
          clearStoredActiveComputer();
          selectComputer(null);
        } else if (!remoteClientRef.current) {
          switchGenRef.current += 1;
          const nextClient = makeRemoteClient(currentRemoteId);
          remoteClientRef.current = nextClient;
          setRemoteClient(nextClient);
          setConnection(nextClient.getSnapshot());
        }
      }
    } catch (err) {
      setRemotesError(err instanceof Error ? err.message : "Could not load remembered computers.");
      setRemotesLoaded(true);
    } finally {
      remotesFetchInFlight.current = false;
    }
  }, [hosted, localClient, makeRemoteClient, selectComputer]);

  const handleLocalRevoked = useCallback((revokedSnap?: ConnectionSnapshot) => {
    switchGenRef.current += 1;
    if (remoteClientRef.current) {
      remoteClientRef.current.disconnect("unpaired");
      remoteClientRef.current = null;
      setRemoteClient(null);
    }
    clearStoredCredentials();
    clearStoredActiveComputer();
    activeRemoteIdRef.current = null;
    setActiveRemoteId(null);
    setToken(null);
    setLocalDeviceId(null);
    if (revokedSnap) {
      setConnection(revokedSnap);
    }
  }, []);

  // Local control client: always tracks local connection state and `remotes.changed` events.
  useEffect(() => {
    const offState = localClient.onStateChange((snap) => {
      localConnectionRef.current = snap;
      setLocalConnection(snap);
      if (snap.device?.id) {
        setLocalDeviceId(snap.device.id);
      }
      if (snap.state === "connected") {
        if (!wasLocalConnectedRef.current) {
          wasLocalConnectedRef.current = true;
          setLocalConnectSeq((n) => n + 1);
        }
      } else {
        wasLocalConnectedRef.current = false;
      }
      if (snap.state === "revoked" && !hosted) {
        handleLocalRevoked(snap);
      }
    });

    const offInstall = localClient.onInstallEvent((frame) => {
      if (!hosted && frame.event === "remotes.changed") {
        setRemotes(frame.data.remotes);
        setRemotesLoaded(true);
        setRemotesError(null);
      }
    });

    return () => {
      offState();
      offInstall();
    };
  }, [localClient, hosted, handleLocalRevoked]);

  // Fetch `remotes.list` once per local connect or reconnect (at API level >= 7).
  useEffect(() => {
    if (hosted) return;
    if (localConnectSeq === 0) return;
    if (lastFetchedConnectSeq.current === localConnectSeq) return;
    lastFetchedConnectSeq.current = localConnectSeq;
    if (!hasRemotes(localConnectionRef.current.server)) {
      setRemotes([]);
      setRemotesLoaded(true);
      setRemotesError(null);
      if (activeRemoteIdRef.current !== null) {
        clearStoredActiveComputer();
        selectComputer(null);
      }
      return;
    }
    void fetchRemotesList();
  }, [hosted, localConnectSeq, fetchRemotesList, selectComputer]);

  // Connect local client whenever a token is present (or, hosted, as soon as the app is shown).
  useEffect(() => {
    if (hosted) {
      localClient.connectRelay();
      return () => {
        localClient.disconnect("unpaired");
      };
    }
    if (token) {
      localClient.connect(token);
    } else if (localClient.getSnapshot().state !== "revoked") {
      localClient.disconnect("unpaired");
    }
    return () => {
      // Keep local socket alive across minor re-renders unless unmounting provider.
    };
  }, [localClient, token, hosted]);

  // Connect active remote client once created and token is present.
  useEffect(() => {
    if (!remoteClient) return;
    if (token) {
      const state = remoteClient.getSnapshot().state;
      if (state === "unpaired" || state === "disconnected") {
        remoteClient.connect(token);
      }
    } else if (remoteClient.getSnapshot().state !== "revoked") {
      remoteClient.disconnect("unpaired");
    }
  }, [remoteClient, token]);

  // Disconnect any open remote client when ApiProvider unmounts.
  useEffect(() => {
    return () => {
      clearAttachmentMediaCache();
      if (remoteClientRef.current) {
        remoteClientRef.current.disconnect("disconnected");
        remoteClientRef.current = null;
      }
    };
  }, []);

  // Wire active client state, live events, reconnect invalidation, and resume/liveness checks.
  useEffect(() => {
    if (isRemote && !remoteClient) {
      setConnection(CONNECTING_PLACEHOLDER);
      return;
    }

    // Client identity only: unpair and revoke bump `switchGenRef` (for late mutations) but keep
    // the same local client, whose listeners must stay live for the next pairing.
    const isCurrentActive = () =>
      activeRemoteIdRef.current === null
        ? client === localClient && remoteClientRef.current === null
        : client === remoteClientRef.current;

    setConnection(client.getSnapshot());

    const offState = client.onStateChange((snap) => {
      if (!isCurrentActive()) return;
      setConnection(snap);
      if (snap.state === "revoked" && !hosted) {
        handleLocalRevoked(snap);
      }
    });

    const offEvent = client.onEvent((frame) => {
      if (!isCurrentActive()) return;
      applyEventToQueryCache(queryClient, frame);
    });

    const offInstall = client.onInstallEvent((frame) => {
      if (!isCurrentActive()) return;
      if (frame.event === "connect.changed") {
        queryClient.setQueryData(queryKeys.connectStatus(), frame.data.status);
      }
      if (frame.event === "update.changed") {
        queryClient.setQueryData(queryKeys.updateStatus(), frame.data.status);
      }
      if (frame.event === "composio.changed") {
        queryClient.setQueryData(queryKeys.composioStatus(), frame.data.status);
      }
      if (frame.event === "openrouter.changed") {
        queryClient.setQueryData(queryKeys.openRouterStatus(), frame.data.status);
        void queryClient.invalidateQueries({ queryKey: ["openrouter-waiting"] });
      }
      if (frame.event === "chat.changed") {
        queryClient.setQueryData(queryKeys.chatBridgeStatus(), frame.data.status);
      }
      if (frame.event === "personal_skills.changed" || frame.event === "harness.commands_updated") {
        const queryKey = frame.event === "personal_skills.changed" ? queryKeys.personalSkills : queryKeys.harnessCommands;
        void queryClient.invalidateQueries({ queryKey });
        void queryClient.invalidateQueries({ queryKey: queryKeys.slashCatalog });
      }
      if (frame.event === "standalone_chat.updated") {
        applyStandaloneChatUpdated(queryClient, frame.data.chat, frame.data.message);
      }
      if (frame.event === "standalone_chat.delta") {
        applyStandaloneChatDelta(queryClient, frame.data);
      }
      if (frame.event === "standalone_chat.deleted") {
        applyStandaloneChatDeleted(queryClient, frame.data.chat_id);
      }
      if (frame.event === "standalone_chat.attachment_created") {
        applyStandaloneChatAttachmentCreated(
          queryClient,
          frame.data.chat_id,
          frame.data.attachment,
        );
      }
      if (frame.event === "standalone_chat.attachment_deleted") {
        applyStandaloneChatAttachmentDeleted(
          queryClient,
          frame.data.chat_id,
          frame.data.attachment_id,
        );
      }
    });

    const offReconnect = client.onReconnect(() => {
      if (!isCurrentActive()) return;
      void queryClient.invalidateQueries();
    });

    // A change whose answer was lost: nobody knows if it was applied, so show what is really there.
    const offUnknown = client.onOutcomeUnknown(() => {
      if (!isCurrentActive()) return;
      void queryClient.invalidateQueries();
    });

    const checkAll = (timeoutMs?: number) => {
      if (!isCurrentActive()) return;
      void client.checkLiveness(timeoutMs);
      if (client !== localClient) {
        void localClient.checkLiveness(timeoutMs);
      }
    };

    const onOnline = () => {
      checkAll();
    };

    const onOffline = () => {
      if (!isCurrentActive()) return;
      if (client.getSnapshot().state === "connected") {
        checkAll(2_000);
      }
    };

    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") {
        checkAll();
      }
    };

    const onPageShow = (event: PageTransitionEvent) => {
      if (event.persisted) {
        checkAll();
      }
    };

    window.addEventListener("online", onOnline);
    window.addEventListener("offline", onOffline);
    document.addEventListener("visibilitychange", onVisibilityChange);
    window.addEventListener("pageshow", onPageShow);

    return () => {
      offState();
      offEvent();
      offInstall();
      offReconnect();
      offUnknown();
      window.removeEventListener("online", onOnline);
      window.removeEventListener("offline", onOffline);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      window.removeEventListener("pageshow", onPageShow);
    };
  }, [client, localClient, queryClient, hosted, isRemote, remoteClient, handleLocalRevoked]);

  // Subscribe to the active company's events and reload any data missed while unsubscribed.
  useEffect(() => {
    if (!activeCompanyId) return;
    if (isRemote && !remoteClient) return;
    client.subscribeCompany(activeCompanyId);
    void invalidateCompanyQueries(queryClient, activeCompanyId);
    return () => {
      client.unsubscribeCompany(activeCompanyId);
    };
  }, [client, queryClient, activeCompanyId, isRemote, remoteClient]);

  const pairWithCode = useCallback(
    async (request: PairRequest) => {
      const response = await pairDevice(request);
      setStoredCredentials(response.token, response.device_id);
      setLocalDeviceId(response.device_id);
      queryClient.clear();
      setToken(response.token);
    },
    [queryClient],
  );

  const unpairLocal = useCallback(() => {
    switchGenRef.current += 1;
    clearAttachmentMediaCache();
    if (remoteClientRef.current) {
      remoteClientRef.current.disconnect("unpaired");
      remoteClientRef.current = null;
      setRemoteClient(null);
    }
    clearStoredCredentials();
    clearStoredActiveComputer();
    setStoredCompanyId(null);
    activeRemoteIdRef.current = null;
    setActiveRemoteId(null);
    setActiveCompanyIdState(null);
    setLocalDeviceId(null);
    setToken(null);
    setRemotes([]);
    setRemotesLoaded(false);
    setRemotesError(null);
    lastFetchedConnectSeq.current = 0;
    localClient.disconnect("unpaired");
    queryClient.clear();
  }, [localClient, queryClient]);

  const reconnectNow = useCallback(() => {
    if (activeRemoteIdRef.current !== null && !remoteClientRef.current) {
      if (localClient.getSnapshot().state !== "connected") {
        localClient.reconnectNow();
      } else {
        void fetchRemotesList();
      }
      return;
    }
    if (client !== localClient && localClient.getSnapshot().state !== "connected") {
      localClient.reconnectNow();
    }
    client.reconnectNow();
  }, [client, localClient, fetchRemotesList]);

  const addRemoteByCode = useCallback(
    async (params: RemotesAddByCodeParams): Promise<RemoteComputer> => {
      const { remote } = await localClient.rpc("remotes.add_by_code", params);
      setRemotes((prev) =>
        prev.some((r) => r.id === remote.id)
          ? prev.map((r) => (r.id === remote.id ? remote : r))
          : [...prev, remote],
      );
      return remote;
    },
    [localClient],
  );

  const renameRemote = useCallback(
    async (remoteId: RemoteId, name: string): Promise<RemoteComputer> => {
      const { remote } = await localClient.rpc("remotes.rename", { remote_id: remoteId, name });
      setRemotes((prev) => prev.map((r) => (r.id === remote.id ? remote : r)));
      return remote;
    },
    [localClient],
  );

  const removeRemote = useCallback(
    async (remoteId: RemoteId): Promise<void> => {
      await localClient.rpc("remotes.remove", { remote_id: remoteId });
      clearStoredRemoteCompanyId(remoteId);
      setRemotes((prev) => prev.filter((r) => r.id !== remoteId));
      if (activeRemoteIdRef.current === remoteId) {
        selectComputer(null);
      }
    },
    [localClient, selectComputer],
  );

  const activeRemote = useMemo(
    () => (activeRemoteId ? (remotes.find((r) => r.id === activeRemoteId) ?? null) : null),
    [activeRemoteId, remotes],
  );

  const value = useMemo<ApiContextValue>(
    () => ({
      client,
      connection,
      localClient,
      localConnection,
      activeRemoteId,
      activeRemote,
      isRemote,
      localName,
      remotes,
      remotesLoaded,
      remotesError,
      refreshRemotes: fetchRemotesList,
      selectComputer,
      addRemoteByCode,
      renameRemote,
      removeRemote,
      getSwitchGen,
      token,
      paired: hosted || token !== null,
      hosted,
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
      localClient,
      localConnection,
      activeRemoteId,
      activeRemote,
      isRemote,
      localName,
      remotes,
      remotesLoaded,
      remotesError,
      fetchRemotesList,
      selectComputer,
      addRemoteByCode,
      renameRemote,
      removeRemote,
      getSwitchGen,
      token,
      hosted,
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
