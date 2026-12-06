import { useRef, useState } from "react";
import type { FormEvent, KeyboardEvent } from "react";
import { ArrowRightLeft, Monitor, Pencil, Plus, Trash2 } from "lucide-react";
import { useLocation, useNavigate } from "react-router";
import { useApi } from "../api/provider";
import { hasRemotes } from "../api/serverInfo";
import type { RemoteComputer } from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime } from "../lib/format";
import { listRouteForDetailPath } from "../lib/routes";
import { AddComputerSheet } from "./AddComputerSheet";
import { Sheet } from "./Sheet";
import { Button, Card, ErrorState, Field, InlineAlert, Input, LoadingState } from "./ui";

/**
 * Settings → Other computers: list, add (by pairing code), rename, switch to, and remove
 * remembered remote computers stored on this computer. Hidden in hosted mode and below API level 7.
 */
export function OtherComputersCard() {
  const {
    hosted,
    localConnection,
    remotes,
    remotesLoaded,
    remotesError,
    refreshRemotes,
    activeRemoteId,
    selectComputer,
    renameRemote,
    removeRemote,
  } = useApi();
  const location = useLocation();
  const navigate = useNavigate();

  const [addOpen, setAddOpen] = useState(false);
  const [renaming, setRenaming] = useState<RemoteComputer | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [renameBusy, setRenameBusy] = useState(false);
  const renameInFlightRef = useRef(false);
  const [renameError, setRenameError] = useState<string | null>(null);

  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);
  const [removingId, setRemovingId] = useState<string | null>(null);
  const removeInFlightRef = useRef(false);
  const [actionError, setActionError] = useState<string | null>(null);

  if (hosted || !hasRemotes(localConnection.server)) return null;

  function openRename(remote: RemoteComputer) {
    setRenameValue(remote.name);
    setRenameError(null);
    setRenaming(remote);
  }

  function preventRepeatActivate(event: KeyboardEvent<HTMLElement>) {
    if (
      event.repeat &&
      (event.key === "Enter" ||
        (event.key === " " && event.target instanceof HTMLButtonElement))
    ) {
      event.preventDefault();
    }
  }

  async function handleRename(event: FormEvent) {
    event.preventDefault();
    if (!renaming || renameInFlightRef.current) return;
    const trimmed = renameValue.trim();
    if (!trimmed) {
      setRenameError("Computer name is required.");
      return;
    }
    const targetId = renaming.id;
    renameInFlightRef.current = true;
    setRenameBusy(true);
    setRenameError(null);
    try {
      await renameRemote(targetId, trimmed);
      setRenaming((prev) => (prev?.id === targetId ? null : prev));
    } catch (err) {
      setRenameError(formatErrorMessage(err, "Could not rename that computer."));
    } finally {
      renameInFlightRef.current = false;
      setRenameBusy(false);
    }
  }

  async function handleRemove(remote: RemoteComputer) {
    if (removeInFlightRef.current) return;
    removeInFlightRef.current = true;
    setRemovingId(remote.id);
    setActionError(null);
    try {
      await removeRemote(remote.id);
      setConfirmRemoveId((prev) => (prev === remote.id ? null : prev));
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not remove that computer."));
    } finally {
      removeInFlightRef.current = false;
      setRemovingId(null);
    }
  }

  function handleSwitch(remoteId: string | null) {
    selectComputer(remoteId);
    const listRoute = listRouteForDetailPath(location.pathname);
    if (listRoute) {
      void navigate(listRoute);
    }
  }

  return (
    <>
      <Card id="other-computers" className="space-y-3 p-4" data-testid="other-computers">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
            <Monitor className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
            Other computers
          </h2>
          <Button size="sm" variant="secondary" onClick={() => setAddOpen(true)}>
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            Add a computer
          </Button>
        </div>

        <p className="text-xs text-[var(--text-secondary)]">
          {remotes.length === 0
            ? "Add another zerohead computer with a pairing code to switch between computers in this window without signing out."
            : "Saved on this computer. Switch between this computer and these from the sidebar."}
        </p>

        {actionError ? <InlineAlert>{actionError}</InlineAlert> : null}

        {!remotesLoaded ? (
          <LoadingState label="Loading remembered computers…" />
        ) : remotesError ? (
          <ErrorState message={remotesError} onRetry={() => void refreshRemotes()} />
        ) : remotes.length === 0 ? null : (
          <ul className="divide-y divide-[var(--border)] rounded-lg border border-[var(--border)]">
            {remotes.map((remote) => {
              const isCurrent = activeRemoteId === remote.id;
              const confirming = confirmRemoveId === remote.id;
              const busy = removingId !== null;

              return (
                <li
                  key={remote.id}
                  className="flex flex-col gap-2.5 px-3.5 py-3 sm:flex-row sm:items-center sm:justify-between"
                >
                  <div className="min-w-0 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium break-words text-[var(--text)]">
                        {remote.name}
                      </span>
                      {isCurrent ? (
                        <span className="rounded bg-[var(--current)] px-1.5 py-0.5 text-xs font-medium text-[var(--text)]">
                          Current
                        </span>
                      ) : null}
                    </div>
                    <p className="text-xs text-[var(--text-muted)] tabular-nums">
                      Added {formatRelativeTime(remote.added_at)}
                      {remote.last_connected_at
                        ? ` · Last connected ${formatRelativeTime(remote.last_connected_at)}`
                        : ""}
                    </p>
                    {confirming ? (
                      <p className="text-xs text-[var(--text)]">
                        This removes {remote.name} from this computer and disconnects it. To reach
                        it again, add it with a new pairing code.
                      </p>
                    ) : null}
                  </div>

                  <div className="flex shrink-0 flex-wrap items-center gap-2">
                    {confirming ? (
                      <>
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={busy}
                          onClick={() => setConfirmRemoveId(null)}
                        >
                          Cancel
                        </Button>
                        <Button
                          size="sm"
                          variant="secondary"
                          disabled={busy}
                          onKeyDown={preventRepeatActivate}
                          onClick={() => void handleRemove(remote)}
                        >
                          {removingId === remote.id ? "Removing…" : "Confirm remove"}
                        </Button>
                      </>
                    ) : (
                      <>
                        {isCurrent ? (
                          <Button
                            size="sm"
                            variant="secondary"
                            disabled={busy}
                            onClick={() => handleSwitch(null)}
                          >
                            <ArrowRightLeft className="h-3.5 w-3.5" aria-hidden="true" />
                            This computer
                          </Button>
                        ) : (
                          <Button
                            size="sm"
                            variant="secondary"
                            disabled={busy}
                            onClick={() => handleSwitch(remote.id)}
                          >
                            <ArrowRightLeft className="h-3.5 w-3.5" aria-hidden="true" />
                            Switch
                          </Button>
                        )}
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={busy}
                          onClick={() => openRename(remote)}
                        >
                          <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                          Rename
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={busy}
                          onClick={() => {
                            setActionError(null);
                            setConfirmRemoveId(remote.id);
                          }}
                        >
                          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                          Remove
                        </Button>
                      </>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </Card>

      <AddComputerSheet open={addOpen} onOpenChange={setAddOpen} />

      <Sheet
        open={renaming !== null}
        onOpenChange={(open) => {
          if (!open) {
            setRenaming(null);
            setRenameError(null);
          }
        }}
        title="Rename computer"
      >
        <form
          onSubmit={(event) => void handleRename(event)}
          onKeyDown={preventRepeatActivate}
          className="space-y-4"
        >
          <Field label="Name" htmlFor="rename-remote-name" error={renameError}>
            <Input
              id="rename-remote-name"
              value={renameValue}
              onChange={(event) => setRenameValue(event.target.value)}
              maxLength={100}
              disabled={renameBusy}
              autoFocus
            />
          </Field>
          <div className="flex justify-end gap-2">
            <Button
              variant="ghost"
              onClick={() => setRenaming(null)}
              disabled={renameBusy}
            >
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={renameBusy}>
              {renameBusy ? "Saving…" : "Save name"}
            </Button>
          </div>
        </form>
      </Sheet>
    </>
  );
}
