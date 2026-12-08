import { Plus, X } from "lucide-react";
import {
  isShortSecret,
  newRowId,
  type SecretListSpec,
  type SecretRow,
} from "../../lib/agentSettings";

export interface SecretListEditorProps {
  spec: SecretListSpec;
  rows: SecretRow[];
  onChange: (rows: SecretRow[]) => void;
  disabled?: boolean;
}

/** What every field that takes a secret value carries: hidden, and left alone by a password manager. */
const SECRET_INPUT = {
  type: "password",
  autoComplete: "new-password",
  "data-1p-ignore": true,
  "data-lpignore": "true",
  spellCheck: false,
  className: "onboard-input af-mono",
} as const;

/**
 * A list of names and secret values. A saved value is never known here: the row says it is set
 * and offers Replace and Remove. A new value is typed into a field that hides it.
 */
export function SecretListEditor({
  spec,
  rows,
  onChange,
  disabled = false,
}: SecretListEditorProps) {
  const update = (id: number, patch: Partial<SecretRow>) =>
    onChange(rows.map((row) => (row.id === id ? { ...row, ...patch } : row)));
  const remove = (id: number) => onChange(rows.filter((row) => row.id !== id));
  const add = () =>
    onChange([
      ...rows,
      { id: newRowId(), name: "", saved: false, replacing: false, value: "" },
    ]);

  return (
    <fieldset className="af-list" disabled={disabled}>
      <legend className="onboard-label">{spec.label}</legend>
      <p className="onboard-note">{spec.hint}</p>

      {rows.length > 0 ? (
        <ul aria-label={spec.label}>
          {rows.map((row, index) => {
            const label = row.name.trim() || `${spec.nameLabel} ${index + 1}`;
            return (
              <li key={row.id}>
                {row.saved ? (
                  <>
                    <div className="af-saved">
                      <span className="af-saved-name">
                        <span>{row.name}</span>
                        {!row.replacing ? <span className="af-set">set</span> : null}
                      </span>
                      <span className="af-saved-acts">
                        {row.replacing ? (
                          <button
                            type="button"
                            className="af-text-btn"
                            onClick={() => update(row.id, { replacing: false, value: "" })}
                            aria-label={`Keep the saved value of ${label}`}
                          >
                            Keep saved value
                          </button>
                        ) : (
                          <button
                            type="button"
                            className="af-text-btn"
                            onClick={() => update(row.id, { replacing: true })}
                            aria-label={`Replace ${label}`}
                          >
                            Replace
                          </button>
                        )}
                        <button
                          type="button"
                          className="af-text-btn"
                          onClick={() => remove(row.id)}
                          aria-label={`Remove ${label}`}
                        >
                          Remove
                        </button>
                      </span>
                    </div>
                    {row.replacing ? (
                      <input
                        {...SECRET_INPUT}
                        placeholder="New value"
                        aria-label={`New value for ${label}`}
                        value={row.value}
                        onChange={(e) => update(row.id, { value: e.target.value })}
                      />
                    ) : null}
                  </>
                ) : (
                  <div className="af-new">
                    <input
                      className="onboard-input af-mono"
                      aria-label={`${spec.nameLabel} ${index + 1}`}
                      placeholder={spec.namePlaceholder}
                      autoComplete="off"
                      spellCheck={false}
                      autoCapitalize="off"
                      value={row.name}
                      onChange={(e) => update(row.id, { name: e.target.value })}
                    />
                    <input
                      {...SECRET_INPUT}
                      aria-label={`Value ${index + 1}`}
                      placeholder="Value"
                      value={row.value}
                      onChange={(e) => update(row.id, { value: e.target.value })}
                    />
                    <button
                      type="button"
                      className="af-text-btn"
                      onClick={() => remove(row.id)}
                      aria-label={`Remove ${label}`}
                    >
                      <X aria-hidden="true" />
                    </button>
                  </div>
                )}
                {isShortSecret(row.value) ? (
                  <p className="onboard-note" data-testid="short-value-hint">
                    This value is shorter than 8 characters. It stays private in this app, but
                    zerohead cannot remove it from what the agent prints (the run log, comments
                    and memory).
                  </p>
                ) : null}
              </li>
            );
          })}
        </ul>
      ) : null}

      <button type="button" className="af-text-btn af-add" onClick={add}>
        <Plus aria-hidden="true" />
        {spec.addLabel}
      </button>
    </fieldset>
  );
}
