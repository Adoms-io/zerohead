import { useState } from "react";
import type { SkillArgument, SkillFrontmatter } from "../../api/types";
import "../../styles/skills.css";

const reserved = new Set(
  "model m effort thinking harness adapter new clear reset compact compress mode company cost usage stop cancel skills help".split(
    " ",
  ),
);
const bridge = new Set("status inbox companies use pause resume pair note".split(" "));
const surfaces = ["chat", "assistants", "tasks", "bridge"];

export type SlashFieldsValue = Pick<
  SkillFrontmatter,
  "slash" | "argument_hint" | "user_invocable" | "surfaces" | "arguments"
>;

// Mirror the server's six positional arguments and single pass over the original body.
export function previewSkill(body: string, args: string, defs: SkillArgument[] = []) {
  const raw = args.trim();
  const tokens: string[] = [];
  for (let i = 0; i < raw.length && tokens.length < 6;) {
    let token = "",
      quote = "";
    while (/\s/.test(raw[i] ?? "")) i++;
    while (i < raw.length) {
      const c = raw[i++]!;
      if (quote === c) quote = "";
      else if (!quote && /\s/.test(c)) break;
      else if (!quote && !token && (c === "'" || c === '"')) quote = c;
      else token += c;
    }
    tokens.push(token);
  }
  let replaced = false;
  const result = body.replace(/\$(ARGUMENTS|[1-6])(?!\w)|\{\{([\w-]+)\}\}/g, (match, key, name) => {
    const index = name ? defs.findIndex((d) => d.name === name) : Number(key) - 1;
    if (name && index < 0) return match;
    replaced = true;
    if (key === "ARGUMENTS") return raw;
    return tokens[index] ?? (name ? defs[index]?.default : undefined) ?? "";
  });
  return !replaced && raw ? result + "\n\n## User request\n\n" + raw : result;
}

export function SlashFields({
  value,
  onChange,
  body,
  slug,
  readOnly,
  personal,
}: {
  value: SlashFieldsValue;
  onChange: (next: SlashFieldsValue) => void;
  body: string;
  slug: string;
  readOnly?: boolean;
  personal: boolean;
}) {
  const [args, setArgs] = useState("");
  const alias = value.slash || slug;
  const selected = value.surfaces?.filter((s) => s !== "all") ?? [];
  const update = (patch: SlashFieldsValue) => onChange({ ...value, ...patch });
  return (
    <div className="skill-fields">
      <fieldset disabled={readOnly}>
        <legend>Slash command</legend>
        <div className="grid gap-3 sm:grid-cols-2">
          <label>
            Slash alias
            <input
              value={value.slash ?? ""}
              placeholder={slug}
              maxLength={48}
              title="Start with a lowercase letter or digit. Use only lowercase letters, digits, underscores and hyphens."
              pattern="[a-z0-9][a-z0-9_\-]*"
              onChange={(e) => update({ slash: e.target.value.replace(/^\//, "") || undefined })}
            />
          </label>
          <label>
            Argument hint
            <input
              value={value.argument_hint ?? ""}
              maxLength={80}
              onChange={(e) => update({ argument_hint: e.target.value || undefined })}
            />
          </label>
        </div>
        {reserved.has(alias) ? (
          <p role="status">
            /{alias} is reserved. Use the qualified name from the menu or choose another alias.
          </p>
        ) : (
          !personal &&
          bridge.has(alias) &&
          (!selected.length || selected.includes("bridge")) && (
            <p role="status">/{alias} is reserved on the bridge.</p>
          )
        )}
        <label>
          <input
            type="checkbox"
            checked={value.user_invocable ?? true}
            onChange={(e) => update({ user_invocable: e.target.checked })}
          />{" "}
          Show in / menu
        </label>
        <div className="flex flex-wrap items-center gap-x-4" role="group" aria-label="Surfaces">
          <span>Surfaces</span>
          {["all", ...surfaces].map((s) => (
            <label key={s}>
              <input
                type="checkbox"
                disabled={personal && s === "bridge"}
                checked={s === "all" ? !selected.length : selected.includes(s)}
                onChange={(e) =>
                  update({
                    surfaces:
                      s === "all"
                        ? []
                        : e.target.checked
                          ? [...selected, s]
                          : selected.filter((x) => x !== s),
                  })
                }
              />
              {s[0]!.toUpperCase() + s.slice(1)}
            </label>
          ))}
        </div>
        {personal && <p>Personal skills are unavailable on the bridge.</p>}
      </fieldset>
      <details>
        <summary>Preview /{alias}</summary>
        <label>
          Sample arguments
          <input value={args} onChange={(e) => setArgs(e.target.value)} />
        </label>
        <pre>{previewSkill(body, args, value.arguments)}</pre>
      </details>
    </div>
  );
}
