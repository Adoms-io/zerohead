import { useState } from "react";
import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { Check, ChevronsUpDown, Monitor, Plus, Settings2 } from "lucide-react";
import { useLocation, useNavigate } from "react-router";
import { useApi } from "../api/provider";
import { hasRemotes } from "../api/serverInfo";
import type { RemoteId } from "../api/types";
import { listRouteForDetailPath } from "../lib/routes";
import { OTHER_COMPUTERS_SETTINGS_PATH } from "../lib/settings";
import { useUnsavedGuard } from "./UnsavedGuard";

/**
 * Quiet sidebar switcher for switching between this computer and remembered remote computers in
 * the same window. Hidden when hosted, when this computer's API level is below 7, or when no
 * other computers are remembered.
 */
export function ComputerSwitcher({ onAddComputer }: { onAddComputer: () => void }) {
  const {
    hosted,
    localConnection,
    remotes,
    activeRemoteId,
    activeRemote,
    selectComputer,
  } = useApi();
  const { confirmLeave } = useUnsavedGuard();
  const location = useLocation();
  const navigate = useNavigate();
  const [menuOpen, setMenuOpen] = useState(false);

  if (hosted || !hasRemotes(localConnection.server)) return null;
  if (remotes.length === 0 && activeRemoteId === null) return null;

  const activeLabel = activeRemoteId === null
    ? "This computer"
    : (activeRemote?.name ?? "Other computer");

  function switchTo(nextId: RemoteId | null) {
    if (nextId === activeRemoteId) return;
    setMenuOpen(false);
    confirmLeave(() => {
      selectComputer(nextId);
      const listRoute = listRouteForDetailPath(location.pathname);
      if (listRoute) {
        void navigate(listRoute);
      }
    });
  }

  return (
    <DropdownMenu.Root open={menuOpen} onOpenChange={setMenuOpen} modal={false}>
      <DropdownMenu.Trigger asChild>
        <button
          type="button"
          aria-label="Switch computer"
          className="computer-btn"
        >
          <Monitor className="icon" aria-hidden="true" />
          <span className="computer-name">{activeLabel}</span>
          <ChevronsUpDown className="icon" aria-hidden="true" />
        </button>
      </DropdownMenu.Trigger>

      <DropdownMenu.Portal>
        <DropdownMenu.Content
          align="start"
          sideOffset={6}
          collisionPadding={8}
          className="menu computer-menu"
        >
          <DropdownMenu.Item
            onSelect={() => switchTo(null)}
            className="menu-item"
            data-current={activeRemoteId === null ? "true" : undefined}
          >
            <span className="computer-menu-label">This computer</span>
            {activeRemoteId === null ? (
              <Check className="menu-check" aria-hidden="true" />
            ) : null}
          </DropdownMenu.Item>

          {remotes.map((remote) => {
            const selected = remote.id === activeRemoteId;
            return (
              <DropdownMenu.Item
                key={remote.id}
                onSelect={() => switchTo(remote.id)}
                className="menu-item"
                data-current={selected ? "true" : undefined}
              >
                <span className="computer-menu-label">{remote.name}</span>
                {selected ? (
                  <Check className="menu-check" aria-hidden="true" />
                ) : null}
              </DropdownMenu.Item>
            );
          })}

          <DropdownMenu.Separator className="menu-sep" />

          <DropdownMenu.Item
            onSelect={() => {
              setMenuOpen(false);
              onAddComputer();
            }}
            className="menu-item"
          >
            <Plus className="icon" aria-hidden="true" />
            Add a computer…
          </DropdownMenu.Item>

          <DropdownMenu.Item
            onSelect={() => {
              setMenuOpen(false);
              void navigate(OTHER_COMPUTERS_SETTINGS_PATH);
            }}
            className="menu-item"
          >
            <Settings2 className="icon" aria-hidden="true" />
            Manage computers
          </DropdownMenu.Item>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}
