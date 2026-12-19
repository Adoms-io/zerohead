import {
  useHarnessCommands,
  useHarnesses,
  useRefreshHarnessCommands,
  useSlashCatalog,
} from "../../api/hooks";
import { useApi } from "../../api/provider";
import { formatErrorMessage } from "../../lib/errors";
import { Button, InlineAlert, LoadingState } from "../ui";

export function CommandReference({ search }: { search: string }) {
  const { hosted, isRemote } = useApi();
  const harnesses = useHarnesses();
  const catalogs = useHarnessCommands();
  const controls = useSlashCatalog({ surface: "chat" });
  const refresh = useRefreshHarnessCommands();
  const term = search.trim().toLowerCase();
  const groups = [
    {
      title: "Model & session",
      entries: controls.data?.filter((e) => e.execution_mode === "control_plane") ?? [],
    },
    ...(harnesses.data ?? [])
      .filter((h) => h.state === "connected")
      .map((h) => ({
        title: h.label + " commands",
        entries: catalogs.data?.find((c) => c.harness === h.harness)?.commands ?? [],
      })),
  ]
    .map(({ title, entries }) => ({
      title,
      entries: entries.filter((e) =>
        ("/" + e.name + " " + e.description).toLowerCase().includes(term),
      ),
    }))
    .filter((group) => group.entries.length > 0);
  return (
    <>
      <div className="flex items-center gap-3 text-xs text-[var(--text-muted)]">
        <span>Commands available on this computer. Refresh uses no tokens.</span>
        {!hosted && !isRemote && (
          <Button
            variant="secondary"
            size="sm"
            disabled={refresh.isPending}
            onClick={() => refresh.mutate(undefined)}
          >
            Refresh
          </Button>
        )}
      </div>
      {(controls.isLoading || catalogs.isLoading) && <LoadingState label="Loading commands…" />}
      {refresh.error && (
        <InlineAlert>
          {formatErrorMessage(refresh.error, "Could not refresh commands.")}
        </InlineAlert>
      )}
      {(controls.error || catalogs.error || harnesses.error) && (
        <InlineAlert>Could not load commands.</InlineAlert>
      )}
      {groups.map((group) => (
        <section key={group.title}>
          <h2 className="text-sm font-semibold">{group.title}</h2>
          {group.entries.map((entry) => (
            <div className="skill-command-row" key={entry.name}>
              <code className="skill-alias">/{entry.name}</code>
              {entry.description}
            </div>
          ))}
        </section>
      ))}
    </>
  );
}
