import {
  useEffect,
  useLayoutEffect,
  useId,
  useRef,
  useState,
  type TextareaHTMLAttributes,
  type KeyboardEvent,
} from "react";
import { useSkills, useSlashCatalog } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasSlashDispatch } from "../../api/serverInfo";
import type { Agent, SlashCatalogParams, SlashEntry } from "../../api/types";
import { commandName, filterCommands, SlashMenu } from "./SlashMenu";
import { SlashSubPicker, usePickerOptions } from "./SlashSubPicker";
import "../../styles/slash.css";

interface Props extends Omit<TextareaHTMLAttributes<HTMLTextAreaElement>, "value" | "onChange"> {
  context: SlashCatalogParams;
  model?: string | null;
  agent?: Agent | null;
  value: string;
  onValueChange: (value: string) => void;
  onRun: (value: string) => void;
  onSubmissionBlocked?: (blocked: boolean) => void;
}

export function SlashComposer(props: Props) {
  const { connection } = useApi();
  if (hasSlashDispatch(connection.server)) return <CommandField {...props} />;
  const { context, agent, model, onRun, onValueChange, onSubmissionBlocked, ...input } = props;
  return <textarea {...input} onChange={(e) => onValueChange(e.target.value)} />;
}

function CommandField({
  context,
  agent,
  model,
  value,
  onValueChange,
  onRun,
  onSubmissionBlocked,
  onKeyDown,
  ...input
}: Props) {
  const catalog = useSlashCatalog(context);
  const dock = context.surface === "home_dock";
  const skills = useSkills(dock ? (context.company_id ?? null) : null, { include_external: true });
  const config = agent?.adapter_config;
  const configured =
    config && typeof config === "object" && "model" in config ? config.model : null;
  const options = usePickerOptions(
    agent?.adapter ?? context.adapter,
    model ?? (typeof configured === "string" ? configured : null),
  );
  const id = useId();
  const ref = useRef<HTMLTextAreaElement>(null);
  const [dismissed, setDismissed] = useState<string | null>(null);
  const [selection, setSelection] = useState<number | null>(null);
  const [chosen, setChosen] = useState<SlashEntry>();
  const match = /^\/([^/\s]*)(?:\s([\s\S]*))?$/.exec(value);
  const name = match?.[1] ?? "";
  const args = match?.[2];
  const entries = (catalog.data ?? []).filter((e) => !dock || e.kind === "skill");
  const exact = entries.find((e) => commandName(e) === name || e.qualified_name === name);
  const picker = args !== undefined ? exact?.picker : undefined;
  const groups = match && args === undefined ? filterCommands(entries, name) : [];
  const commands = groups.flatMap((group) => group.entries);
  const choices = picker
    ? (options[picker] ?? []).filter((o) =>
        (o.label + " " + o.value).toLowerCase().includes(args!.toLowerCase()),
      )
    : [];
  const count = picker ? choices.length : commands.length;
  const preferred = picker
    ? choices.findIndex((c) => c.value === args)
    : commands.findIndex((e) => commandName(e) === name);
  const active = selection !== null && selection < count ? selection : Math.max(0, preferred);

  // Keep an explicitly chosen skill bound to its original scope across assignee changes.
  const selected = chosen && commandName(chosen) === name ? chosen : undefined;
  const scoped =
    dock &&
    !!name &&
    (skills.data ?? []).some(
      (s) =>
        (s.team_id || s.applies_to.agents.length || s.applies_to.teams.length) &&
        (s.slash === name || name.endsWith(":" + s.slash)),
    );
  const unavailable =
    dock &&
    (selected
      ? selected.skill_path !== exact?.skill_path || selected.skill_scope !== exact?.skill_scope
      : scoped && !exact);
  const blocked = unavailable || (dock && !!name && catalog.isPending);
  useLayoutEffect(() => {
    onSubmissionBlocked?.(blocked);
  }, [blocked, onSubmissionBlocked]);

  const open =
    count > 0 && !unavailable && dismissed !== value && !input.disabled && !input.readOnly;
  useEffect(() => {
    if (open) document.getElementById(id + active)?.scrollIntoView?.({ block: "nearest" });
  }, [id, active, open, picker]);

  function change(text: string) {
    setSelection(null);
    setDismissed(null);
    if (chosen && !text.startsWith("/" + commandName(chosen))) setChosen(undefined);
    onValueChange(text);
  }

  function choose(index: number, tab = false) {
    ref.current?.focus();
    if (picker) {
      const text = "/" + name + " " + choices[index]!.value;
      change(text);
      setDismissed(text);
      return;
    }
    const entry = commands[index]!;
    const text = "/" + commandName(entry);
    if (!tab && !entry.picker && entry.runs_without_args) {
      setDismissed(value);
      onRun(text);
    } else {
      change(text + " ");
      setChosen(entry);
    }
  }

  function keyDown(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
    if (!open || e.metaKey || e.altKey || e.shiftKey) return onKeyDown?.(e);
    const key = e.key.toLowerCase();
    const move =
      key === "arrowdown" || (e.ctrlKey && key === "n")
        ? 1
        : key === "arrowup" || (e.ctrlKey && key === "p")
          ? -1
          : 0;
    if (move) setSelection((active + move + count) % count);
    else if (key === "escape") setDismissed(value);
    else if (key === "enter" || key === "tab") choose(active, key === "tab");
    else return onKeyDown?.(e);
    e.preventDefault();
    e.stopPropagation();
  }

  return (
    <div className="slash-field">
      {unavailable && !catalog.isPending && (
        <div className="slash-warning" role="alert">
          This assignee cannot reach the selected skill. Choose another assignee or skill.
        </div>
      )}
      {open &&
        (picker ? (
          <SlashSubPicker
            id={id}
            picker={picker}
            active={active}
            options={choices}
            choose={choose}
          />
        ) : (
          <SlashMenu id={id} active={active} options={groups} choose={choose} />
        ))}
      <textarea
        {...input}
        ref={ref}
        value={value}
        onChange={(e) => change(e.target.value)}
        onKeyDown={keyDown}
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-autocomplete="list"
        aria-controls={open ? id : undefined}
        aria-activedescendant={open ? id + active : undefined}
        onBlur={(e) => {
          if (!e.currentTarget.parentElement?.contains(e.relatedTarget)) setDismissed(value);
        }}
      />
      <button
        className="slash-trigger"
        type="button"
        aria-label="Show slash commands"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        disabled={input.disabled || input.readOnly}
        onClick={() => {
          change(value.startsWith("/") ? value : "/" + value);
          ref.current?.focus();
        }}
      >
        /
      </button>
    </div>
  );
}
