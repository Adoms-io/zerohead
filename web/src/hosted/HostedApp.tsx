import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createBrowserRouter, RouterProvider } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import { appRoutes } from "../App";
import { ApiProvider } from "../api/provider";
import { setStoredCompanyId } from "../api/storage";
import { clearAttachmentMediaCache } from "../lib/useAttachmentMedia";
import { ZeroheadClient } from "../api/ws";
import { Button, ErrorState, LoadingState } from "../components/ui";
import { HostedContext, type HostedSession } from "./context";
import { ConfirmEmailScreen } from "./marketing";
import { base64UrlEncode, type DeviceClient } from "./device";
import { hostedPushServer } from "./pushServer";
import { FramePacer, RelaySocket } from "./relaySocket";
import {
  createDeviceClient,
  forgetDevice as forgetDeviceAtService,
  getAccount,
  listDevices,
  removePushSubscription,
  signOut as signOutAtService,
  type AccountInfo,
  type ComputerRecord,
  type DeviceRecord,
  type HostedComputer,
  type HostedDevice,
  type PairedSession,
} from "./service";
import {
  ComputersScreen,
  DeviceScreen,
  HostedFrame,
  PairByCodeCard,
  SignInScreen,
  accountErrorMessage,
} from "./screens";

/** The one computer the owner opened last on this browser. A preference, not a secret. */
const LAST_COMPUTER_KEY = "zerohead.hosted.last_computer";

function readLastComputer(): string | null {
  try {
    return window.localStorage.getItem(LAST_COMPUTER_KEY);
  } catch {
    return null;
  }
}

function writeLastComputer(id: string | null): void {
  try {
    if (id) window.localStorage.setItem(LAST_COMPUTER_KEY, id);
    else window.localStorage.removeItem(LAST_COMPUTER_KEY);
  } catch {
    // Not remembering is fine.
  }
}

type Phase =
  | { kind: "loading" }
  | { kind: "unreachable"; message: string }
  | { kind: "signed_out" }
  /** Signed in, and a link carried a pairing code: pairing is offered first. */
  | { kind: "pair_offer"; account: AccountInfo }
  | { kind: "device"; account: AccountInfo }
  | { kind: "computers"; account: AccountInfo; device: DeviceRecord }
  | { kind: "open"; account: AccountInfo; device: DeviceRecord; computer: ComputerRecord }
  /** A device paired with a code: no account, one computer, nothing to choose. */
  | { kind: "open"; account: null; device: HostedDevice; computer: HostedComputer };

/** This browser's registration: the device whose public key is the one in this browser's storage. */
async function findOwnDevice(client: DeviceClient): Promise<DeviceRecord | null> {
  const ours = base64UrlEncode(await client.publicKey());
  return (await listDevices()).find((device) => device.public_key === ours) ?? null;
}

const router = createBrowserRouter(appRoutes);

/**
 * The code a link carries, `#code=ABCDE-FGHJK`: a fragment, so the browser never sent it to the
 * service. It is read once into state and taken out of the address at once, so it does not
 * linger in the address bar, the history or a bookmark.
 */
