import { Plus, Trash2 } from "lucide-react";
import {
  isShortSecret,
  newRowId,
  type SecretListSpec,
  type SecretRow,
} from "../../lib/agentSettings";
import { Button, Input } from "../ui";

export interface SecretListEditorProps {
  spec: SecretListSpec;
  rows: SecretRow[];
  onChange: (rows: SecretRow[]) => void;
  disabled?: boolean;
}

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
    <fieldset className="space-y-2" disabled={disabled}>
      <legend className="text-sm font-medium text-[var(--text)]">{spec.label}</legend>
      <p className="text-xs text-[var(--text-muted)]">{spec.hint}</p>

      {rows.length === 0 ? (
        <p className="rounded-lg border border-dashed border-[var(--border-strong)] px-3 py-2 text-xs text-[var(--text-muted)]">
          None yet.
        </p>
      ) : (
        <ul className="space-y-2" aria-label={spec.label}>
          {rows.map((row, index) => {
            const label = row.name.trim() || `${spec.nameLabel} ${index + 1}`;
            return (
              <li
                key={row.id}
                className="rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-2.5"
              >
                {row.saved ? (
                  <div className="space-y-2">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-2">
                        <span className="break-all font-mono text-sm text-[var(--text)]">
                          {row.name}
                        </span>
                        {!row.replacing ? (
                          <span className="rounded bg-[var(--surface)] px-1.5 py-0.5 text-xs font-medium text-[var(--text-secondary)] border border-[var(--border)]">
                            set
                          </span>
                        ) : null}
                      </div>
                      <div className="flex items-center gap-1.5">
                        {row.replacing ? (
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => update(row.id, { replacing: false, value: "" })}
                            aria-label={`Keep the saved value of ${label}`}
                          >
                            Keep saved value
                          </Button>
                        ) : (
                          <Button
                            size="sm"
                            variant="secondary"
                            onClick={() => update(row.id, { replacing: true })}
                            aria-label={`Replace ${label}`}
                          >
                            Replace
                          </Button>
                        )}
                        <Button
                          size="sm"
                          variant="danger"
                          onClick={() => remove(row.id)}
                          aria-label={`Remove ${label}`}
                        >
                          Remove
                        </Button>
                      </div>
                    </div>
                    {row.replacing ? (
                      <Input
                        type="password"
                        autoComplete="new-password"
                        data-1p-ignore
                        data-lpignore="true"
                        spellCheck={false}
                        placeholder="New value"
                        aria-label={`New value for ${label}`}
                        className="font-mono"
                        value={row.value}
                        onChange={(e) => update(row.id, { value: e.target.value })}
                      />
                    ) : null}
                  </div>
                ) : (
                  <div className="space-y-2">
                    <div className="flex items-start gap-2">
                      <div className="grid min-w-0 flex-1 grid-cols-1 gap-2 sm:grid-cols-2">
                        <Input
                          aria-label={`${spec.nameLabel} ${index + 1}`}
                          placeholder={spec.namePlaceholder}
                          autoComplete="off"
                          spellCheck={false}
                          autoCapitalize="off"
                          className="font-mono"
                          value={row.name}
                          onChange={(e) => update(row.id, { name: e.target.value })}
                        />
                        <Input
                          type="password"
                          autoComplete="new-password"
                          data-1p-ignore
                          data-lpignore="true"
                          spellCheck={false}
                          aria-label={`Value ${index + 1}`}
                          placeholder="Value"
                          className="font-mono"
                          value={row.value}
                          onChange={(e) => update(row.id, { value: e.target.value })}
                        />
                      </div>
                      <Button
                        variant="ghost"
                        onClick={() => remove(row.id)}
                        aria-label={`Remove ${label}`}
                        className="shrink-0"
                      >
                        <Trash2 className="h-4 w-4" aria-hidden="true" />
                      </Button>
                    </div>
                  </div>
                )}
                {isShortSecret(row.value) ? (
                  <p
                    className="mt-2 text-xs text-[var(--text-muted)]"
                    data-testid="short-value-hint"
                  >
                    This value is shorter than 8 characters. It stays private in this app, but
                    zerohead cannot remove it from what the agent prints (the run log, comments
                    and memory).
                  </p>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}

      <Button size="sm" variant="secondary" onClick={add}>
        <Plus className="h-3.5 w-3.5" aria-hidden="true" />
        {spec.addLabel}
      </Button>
    </fieldset>
  );
}
