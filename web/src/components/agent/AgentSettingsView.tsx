import type { Agent } from "../../api/types";
import { getAdapterConfigRecord, ADAPTER_LABELS } from "../../lib/format";
import { specFor } from "../../lib/agentSettings";

/** The saved command and model of an agent whose kind has no adapter: shown, never edited. */
export function UnavailableSettings({ config }: { config: Record<string, unknown> }) {
  const shown = (["command", "model"] as const).flatMap((key) =>
    typeof config[key] === "string" && config[key] !== ""
      ? [{ key, label: key === "command" ? "Command" : "Model", text: config[key] as string }]
      : [],
  );
  if (shown.length === 0) return null;
  return (
    <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2" data-testid="unavailable-settings">
      {shown.map((item) => (
        <div key={item.key} className="min-w-0">
          <dt className="text-xs text-[var(--text-muted)]">{item.label} (saved, read-only)</dt>
          <dd className="mt-0.5 break-all font-mono text-xs text-[var(--text)]">{item.text}</dd>
        </div>
      ))}
    </dl>
  );
}

/**
 * An agent's settings as the agent screen shows them. A secret value is never known to the app:
 * the names are listed and each says that a value is set.
 */
export function AgentSettingsView({ agent }: { agent: Agent }) {
  const spec = specFor(agent.adapter);
  const config = getAdapterConfigRecord(agent.adapter_config);

  if (!spec) {
    return (
      <div className="space-y-3">
        <p className="text-sm text-[var(--text-muted)]">
          {ADAPTER_LABELS[agent.adapter]} is not available yet, so this agent cannot run.
        </p>
        <UnavailableSettings config={config} />
      </div>
    );
  }

  const shown = spec.fields.flatMap((field) => {
    const value = config[field.key];
    if (value === undefined || value === null || value === "") return [];
    const text =
      typeof value === "boolean"
        ? value
          ? "On"
          : "Off"
        : String(value);
    return [{ key: field.key, label: field.label, text, mono: "mono" in field && field.mono }];
  });
  const list = config[spec.list.key];
  const names =
    typeof list === "object" && list !== null && !Array.isArray(list)
      ? Object.entries(list as Record<string, unknown>)
      : [];

  return (
    <div className="space-y-3" data-testid="agent-settings">
      {shown.length === 0 && names.length === 0 ? (
        <p className="text-sm text-[var(--text-muted)]">
          No settings: this agent uses the defaults.
        </p>
      ) : null}
      {shown.length > 0 ? (
        <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2">
          {shown.map((item) => (
            <div key={item.key} className="min-w-0">
              <dt className="text-xs text-[var(--text-muted)]">{item.label}</dt>
              <dd
                className={`mt-0.5 break-all text-[var(--text)] ${
                  item.mono ? "font-mono text-xs" : "font-medium"
                }`}
              >
                {item.text}
              </dd>
            </div>
          ))}
        </dl>
      ) : null}
      {names.length > 0 ? (
        <div>
          <h3 className="text-xs text-[var(--text-muted)]">{spec.list.label}</h3>
          <ul className="mt-1 space-y-1" aria-label={spec.list.label}>
            {names.map(([name]) => (
              <li key={name} className="flex flex-wrap items-center gap-2 text-sm">
                <span className="break-all font-mono text-xs text-[var(--text)]">{name}</span>
                <span className="rounded border border-[var(--border)] bg-[var(--surface-subtle)] px-1.5 py-0.5 text-xs font-medium text-[var(--text-secondary)]">
                  set
                </span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
}