function codeInAddress(): string {
  try {
    return new URLSearchParams(window.location.hash.replace(/^#/, "")).get("code")?.slice(0, 32) ?? "";
  } catch {
    return "";
  }
}

/** The app for a device paired with a code: straight to its computer. */
function openPaired(paired: PairedSession): Phase {
  writeLastComputer(paired.computer.id);
  return {
    kind: "open",
    account: null,
    device: { id: paired.device.id, name: paired.device.name },
    computer: { id: paired.computer.id, name: paired.computer.name },
  };
}

/**
 * The browser's push subscription goes when the device is forgotten, and when the account signs
 * out. `beforeDropping` runs while the subscription is still there, so the service can be told
 * only when there is something to tell (a request for nothing is a 404 the browser logs).
 */
async function dropBrowserPushSubscription(beforeDropping?: () => Promise<void>): Promise<void> {
  try {
    const registration = await navigator.serviceWorker?.getRegistration();
    const subscription = await registration?.pushManager?.getSubscription();
    if (!subscription) return;
    await beforeDropping?.().catch(() => undefined);
    await subscription.unsubscribe();
  } catch {
    // Nothing to drop, or the browser refused: the registration at the service is already gone.
  }
}

/** Where the link of a confirmation email opens (plan/18 §4). */
const CONFIRM_EMAIL_PATH = "/confirm-email";

/**
 * The token a confirmation link carries, `#t=<token>`: a fragment, as a pairing code is, so the
 * service's logs never see it. Reading it changes nothing, so a render that React makes twice or
 * throws away and makes again reads the same token; `HostedApp` takes it out of the address.
 */
function confirmTokenInAddress(): string | null {
  try {
    if (window.location.pathname !== CONFIRM_EMAIL_PATH) return null;
    return new URLSearchParams(window.location.hash.replace(/^#/, "")).get("t")?.slice(0, 64) ?? "";
  } catch {
    return null;
  }
}

/**
 * The hosted app: sign in, register this browser, pick the computer, and then the same app the
 * computer serves, reached through the encrypted relay. A confirmation link opens its own small
 * screen instead, which needs no session and asks nothing about one.
 */
export default function HostedApp() {
  const [confirmToken] = useState(confirmTokenInAddress);
  // Once the screen holds the token it leaves the address bar, the history and any bookmark.
  useEffect(() => {
    if (confirmToken === null) return;
    try {
      window.history.replaceState(null, "", window.location.pathname);
    } catch {
      // Not a page that can change its address.
    }
  }, [confirmToken]);
  return confirmToken === null ? <HostedSessionApp /> : <ConfirmEmailScreen token={confirmToken} />;
}

function HostedSessionApp() {
  const queryClient = useQueryClient();
  // The device library keeps the key pair in memory once it has it. After "forget this device" the
  // key is gone from the browser, so the next one has to start from nothing.
  const deviceClientRef = useRef<DeviceClient>(null as unknown as DeviceClient);
  if (!deviceClientRef.current) deviceClientRef.current = createDeviceClient();
  const deviceClient = deviceClientRef.current;
  const [phase, setPhase] = useState<Phase>({ kind: "loading" });
  const [autoOpen, setAutoOpen] = useState(true);
  const [linkCode, setLinkCode] = useState(codeInAddress);
  const linkCodeRef = useRef(linkCode);
  linkCodeRef.current = linkCode;
  useEffect(() => {
    try {
      if (window.location.hash.includes("code=")) {
        window.history.replaceState(null, "", window.location.pathname + window.location.search);
      }
    } catch {
      // Not a page that can change its address.
    }
  }, []);
  const generation = useRef(0);
  const deviceIdRef = useRef<string | null>(null);
  deviceIdRef.current = phase.kind === "computers" || phase.kind === "open" ? phase.device.id : null;
  /** A device paired with a code has no account to sign out of; it forgets itself instead. */
  const pairedRef = useRef(false);
  pairedRef.current = phase.kind === "open" && phase.account === null;

  const load = useCallback(async () => {
    const mine = ++generation.current;
    const deviceClient = deviceClientRef.current;
    setPhase({ kind: "loading" });
    try {
      const account = await getAccount();
      if (mine !== generation.current) return;
      if (!account) {
        // A browser paired with a code is its device's own: no account, one computer.
        const paired = await deviceClient.pairedSession();
        if (mine !== generation.current) return;
        setPhase(paired ? openPaired(paired) : { kind: "signed_out" });
        return;
      }
      if (linkCodeRef.current) {
        // The person followed a pairing link: offer that before the account's own screens.
        setPhase({ kind: "pair_offer", account });
        return;
      }
      const device = await findOwnDevice(deviceClient);
      if (mine !== generation.current) return;
      setPhase(device ? { kind: "computers", account, device } : { kind: "device", account });
    } catch (error) {
      if (mine !== generation.current) return;
      setPhase({ kind: "unreachable", message: accountErrorMessage(error) });
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const signOut = useCallback(async () => {
    // A signed-out browser shows no notifications: its subscription is removed at the service (which
    // needs the session, so first) and in the browser. The computer keeps the keys it was given,
    // but with no endpoint at the service nothing it sends can be delivered.
    const deviceId = deviceIdRef.current;
    await dropBrowserPushSubscription(deviceId ? () => removePushSubscription(deviceId) : undefined);
    await signOutAtService();
    clearAttachmentMediaCache();
    queryClient.clear();
    writeLastComputer(null);
    setStoredCompanyId(null);
    setAutoOpen(true);
    setPhase({ kind: "signed_out" });
  }, [queryClient]);

  const forget = useCallback(
    async (deviceId: string | null) => {
      await dropBrowserPushSubscription();
      await forgetDeviceAtService(deviceId, pairedRef.current);
      deviceClientRef.current = createDeviceClient();
      clearAttachmentMediaCache();
      queryClient.clear();
      writeLastComputer(null);
      setStoredCompanyId(null);
      setAutoOpen(true);
      await load();
    },
    [load, queryClient],
  );

  const open = useCallback(
    (computer: ComputerRecord) => {
      setPhase((current) => {
        if (current.kind !== "computers") return current;
        writeLastComputer(computer.id);
        clearAttachmentMediaCache();
        queryClient.clear();
        return { kind: "open", account: current.account, device: current.device, computer };
      });
    },
    [queryClient],
  );

  switch (phase.kind) {
    case "loading":
      return (
        <HostedFrame title="zerohead" subtitle="Reach your computer from anywhere">
          <LoadingState label="Loading…" />
        </HostedFrame>
      );
    case "unreachable":
      return (
        <HostedFrame title="zerohead" subtitle="Reach your computer from anywhere">
          <ErrorState
            title="Cannot reach the service"
            message={phase.message}
            onRetry={() => void load()}
          />
        </HostedFrame>
      );
    case "signed_out":
      return (
        <SignInScreen
          onDone={() => void load()}
          pairing={{
            deviceClient,
            initialCode: linkCode,
            onPaired: (paired) => {
              setLinkCode("");
              setPhase(openPaired(paired));
            },
          }}
        />
      );
    case "pair_offer":
      return (
        <HostedFrame
          title="zerohead"
          subtitle="Reach your computer from anywhere"
          account={phase.account}
          onSignOut={() => void signOut()}
        >
          <PairByCodeCard
            deviceClient={deviceClient}
            initialCode={linkCode}
            onPaired={(paired) => {
              setLinkCode("");
              setPhase(openPaired(paired));
            }}
          />
          <Button
            variant="secondary"
            className="w-full"
            onClick={() => {
              setLinkCode("");
              linkCodeRef.current = "";
              void load();
            }}
          >
            Use my account instead
          </Button>
        </HostedFrame>
      );
    case "device":
      return (
        <DeviceScreen
          account={phase.account}
          deviceClient={deviceClient}
          onRegistered={(device) => setPhase({ kind: "computers", account: phase.account, device })}
          onSignOut={() => void signOut()}
        />
      );
    case "computers":
      return (
        <ComputersScreen
          account={phase.account}
          deviceClient={deviceClient}
          autoOpen={autoOpen}
          preferredId={readLastComputer()}
          onOpen={open}
          onSignOut={() => void signOut()}
          onForget={() => void forget(phase.device.id)}
        />
      );
    case "open":
      return (
        <Connected
          key={`${phase.computer.id}:${phase.device.id}`}
          account={phase.account}
          device={phase.device}
          computer={phase.computer}
          deviceClient={deviceClient}
          signOut={signOut}
          switchComputer={() => {
            // A device paired with a code has one computer and nothing to choose.
            if (phase.account === null) return;
            setAutoOpen(false);
            queryClient.clear();
            setPhase({ kind: "computers", account: phase.account, device: phase.device });
          }}
          forgetDevice={() => forget(phase.device.id)}
          refresh={() => {
            // The owner asked for this (signing in again, registering again), and a stop never
            // reconnects by itself, so opening the computer again cannot loop.
            setAutoOpen(true);
            void load();
          }}
        />
      );
  }
}

function Connected({
  account,
  device,
  computer,
  deviceClient,
  signOut,
  switchComputer,
  forgetDevice,
  refresh,
}: {
  account: AccountInfo | null;
  device: HostedDevice;
  computer: HostedComputer;
  deviceClient: DeviceClient;
  signOut: () => Promise<void>;
  switchComputer: () => void;
  forgetDevice: () => Promise<void>;
  refresh: () => void;
}) {
  const client = useMemo(
    () =>
      new ZeroheadClient({
        url: window.location.origin,
        relay: { deviceId: device.id, deviceName: device.name },
        // A new socket is a new channel with a new access pass; its frames are paced on their own.
        createSocket: () =>
          new RelaySocket(
            () => deviceClient.connect({ computerId: computer.id, deviceId: device.id }),
            new FramePacer(),
          ),
      }),
    [computer.id, device.id, deviceClient],
  );
  const session = useMemo<HostedSession>(
    () => ({
      serviceUrl: window.location.origin,
      account,
      device,
      computer,
      pushServer: hostedPushServer(client, deviceClient, device.id),
      signOut,
      switchComputer,
      forgetDevice,
      refresh,
    }),
    [account, device, computer, client, deviceClient, signOut, switchComputer, forgetDevice, refresh],
  );
  return (
    <HostedContext.Provider value={session}>
      <ApiProvider client={client} hosted>
        <RouterProvider router={router} />
      </ApiProvider>
    </HostedContext.Provider>
  );
}
