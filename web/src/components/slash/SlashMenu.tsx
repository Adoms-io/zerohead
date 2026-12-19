import type { SlashEntry } from "../../api/types";

export const commandName = (entry: SlashEntry) =>
  entry.requires_qualification ? entry.qualified_name : entry.name;

export function groupName(entry: SlashEntry) {
  if (entry.kind === "skill") return "Skills";
  if (entry.kind !== "harness_command") return "Model & session";
  return (entry.harness?.replaceAll("_", " ") ?? "Harness") + " commands";
}

interface CommandGroup {
  label: string;
  start: number;
  entries: SlashEntry[];
}

export function filterCommands(entries: SlashEntry[], query: string): CommandGroup[] {
  const needle = query.toLowerCase();
  const groups = new Map<string, SlashEntry[]>([
    ["Skills", []],
    ["Model & session", []],
  ]);
  for (const entry of entries) {
    if (
      ![commandName(entry), entry.label, entry.description].some((s) =>
        s.toLowerCase().includes(needle),
      )
    )
      continue;
    const group = groupName(entry);
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group)!.push(entry);
  }
  let offset = 0;
  return [...groups]
    .filter(([, group]) => group.length > 0)
    .map(([label, group]) => {
      const start = offset;
      offset += group.length;
      group.sort(
        (a, b) =>
          Number(commandName(b) === needle) - Number(commandName(a) === needle) ||
          Number(commandName(b).startsWith(needle)) - Number(commandName(a).startsWith(needle)),
      );
      return { label, start, entries: group };
    });
}

export interface MenuProps<T> {
  id: string;
  options: T[];
  active: number;
  choose: (index: number) => void;
}

export function SlashMenu({ id, options, active, choose }: MenuProps<CommandGroup>) {
  return (
    <div className="slash-menu" role="listbox" aria-label="Slash commands" id={id}>
      {options.map(({ label, start, entries }) => {
        const headingId = id + "-group-" + start;
        return (
          <div key={label} role="group" aria-labelledby={headingId}>
            <div id={headingId} className="slash-heading">
              {label}
            </div>
            {entries.map((entry, index) => {
              const i = start + index;
              const missing = entry.connector_statuses.filter((c) => !c.ready || c.expired);
              return (
                <button
                  key={entry.qualified_name}
                  type="button"
                  role="option"
                  id={id + i}
                  tabIndex={-1}
                  aria-selected={active === i}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => choose(i)}
                >
                  <code>/{commandName(entry)}</code>
                  {entry.argument_hint && <small>{entry.argument_hint}</small>}
                  <span>{entry.description || entry.label}</span>
                  {entry.skill_scope && <small>{entry.skill_scope.replaceAll("_", " ")}</small>}
                  {!!missing.length && (
                    <small className="slash-attention">
                      {missing
                        .map((c) => c.name + (c.expired ? " expired" : " missing"))
                        .join(", ")}
                    </small>
                  )}
                </button>
              );
            })}
          </div>
        );
      })}
    </div>
  );
}
