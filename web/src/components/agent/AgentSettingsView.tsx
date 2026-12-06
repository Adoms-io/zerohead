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
    <dl className="facts" data-testid="unavailable-settings">
      {shown.map((item) => (
        <div key={item.key} className="fact">
          <dt>{item.label}</dt>
          <dd>
            <span className="path">{item.text}</span> <span>saved, read-only</span>
          </dd>
        </div>
      ))}
    </dl>
  );
}

/**
 * An agent's settings as the agent screen shows them, as the rows of a list of facts. A secret
 * value is never known to the app: the names are listed and each says that a value is set.
 */
export function AgentSettingsView({ agent }: { agent: Agent }) {
  const spec = specFor(agent.adapter);
  const config = getAdapterConfigRecord(agent.adapter_config);

  if (!spec) {
    return (
      <div>
        <p className="home-note">{ADAPTER_LABELS[agent.adapter]} is not available yet, so this agent cannot run.</p>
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
    <div data-testid="agent-settings">
      {shown.length === 0 && names.length === 0 ? (
        <p className="home-note">No settings: this agent uses the defaults.</p>
      ) : null}
      {shown.length > 0 ? (
        <dl className="facts">
          {shown.map((item) => (
            <div key={item.key} className="fact">
              <dt>{item.label}</dt>
              <dd className={item.mono ? "path" : undefined}>{item.text}</dd>
            </div>
          ))}
        </dl>
      ) : null}
      {names.length > 0 ? (
        <div className="fact-list">
          <h3 className="fact-list-title">
            {spec.list.label} <span>{names.length === 1 ? "1 value set" : `${names.length} values set`}, never shown again</span>
          </h3>
          <ul className="facts" aria-label={spec.list.label}>
            {names.map(([name]) => (
              <li key={name} className="fact">
                <span className="path fact-name">{name}</span>
                <span className="fact-set">set</span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
}
