import { createContext, useContext } from "react";
import type { PushServer } from "../lib/push";
import type { AccountInfo, ComputerRecord, DeviceRecord } from "./service";

/**
 * What the screens behind a connection to one computer know about the hosted session.
 * `null` everywhere in the app served by the computer itself.
 */
export interface HostedSession {
  /** The service's own address, which is where this app was loaded from. */
  serviceUrl: string;
  account: AccountInfo;
  /** This browser, registered at the service. */
  device: DeviceRecord;
  computer: ComputerRecord;
  /** Web Push through the service and the channel (see `pushServer.ts`). */
  pushServer: PushServer;
  /** Ends the account session at the service and closes the channel. The device and its key stay. */
  signOut: () => Promise<void>;
  /** Back to the list of computers. */
  switchComputer: () => void;
  /** Removes this browser's key and its registration. */
  forgetDevice: () => Promise<void>;
  /** Looks again at the account, the device and the computers (after the service said something changed). */
  refresh: () => void;
}

export const HostedContext = createContext<HostedSession | null>(null);

export function useHosted(): HostedSession | null {
  return useContext(HostedContext);
}
