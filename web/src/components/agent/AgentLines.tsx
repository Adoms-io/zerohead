import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { Check, ChevronDown, CircleAlert, Pencil } from "lucide-react";
import {
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { Link } from "react-router";
import type {
  AdapterKind,
  Agent,
  AgentTrust,
  AgentsUpdateParams,
  EffortLevel,
  HarnessModels,
  JsonValue,
  OpenRouterModelsResult,
  Project,
  Team,
} from "../../api/types";
import {
  AVAILABLE_KINDS,
  KIND_SPECS,
  OTHER_CHOICE,
  refusalWords,
  rowsToConfig,
  ruleProblem,
  settingProblem,
  specFor,
  shownFields,
  RETIRED_SETTINGS,
  splitTicks,
  type ChoiceField,
  type SecretRow,
  type SettingField,
  type TicksField,
} from "../../lib/agentSettings";
import { formatErrorMessage } from "../../lib/errors";
import { ADAPTER_LABELS, formatHeartbeat, getAdapterConfigRecord, getAgentSubtreeIds } from "../../lib/format";
import { limitNote } from "../../lib/limitNote";
import {
  catalogCaption,
  defaultEffortLabel,
  effectiveModelOption,
  effortLabel,
  fallbackHarnessCatalog,
  fallbackOpenRouterCatalog,
  modelLabel,
  openRouterCatalogCaption,
  resolveModelOption,
  savedEffortValue,
  validEffortLevels,
} from "../../lib/models";
import {
  KEY_VAR,
  OPENROUTER_ADAPTERS,
  OPENROUTER_SETTINGS_PATH,
  configForOpenRouter,
  modelSlug,
  slugProblem,
} from "../../lib/openrouter";
import {
  ownInstructionsChoice,
  ownInstructionsCurrent,
  ownInstructionsWords,
  type OwnInstructionsChoice,
} from "../../lib/hiring";
import { trustWords } from "../../lib/team";
import { reportsThroughWords, teamPath, teamsToJoin } from "../../lib/teams";
import { ConfirmDialog } from "../memory/ConfirmDialog";
import { ToolNotice } from "../ToolNotice";
import { Ticked } from "../ui";
import { useUnsavedGuard } from "../UnsavedGuard";
import { ModelPicker, type ModelPickerValue } from "./ModelPicker";
import { Pick } from "./Pick";
import { SecretListEditor } from "./SecretListEditor";
export { Pick };

/**
 * An agent's page, line by line (`plan/16` §2). Every line is a button: pressing it turns it into
 * its field, Enter or Save saves it, Esc or Cancel puts it back. One line is open at a time, and
 * each save is one `agents.update` that carries only that line.
 */

/** What one save changes: `agents.update` without who it is for. */
export type AgentPatch = Omit<AgentsUpdateParams, "company_id" | "agent_id">;

/** The owner kept the tool it runs on: not a failure, and the line stays open. */
const KEPT = Symbol("kept");

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** Which line is open, and whether it holds a change that is not saved. */
export interface Editor {
  open: string | null;
  request: (id: string) => void;
  close: () => void;
  setDirty: (dirty: boolean) => void;
}

interface LineProps<T> {
  editor: Editor;
  id: string;
  label: string;
  /** The line at rest. */
  shown: ReactNode;
  /** The value as it is saved now. A change of it under an open line is what "stale" means. */
  saved: T;
  /** The field. Its first input, select or textarea takes the focus, and `id` names it. `fail`
   * says what is wrong with what was typed, on the line, until the next change. */
  field: (p: {
    draft: T;
    set: (value: T) => void;
    id: string;
    busy: boolean;
    fail: (message: string) => void;
  }) => ReactNode;
  hint?: (draft: T) => ReactNode;
  /** What is wrong with what was typed, in words, or null. */
  check?: (draft: T) => string | null;
  /** What is typed, as it would be saved (trimmed): nothing is sent when it equals `saved`. */
  clean?: (draft: T) => T;
  /** Sends the one call. */
  save: (value: T) => Promise<unknown>;
  /** Asks the computer for the agent again, for when it says a kept value is gone. What it
   * resolves with is this line's saved value, to start over from; with nothing, the line keeps
   * what was typed. */
  reload?: () => Promise<T | void>;
  /** A long field: Enter is a new line there. */
  long?: boolean;
  /** Several fields under one name (a list, a switch): the name is not a label of one field. */
  group?: boolean;
  /** A stale line that would overwrite what another device saved cannot be saved until loaded. */
  mustReload?: boolean;
  readOnly: boolean;
  /** Drawn as a block of text, not a row (the instructions). */
  prose?: boolean;
}

export function Line<T>(props: LineProps<T>) {
  const { editor, id, label, shown, readOnly, prose } = props;
  const isOpen = !readOnly && editor.open === id;
  const button = useRef<HTMLButtonElement>(null);
  const wasOpen = useRef(false);
  // The line gets the focus back when it closes, unless another line opened instead.
  useEffect(() => {
    if (wasOpen.current && !isOpen && editor.open === null) button.current?.focus();
    wasOpen.current = isOpen;
  }, [isOpen, editor.open]);

  const Tag = prose ? "div" : "li";
  if (isOpen) {
    return (
      <Tag className={prose ? "line line-prose" : "line"} data-open="true">
        <OpenLine {...props} />
      </Tag>
    );
  }
  const body = prose ? (
    <span className="line-value">{shown}</span>
  ) : (
    <>
      <span className="line-name">{label}</span>
      <span className="line-value">{shown}</span>
    </>
  );
  return (
    <Tag className={prose ? "line line-prose" : "line"}>
      {readOnly ? (
        <div className="line-row">{body}</div>
      ) : (
        <button
          ref={button}
          type="button"
          className="line-row line-btn"
          aria-label={prose ? `${label}. Press to change.` : undefined}
          onClick={() => editor.request(id)}
        >
          {body}
          <Pencil className="line-pencil" aria-hidden="true" />
        </button>
      )}
    </Tag>
  );
}

/** A line while it is its field. Mounted only then, so it starts from what is saved. */
function OpenLine<T>({
  editor,
  id,
  label,
  saved,
  field,
  hint,
  check,
  clean,
  save,
  reload,
  long = false,
  group = false,
  mustReload = false,
}: LineProps<T>) {
  const [base, setBase] = useState(saved);
  const [draft, setDraft] = useState(saved);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // The computer said a value this line kept is no longer saved.
  const [refused, setRefused] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  // One press, one call: `busy` arrives a render late.
  const sending = useRef(false);
  const latest = useRef(saved);
  latest.current = saved;

  // A change is what a save would send: a box opened and left empty is not one.
  const dirty = !same(clean ? clean(draft) : draft, base);
  const stale = refused || !same(saved, base);
  const { setDirty } = editor;
  useEffect(() => setDirty(dirty), [dirty, setDirty]);
  // A line that goes away (it turned read-only underneath) leaves no guard behind.
  useEffect(() => () => setDirty(false), [setDirty]);
  useEffect(() => {
    form.current?.querySelector<HTMLElement>("input, select, textarea, .line-menu")?.focus();
  }, []);

  function change(value: T) {
    setDraft(value);
    setError(null);
  }

  async function loadSaved() {
    if (!refused) {
      setBase(latest.current);
      setDraft(latest.current);
      setError(null);
      return;
    }
    // What this line kept is gone, so ask the computer. A list starts again from what it
    // answers, the same names as before or not; any other line keeps what was typed and can be
    // saved again. An answer that does not come is said here, and can be asked for again.
    try {
      const fresh = await reload?.();
      if (fresh !== undefined) {
        setBase(fresh);
        setDraft(fresh);
      }
      setRefused(false);
      setError(null);
    } catch {
      setError("Could not load the saved value. Try again.");
    }
  }

  async function submit(e?: FormEvent) {
    e?.preventDefault();
    if (sending.current || (stale && mustReload)) return;
    const problem = check?.(draft) ?? null;
    if (problem) {
      setError(problem);
      return;
    }
    const value = clean ? clean(draft) : draft;
    // Nothing to save: no call, and a held Enter sends nothing either.
    if (same(value, latest.current)) {
      editor.close();
      return;
    }
    sending.current = true;
    setBusy(true);
    setError(null);
    try {
      await save(value);
      editor.close();
    } catch (err) {
      if (err !== KEPT) {
        const message = formatErrorMessage(err, "Could not save.");
        if (message.includes("no saved value to keep")) setRefused(true);
        // The computer's refusal of a setting, in the line's own name.
        else setError(refusalWords(message));
      }
      sending.current = false;
      setBusy(false);
    }
  }

  function onKeyDown(e: KeyboardEvent<HTMLFormElement>) {
    // A menu opened from this line is drawn outside it, but its keys still arrive here: Esc
    // there closes the menu and Enter ticks an item, and neither is this line's to answer.
    if (!form.current?.contains(e.target as Node)) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (!busy) editor.close();
      return;
    }
    if (e.key !== "Enter") return;
    const target = e.target as HTMLElement;
    if (target.tagName === "BUTTON") return;
    // In a long field Enter is a new line; Ctrl or Cmd with it saves.
    if (target.tagName === "TEXTAREA" && !(e.ctrlKey || e.metaKey)) return;
    e.preventDefault();
    void submit();
  }

  const fieldId = `line-${id}`;
  return (
    <form
      ref={form}
      className="line-form"
      onSubmit={(e) => void submit(e)}
      onKeyDown={onKeyDown}
      noValidate
    >
      {long ? null : group ? (
        <span className="line-name">{label}</span>
      ) : (
        <label className="line-name" htmlFor={fieldId}>
          {label}
        </label>
      )}
      <div className="line-edit">
        {long ? (
          <label className="sr-only" htmlFor={fieldId}>
            {label}
          </label>
        ) : null}
        {field({ draft, set: change, id: fieldId, busy, fail: setError })}
        {hint ? <div className="line-hint">{hint(draft)}</div> : null}
        {stale ? (
          <p className="line-note" role="status">
            This changed on another device.{" "}
            <button type="button" className="line-link" onClick={() => void loadSaved()}>
              Load the saved value
            </button>
          </p>
        ) : null}
        {error ? (
          <p className="line-note" role="alert">
            <CircleAlert aria-hidden="true" />
            <span>{error}</span>
          </p>
        ) : null}
        <div className="line-acts">
          <button type="submit" className="btn" disabled={busy || (stale && mustReload)}>
            {busy ? "Saving…" : "Save"}
          </button>
          <button type="button" className="btn btn-plain" onClick={editor.close} disabled={busy}>
            Cancel
          </button>
        </div>
      </div>
    </form>
  );
}


/**
 * What a picker holds while its line is open: the value as it is stored, and what is typed in the
 * text field its last item opens (null while that field is closed).
 */
interface Picked {
  value: string;
  other: string | null;
}

interface PickerProps<F> {
  field: F;
  draft: Picked;
  set: (value: Picked) => void;
  id: string;
  busy: boolean;
  fail: (message: string) => void;
}

/**
 * One choice from a known list: the default first, a saved value that is not on the list as
 * itself, and a last item that opens a text field for anything else. `options` is the list
 * without what the computer would refuse for this agent, and `blank` whether it takes the default.
 */
function ChoicePick({
  field,
  draft,
  set,
  id,
  busy,
  options,
  blank,
}: PickerProps<ChoiceField> & { options: readonly string[]; blank: boolean }) {
  const own = draft.value !== "" && !options.includes(draft.value);
  return (
    <>
      <Pick
        id={id}
        value={draft.other !== null ? OTHER_CHOICE : draft.value}
        onChange={(e) =>
          set(
            e.target.value === OTHER_CHOICE
              ? // The field starts from a saved value of the owner's own, to change a part of it.
                { value: draft.value, other: own ? draft.value : "" }
              : { value: e.target.value, other: null },
          )
        }
        disabled={busy}
      >
        {blank || draft.value === "" ? <option value="">{field.defaultLabel}</option> : null}
        {options.map((option) => (
          <option key={option} value={option}>
            {option}
          </option>
        ))}
        {own ? <option value={draft.value}>{draft.value}</option> : null}
        <option value={OTHER_CHOICE}>{field.other}</option>
      </Pick>
      {draft.other !== null ? (
        <>
          <label className="line-sub" htmlFor={`${id}-other`}>
            {field.otherLabel}
          </label>
          <input
            id={`${id}-other`}
            className="line-input line-mono"
            type="text"
            placeholder={field.placeholder}
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
            // Chosen a moment ago: the field is what the owner types in next.
            autoFocus
            value={draft.other}
            onChange={(e) => set({ ...draft, other: e.target.value })}
            disabled={busy}
          />
        </>
      ) : null}
    </>
  );
}

/**
 * Names to tick: a menu in the app's own style, the known ones with a few words each, then the
 * owner's own rules, each a ticked item, then the item that opens a field to add one.
 */
function TickMenu({ field, draft, set, id, busy, fail }: PickerProps<TicksField>) {
  const items = splitTicks(draft.value);
  // Every name ticked at some time while the line is open, in the order it came. A rule of the
  // owner's own that is unticked stays in the menu, to tick again, and goes back where it was.
  const seen = useRef<string[]>([]);
  for (const item of items) if (!seen.current.includes(item)) seen.current.push(item);
  const own = seen.current.filter((item) => !field.options.some((option) => option.name === item));
  const rule = useRef<HTMLInputElement>(null);
  // "Add a rule…" was just chosen: the focus goes to its field, not back to the button.
  const toRule = useRef(false);
  const write = (next: string[], other = draft.other) => set({ value: next.join(field.separator), other });
  const tick = (name: string, on: boolean) => {
    if (on && !seen.current.includes(name)) seen.current.push(name);
    write(
      on
        ? seen.current.filter((item) => item === name || items.includes(item))
        : items.filter((item) => item !== name),
    );
  };
  const typed = splitTicks(draft.other ?? "");
  const add = () => {
    // A rule whose brackets do not match is not added: it stays in the field to be finished.
    const wrong = ruleProblem(draft.other ?? "");
    if (wrong) fail(wrong);
    else if (typed.length > 0) write([...new Set([...items, ...typed])], "");
    rule.current?.focus();
  };
  const summary = items.length > 0 ? items.join(", ") : "None";
  const item = (name: string, words?: string) => (
    <DropdownMenu.CheckboxItem
      key={name}
      className="menu-item tick-item"
      checked={items.includes(name)}
      onCheckedChange={(on) => tick(name, on)}
      // A tick keeps the menu open for the next one.
      onSelect={(e) => e.preventDefault()}
    >
      <span className="tick-box" aria-hidden="true">
        <DropdownMenu.ItemIndicator>
          <Check />
        </DropdownMenu.ItemIndicator>
      </span>
      <span className="tick-name">{name}</span>
      {words ? <> <span className="tick-words">{words}</span></> : null}
    </DropdownMenu.CheckboxItem>
  );
  return (
    <>
      <DropdownMenu.Root>
        <DropdownMenu.Trigger asChild disabled={busy}>
          <button type="button" id={id} className="line-input line-menu" aria-label={`${field.label}: ${summary}`}>
            <span className={items.length > 0 ? "line-menu-text line-mono" : "line-menu-text line-quiet"}>
              {summary}
            </span>
            <ChevronDown aria-hidden="true" />
          </button>
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content
            className="menu tick-menu"
            align="start"
            sideOffset={4}
            onCloseAutoFocus={(e) => {
              if (!toRule.current) return;
              toRule.current = false;
              e.preventDefault();
              rule.current?.focus();
            }}
          >
            {field.options.map((option) => item(option.name, option.words))}
            {own.map((name) => item(name))}
            <DropdownMenu.Separator className="menu-sep" />
            <DropdownMenu.Item
              className="menu-item"
              onSelect={() => {
                toRule.current = true;
                set({ value: draft.value, other: draft.other ?? "" });
              }}
            >
              {field.add}
            </DropdownMenu.Item>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
      {draft.other !== null ? (
        <>
          <label className="line-sub" htmlFor={`${id}-rule`}>
            {field.addLabel}
          </label>
          <div className="line-rule">
            <input
              ref={rule}
              id={`${id}-rule`}
              className="line-input line-mono"
              type="text"
              placeholder={field.placeholder}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              value={draft.other}
              onChange={(e) => set({ ...draft, other: e.target.value })}
              onKeyDown={(e) => {
                // Enter adds what is typed and keeps the line open; on an empty field it saves.
                if (e.key !== "Enter" || typed.length === 0) return;
                e.preventDefault();
                e.stopPropagation();
                add();
              }}
              disabled={busy}
            />
            <button type="button" className="btn" onClick={add} disabled={busy || typed.length === 0}>
              Add
            </button>
          </div>
        </>
      ) : null}
    </>
  );
}

/** What the Projects line holds while it is open: the attached ids and the default. */
interface ProjectDraft {
  ids: string[];
  defaultId: string | null;
}

/**
 * The projects to attach: every project as a tick, and one of the ticked as the default. The
 * default, when set, is among the ticked (`agents.update` refuses otherwise).
 */
function ProjectMenu({
  projects,
  draft,
  set,
  id,
  busy,
}: {
  projects: Project[];
  draft: ProjectDraft;
  set: (value: ProjectDraft) => void;
  id: string;
  busy: boolean;
}) {
  const nameOf = (pid: string) => projects.find((p) => p.id === pid)?.name ?? pid;
  const summary =
    draft.ids.length === 0
      ? "None"
      : draft.ids.map((pid) => `${nameOf(pid)}${pid === draft.defaultId ? " (default)" : ""}`).join(", ");
  return (
    <>
      <DropdownMenu.Root>
        <DropdownMenu.Trigger asChild disabled={busy}>
          <button type="button" id={id} className="line-input line-menu" aria-label={`Projects: ${summary}`}>
            <span className={draft.ids.length > 0 ? "line-menu-text" : "line-menu-text line-quiet"}>
              {summary}
            </span>
            <ChevronDown aria-hidden="true" />
          </button>
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content className="menu tick-menu" align="start" sideOffset={4}>
            {projects.map((project) => (
              <DropdownMenu.CheckboxItem
                key={project.id}
                className="menu-item tick-item"
                checked={draft.ids.includes(project.id)}
                onCheckedChange={(on) => {
                  const nextIds = on
                    ? [...draft.ids, project.id]
                    : draft.ids.filter((pid) => pid !== project.id);
                  const nextDefault = on
                    ? draft.ids.length === 0
                      ? project.id
                      : draft.defaultId
                    : draft.defaultId === project.id
                      ? null
                      : draft.defaultId;
                  set({ ids: nextIds, defaultId: nextDefault });
                }}
                // A tick keeps the menu open for the next one.
                onSelect={(e) => e.preventDefault()}
              >
                <span className="tick-box" aria-hidden="true">
                  <DropdownMenu.ItemIndicator>
                    <Check />
                  </DropdownMenu.ItemIndicator>
                </span>
                <span className="tick-name">{project.name}</span>
              </DropdownMenu.CheckboxItem>
            ))}
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
      {draft.ids.length === 0 ? null : (
        <>
          <label className="line-sub" htmlFor={`${id}-default`}>
            Default project
          </label>
          <Pick
            id={`${id}-default`}
            value={draft.defaultId ?? ""}
            onChange={(e) => set({ ...draft, defaultId: e.target.value || null })}
            disabled={busy}
          >
            <option value="">None</option>
            {draft.ids.map((pid) => (
              <option key={pid} value={pid}>
                {nameOf(pid)}
              </option>
            ))}
          </Pick>
        </>
      )}
    </>
  );
}

/** A checkbox drawn as a switch, named by its line. */
function Switch({
  id,
  label,
  checked,
  onChange,
  disabled,
}: {
  id: string;
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled: boolean;
}) {
  return (
    <label className="line-switch" htmlFor={id}>
      <input
        id={id}
        type="checkbox"
        role="switch"
        aria-label={label}
        checked={checked}
        onChange={(e) => onChange(e.target.checked)}
        disabled={disabled}
      />
      <span className="line-track" aria-hidden="true" />
      <span>{checked ? "On" : "Off"}</span>
    </label>
  );
}

/** A value that is not set: said quietly. */
const quiet = (text: string) => <span className="line-quiet">{text}</span>;

/**
 * The one open line of a page of lines, and the app's unsaved-changes guard while it holds a
 * change. A page that turns read-only (an agent archived) closes its open line.
 */
export function useLineEditor(readOnly: boolean): Editor {
  const { setUnsavedGuard, confirmLeave } = useUnsavedGuard();
  const [open, setOpen] = useState<string | null>(null);
  const [dirty, setDirty] = useState(false);
  useEffect(() => {
    setUnsavedGuard(dirty);
    return () => setUnsavedGuard(false);
  }, [dirty, setUnsavedGuard]);
  useEffect(() => {
    if (readOnly) {
      setOpen(null);
      setDirty(false);
    }
  }, [readOnly]);
  return {
    open,
    // Another line while this one holds a change: the app's own question first.
    request: (id) =>
      confirmLeave(() => {
        setDirty(false);
        setOpen(id);
      }),
    close: () => {
      setDirty(false);
      setOpen(null);
    },
    setDirty,
  };
}

/**
 * The tool's settings as they are saved, in the shape `agents.update` takes them back: every
 * setting that has a value, and the list with each saved value as its marker. `agents.update`
 * replaces `adapter_config` as a whole, so every save of one setting starts from this.
 */
export function savedSettings(agent: Agent): Record<string, JsonValue> {
  const spec = specFor(agent.adapter);
  const out: Record<string, JsonValue> = {};
  if (!spec) return out;
  const config = getAdapterConfigRecord(agent.adapter_config);
  // An older computer still shows its retired settings: carried back so a save does not lose them.
  for (const key of [...spec.fields.map((field) => field.key), ...(agent.adapter === "claude_code" ? RETIRED_SETTINGS : [])]) {
    const value = config[key];
    if ((typeof value === "string" && value !== "") || typeof value === "number" || typeof value === "boolean") {
      out[key] = value;
    }
  }
  // Legacy Pi agents may still carry `thinking` before `effort` is saved.
  if (agent.adapter === "pi" && out.effort === undefined && typeof config.thinking === "string" && config.thinking !== "") {
    out.thinking = config.thinking;
  }
  const list = config[spec.list.key];
  if (typeof list === "object" && list !== null && !Array.isArray(list) && Object.keys(list).length > 0) {
    out[spec.list.key] = list as JsonValue;
  }
  return out;
}

/** The names in the tool's saved list (its environment or its headers). */
function savedNames(agent: Agent): string[] {
  const spec = specFor(agent.adapter);
  const list = spec ? getAdapterConfigRecord(agent.adapter_config)[spec.list.key] : null;
  return typeof list === "object" && list !== null ? Object.keys(list) : [];
}

/** Saved names as the list's rows. Only the names are known: a saved value is never sent to the app. */
const keptRows = (names: string[]): SecretRow[] =>
  names.map((name, i) => ({ id: -1 - i, name, saved: true, replacing: false, value: "" }));

/** The saved command and model of an agent whose kind has no adapter: shown, never edited. */
function UnavailableSettings({ config }: { config: Record<string, unknown> }) {
  const shown = (["command", "model"] as const).flatMap((key) =>
    typeof config[key] === "string" && config[key] !== ""
      ? [{ key, label: key === "command" ? "Command" : "Model", text: config[key] as string }]
      : [],
  );
  if (shown.length === 0) return null;
  return (
    <ul className="lines" data-testid="unavailable-settings">
      {shown.map((item) => (
        <li key={item.key} className="line">
          <div className="line-row">
            <span className="line-name">{item.label}</span>
            <span className="line-value">
              <span className="path">{item.text}</span> {quiet("saved, read-only")}
            </span>
          </div>
        </li>
      ))}
    </ul>
  );
}

export interface AgentLinesProps {
  agent: Agent;
  /** The team (`agents.list`): who it can report to. */
  agents: Agent[];
  /** Its manager, who may be archived by now. */
  manager: Agent | null;
  /** Archived or deleted: every line is plain text. */
  readOnly: boolean;
  /** The computer is at `INDEPENDENT_API_LEVEL`. */
  canWorkOnItsOwn: boolean;
  /** The computer is at `BLOCK_TOOLS_API_LEVEL`: Claude Code's Tools blocked line. */
  canBlockTools: boolean;
  /** The computer is at `OPENROUTER_API_LEVEL`: whether its key is set (undefined while not known). */
  openRouter?: { keySet: boolean | undefined } | undefined;
  /** One `agents.update` for this agent. */
  onUpdate: (patch: AgentPatch) => Promise<unknown>;
  /** Asks the computer for the agent again and resolves with it; rejects when it cannot. */
  onReload: () => Promise<Agent>;
  /** What the instructions box says while there are none. */
  noInstructions: ReactNode;
  writtenBy: { name: string; date: string } | null;
  /** The Budget line's words: set on the budgets screen, so it is not a line to edit. */
  budget: ReactNode;
  /** The computer is at `OWN_INSTRUCTIONS_API_LEVEL`: the company's setting (undefined while
   * not known). Left out, the line "Can change its own instructions" is not drawn. */
  ownInstructions?: { company: boolean | undefined } | undefined;
  /** The computer is at `ALL_CONNECTORS_API_LEVEL`: the company's setting (undefined while
   * not known). Left out, the line "Uses every connector" is not drawn. */
  useAllConnectors?: { company: boolean | undefined } | undefined;
  /** The computer is at `SUBAGENT_CONTROL_API_LEVEL`: the company's setting (undefined while
   * not known). Left out, the line "Has full control of its sub-agents" is not drawn. */
  fullSubagentControl?: { company: boolean | undefined } | undefined;
  /** The computer supports per-agent workspace mode overrides (`WORKTREES_API_LEVEL`). */
  canWorkspaceMode?: boolean | undefined;
  /** The computer is at `TEAMS_API_LEVEL`: the company's teams (plan/22). Left out, no Team line
   * is drawn and Reports to is a line to change, as before. */
  teams?: Team[] | undefined;
  /** The computer is at `AGENT_PROJECTS_API_LEVEL` (API level 50): the company's projects. Left
   * out, no Projects line is drawn. */
  projects?: Project[] | undefined;
  /** The computer is at `MODEL_CATALOG_API_LEVEL` (API level 32): unified Effort & model catalogs. */
  canModelCatalog?: boolean | undefined;
  /** The computer is at `ANTIGRAVITY_API_LEVEL` (API level 37): Antigravity (`agy`) harness. */
  canAntigravity?: boolean | undefined;
  /** Discovered or fallback model catalog for this agent's harness (`plan/30`, API level 32). */
  modelCatalog?: HarnessModels | undefined;
  onRefreshModels?: (() => void) | undefined;
  refreshingModels?: boolean | undefined;
  /** OpenRouter model catalog (`plan/30`, API level 32). */
  openRouterCatalog?: OpenRouterModelsResult | undefined;
  onRefreshOpenRouterModels?: (() => void) | undefined;
  refreshingOpenRouterModels?: boolean | undefined;
}

export function AgentLines({
  agent,
  agents,
  manager,
  readOnly,
  canWorkOnItsOwn,
  canBlockTools,
  openRouter,
  onUpdate,
  onReload,
  noInstructions,
  writtenBy,
  budget,
  ownInstructions,
  useAllConnectors,
  fullSubagentControl,
  canWorkspaceMode = false,
  teams,
  projects,
  canModelCatalog = true,
  canAntigravity = true,
  modelCatalog,
  onRefreshModels,
  refreshingModels = false,
  openRouterCatalog,
  onRefreshOpenRouterModels,
  refreshingOpenRouterModels = false,
}: AgentLinesProps) {
  const editor = useLineEditor(readOnly);

  // What is saved now, for the saves that send the whole settings.
  const now = useRef(agent);
  now.current = agent;
  /** The settings as saved now, with one change over them. */
  const settingsWith = (change: (settings: Record<string, JsonValue>) => void) => {
    const settings = savedSettings(now.current);
    change(settings);
    return onUpdate({ adapter_config: settings });
  };

  const spec = specFor(agent.adapter);
  const config = getAdapterConfigRecord(agent.adapter_config);
  // Claude Code's note says what a newer computer does; an older one still has its switches.
  const notes = !spec || (agent.adapter === "claude_code" && !canBlockTools) ? [] : spec.notes;
  const toolName = ADAPTER_LABELS[agent.adapter];
  const trust = trustWords(agent.trust);
  const line = {
    editor,
    readOnly,
    reload: async () => {
      await onReload();
    },
  };

  // Who it can report to: nobody below it, nobody on their own (and nobody archived: they are
  // not in the team's list).
  const below = getAgentSubtreeIds(agents, agent.id);
  const bosses = agents.filter((other) => !below.has(other.id) && !other.independent);
  if (manager && !bosses.some((boss) => boss.id === manager.id)) bosses.push(manager);

  // Changing what it runs on asks first; the answer settles the save.
  const [asking, setAsking] = useState<{
    kind: AdapterKind;
    patch: AgentPatch;
    resolve: (value: unknown) => void;
    reject: (reason: unknown) => void;
  } | null>(null);
  // Nor is there anything left to ask once the agent is archived: the question goes, unanswered.
  useEffect(() => {
    if (!readOnly || !asking) return;
    asking.reject(KEPT);
    setAsking(null);
  }, [readOnly, asking]);

  // OpenRouter (`plan/15`): a switch over Pi's and OpenCode's own model settings.
  const offersOpenRouter = openRouter !== undefined && OPENROUTER_ADAPTERS.includes(agent.adapter);
  const slug = modelSlug(agent.adapter, config);
  const plainModel = typeof config.model === "string" ? config.model : "";
  // The model the OpenRouter line starts from: its slug, or the tool's own model.
  const savedModel =
    slug ?? (plainModel.startsWith("openrouter/") ? plainModel.slice(11) : plainModel);
  const ownKey = typeof config.env === "object" && config.env !== null && KEY_VAR in config.env;

  // Teams (plan/22): the line that moves it, and why it reports where it does.
  const currentTeam = teams?.find((t) => t.id === agent.team_id) ?? null;
  const through = teams ? reportsThroughWords(agent, teams, [...agents, ...(manager ? [manager] : [])]) : null;
  const joinable = teams ? teamsToJoin(agent, agents, teams) : [];
  if (currentTeam && !joinable.some((j) => j.team.id === currentTeam.id)) {
    joinable.push({ team: currentTeam, path: teamPath(currentTeam, teams ?? []) });
  }

  const names = savedNames(agent);
  const effectiveHarnessCatalog = modelCatalog ?? fallbackHarnessCatalog(agent.adapter);
  const effectiveOpenRouterCatalog = openRouterCatalog ?? fallbackOpenRouterCatalog();
  const [effortResetNote, setEffortResetNote] = useState<string | null>(null);
  useEffect(() => {
    setEffortResetNote(null);
  }, [agent.id, agent.adapter]);

  function setting(field: SettingField) {
    const stored = config[field.key];
    const hint = () => <Ticked text={field.hint} />;
    if (field.key === "model" && field.input === "choice") {
      const models = effectiveHarnessCatalog.models;
      const saved = typeof stored === "string" ? stored : "";
      const refused = (value: string) =>
        value === saved ? null : settingProblem(agent.adapter, field, value, savedSettings(now.current));
      const clean = (draft: Picked): Picked => ({
        value: draft.other?.trim() || draft.value,
        other: null,
      });
      const currentEffort = savedEffortValue(agent.adapter, config);
      const resetNoteFor = (nextModel: string): string | null => {
        if (!canModelCatalog || !currentEffort || nextModel === saved) return null;
        const nextLevels = validEffortLevels(nextModel, models);
        if (nextLevels.includes(currentEffort as EffortLevel)) return null;
        return `Effort reset to Default — ${modelLabel(nextModel, models)} does not use ${effortLabel(currentEffort)}.`;
      };
      return (
        <Line<Picked>
          key={field.key}
          {...line}
          id={`setting-${field.key}`}
          label={field.label}
          shown={saved !== "" ? <span>{modelLabel(saved, models)}</span> : quiet(modelLabel("", models))}
          saved={{ value: saved, other: null }}
          clean={clean}
          check={(draft) => {
            if (draft.other !== null && draft.other.trim() === "") return field.otherEmpty;
            return refused(clean(draft).value);
          }}
          field={({ draft, set, id, busy }) => (
            <ModelPicker
              id={id}
              label={field.label}
              models={models}
              draft={draft}
              onChange={set}
              allowDefault={!refused("")}
              placeholder={field.placeholder}
              disabled={busy}
              caption={catalogCaption(effectiveHarnessCatalog)}
              onRefresh={onRefreshModels}
              refreshing={refreshingModels}
              filterOption={(id) => !refused(id)}
            />
          )}
          hint={(draft) => {
            const nextModel = clean(draft).value;
            const note = resetNoteFor(nextModel);
            const missing = models.map((m) => refused(m.id)).find(Boolean) ?? refused("");
            return (
              <>
                {note ? (
                  <p className="line-note" role="status">
                    {note}
                  </p>
                ) : null}
                <p>
                  <Ticked text={field.hint} />
                </p>
                {missing ? <p>{missing}</p> : null}
              </>
            );
          }}
          save={({ value }) => {
            const note = resetNoteFor(value);
            return settingsWith((settings) => {
              if (value === "") delete settings[field.key];
              else settings[field.key] = value;
              if (note) {
                delete settings.effort;
                if (agent.adapter === "pi") delete settings.thinking;
              }
            }).then((res) => {
              setEffortResetNote(note);
              return res;
            });
          }}
        />
      );
    }
    if (field.key === "effort" && field.input === "select") {
      const savedEffort = savedEffortValue(agent.adapter, config);
      const activeModels =
        slug !== null ? effectiveOpenRouterCatalog.models : effectiveHarnessCatalog.models;
      const activeModelId = slug !== null ? slug : plainModel;
      const levels = validEffortLevels(activeModelId, activeModels);
      if (levels.length === 0 && savedEffort === "") return null;
      const effectiveModel = effectiveModelOption(activeModelId, activeModels);
      const matchedEffort =
        savedEffort === "" && slug === null
          ? resolveModelOption(plainModel, activeModels)?.matchedEffort ?? null
          : null;
      const defLabel = defaultEffortLabel(effectiveModel);
      const shown =
        savedEffort !== ""
          ? effortLabel(savedEffort)
          : matchedEffort
            ? effortLabel(matchedEffort)
            : quiet(defLabel);
      return (
        <Line<string>
          key={field.key}
          {...line}
          id={`setting-${field.key}`}
          label={field.label}
          shown={shown}
          saved={savedEffort}
          clean={(draft) => draft.trim()}
          field={({ draft, set, id, busy }) => (
            <Pick id={id} value={draft} onChange={(e) => set(e.target.value)} disabled={busy}>
              <option value="">{defLabel}</option>
              {levels.map((level) => (
                <option key={level} value={level}>
                  {effortLabel(level)}
                </option>
              ))}
              {savedEffort !== "" && !levels.includes(savedEffort as EffortLevel) ? (
                <option value={savedEffort}>{effortLabel(savedEffort)}</option>
              ) : null}
            </Pick>
          )}
          hint={() => (
            <>
              {effortResetNote ? (
                <p className="line-note" role="status">
                  {effortResetNote}
                </p>
              ) : null}
              <p>
                <Ticked text={field.hint} />
              </p>
            </>
          )}
          save={(value) => {
            setEffortResetNote(null);
            return settingsWith((settings) => {
              if (value === "") delete settings.effort;
              else settings.effort = value;
              if (agent.adapter === "pi") delete settings.thinking;
            });
          }}
        />
      );
    }
    if (field.input === "checkbox") {
      const saved = typeof stored === "boolean" ? stored : field.defaultValue;
      return (
        <Line<boolean>
          key={field.key}
          {...line}
          id={`setting-${field.key}`}
          label={field.label}
          group
          shown={saved ? "On" : quiet("Off")}
          saved={saved}
          field={({ draft, set, id, busy }) => (
            <Switch id={id} label={field.label} checked={draft} onChange={set} disabled={busy} />
          )}
          hint={hint}
          save={(value) =>
            settingsWith((settings) => {
              if (value === field.defaultValue) delete settings[field.key];
              else settings[field.key] = value;
            })
          }
        />
      );
    }
    const saved = typeof stored === "string" || typeof stored === "number" ? String(stored) : "";
    /** Why the computer would refuse this value now, or null: asked before anything is sent. */
    const refused = (value: string) =>
      // What is saved already is never refused here: nothing is sent for it.
      value === saved ? null : settingProblem(agent.adapter, field, value, savedSettings(now.current));
    if (field.input === "choice" || field.input === "ticks") {
      const ticks = field.input === "ticks" ? field : null;
      // The menu offers nothing the computer would refuse for this agent, and says why not.
      const options = field.input === "choice" ? field.options.filter((option) => !refused(option)) : [];
      const missing =
        field.input === "choice" ? (field.options.map(refused).find(Boolean) ?? refused("")) : null;
      // As it would be saved: what is typed in the text field counts, added or not; that field
      // opened and left empty counts for nothing.
      const clean = (draft: Picked): Picked => {
        if (!ticks) return { value: draft.other?.trim() || draft.value, other: null };
        const typed = splitTicks(draft.other ?? "");
        const value =
          typed.length > 0
            ? [...new Set([...splitTicks(draft.value), ...typed])].join(ticks.separator)
            : draft.value;
        // The same names as are saved, however the saved text is written: nothing to send.
        return { value: same(splitTicks(value), splitTicks(saved)) ? saved : value, other: null };
      };
      return (
        <Line<Picked>
          key={field.key}
          {...line}
          id={`setting-${field.key}`}
          label={field.label}
          // A tick menu is a button named by what is ticked, not a field the name labels.
          group={ticks !== null}
          shown={
            saved !== "" ? (
              <span className="path">{saved}</span>
            ) : (
              quiet(field.input === "ticks" ? "None" : field.defaultLabel)
            )
          }
          saved={{ value: saved, other: null }}
          clean={clean}
          check={(draft) => {
            if (field.input === "ticks") {
              const wrong = ruleProblem(draft.other ?? "");
              if (wrong) return wrong;
            } else if (draft.other !== null && draft.other.trim() === "") return field.otherEmpty;
            return refused(clean(draft).value);
          }}
          field={(p) =>
            field.input === "choice" ? (
              <ChoicePick field={field} {...p} options={options} blank={!refused("")} />
            ) : (
              <TickMenu field={field} {...p} />
            )
          }
          hint={(draft) => (
            <>
              <p>
                <Ticked text={field.hint} />
              </p>
              {ticks && splitTicks(draft.value).length === 0 ? <p>{ticks.none}</p> : null}
              {missing ? <p>{missing}</p> : null}
            </>
          )}
          save={({ value }) =>
            settingsWith((settings) => {
              if (value === "") delete settings[field.key];
              else settings[field.key] = value;
            })
          }
        />
      );
    }
    const required = "required" in field && field.required === true;
    const mono = "mono" in field && field.mono === true;
    return (
      <Line<string>
        key={field.key}
        {...line}
        id={`setting-${field.key}`}
        label={field.label}
        shown={
          saved !== "" ? (
            <span className={mono ? "path" : undefined}>{saved}</span>
          ) : (
              quiet(field.input === "select" ? field.defaultLabel : "Not set")
            )
          }
          saved={saved}
          clean={(draft) => draft.trim()}
          check={(draft) => {
            const text = draft.trim();
            return text === "" && required ? `${field.label} is required.` : refused(text);
          }}
          field={({ draft, set, id, busy }) =>
            field.input === "select" ? (
              <Pick id={id} value={draft} onChange={(e) => set(e.target.value)} disabled={busy}>
                <option value="">{field.defaultLabel}</option>
                {field.options.map((option) => (
                  <option key={option} value={option}>
                    {option}
                  </option>
                ))}
              </Pick>
            ) : (
              <input
                id={id}
                className={mono ? "line-input line-mono" : "line-input"}
                type="text"
                placeholder={field.placeholder}
                autoComplete="off"
                autoCapitalize="off"
                spellCheck={false}
                value={draft}
                onChange={(e) => set(e.target.value)}
                disabled={busy}
              />
            )
          }
          hint={hint}
          save={(value) =>
            settingsWith((settings) => {
              if (value === "") delete settings[field.key];
              else settings[field.key] = value;
            })
          }
        />
      );
    }

    return (
      <>
        <section data-testid="agent-instructions">
          <h2 className="label">Instructions</h2>
          <div className="prose-box">
            <Line<string>
              {...line}
              id="instructions"
              label="Instructions"
              prose
              long
              shown={
                agent.instructions ? <span className="line-text">{agent.instructions}</span> : noInstructions
              }
              saved={agent.instructions}
              field={({ draft, set, id, busy }) => (
                <textarea
                  id={id}
                  className="line-input line-long"
                  rows={8}
                  placeholder="Focus on clean, tested changes and leave short progress comments."
                  value={draft}
                  onChange={(e) => set(e.target.value)}
                  disabled={busy}
                />
              )}
              hint={() => "Added to its prompt on every run."}
              save={(value) => onUpdate({ instructions: value })}
            />
            {writtenBy ? (
              <p className="prose-by">
                Written by {writtenBy.name} on {writtenBy.date}
              </p>
            ) : null}
          </div>
        </section>

        <section aria-labelledby="agent-settings-title">
          <h2 className="label" id="agent-settings-title">
            Settings
          </h2>
          {readOnly ? null : <p className="lines-how">Press a line to change it.</p>}
          <ul className="lines" data-testid="agent-lines">
            <Line<string>
              {...line}
              id="name"
              label="Name"
              shown={agent.name}
              saved={agent.name}
              clean={(draft) => draft.trim()}
              check={(draft) => (draft.trim() ? null : "Name is required.")}
              field={({ draft, set, id, busy }) => (
                <input
                  id={id}
                  className="line-input"
                  type="text"
                  autoComplete="off"
                  value={draft}
                  onChange={(e) => set(e.target.value)}
                  disabled={busy}
                />
              )}
              save={(value) => onUpdate({ name: value })}
            />
            <Line<string>
              {...line}
              id="title"
              label="What it does"
              shown={agent.title.trim() || quiet("Not said")}
              saved={agent.title}
              clean={(draft) => draft.trim()}
              check={(draft) => (draft.trim() ? null : "Say what it does in a few words.")}
              field={({ draft, set, id, busy }) => (
                <input
                  id={id}
                  className="line-input"
                  type="text"
                  autoComplete="off"
                  maxLength={200}
                  value={draft}
                  onChange={(e) => set(e.target.value)}
                  disabled={busy}
                />
              )}
              save={(value) => onUpdate({ title: value })}
            />
            {through ? (
              // In a team, its manager is the agent above the team (plan/22): said, not chosen.
              <Line<string>
                {...line}
                readOnly
                id="reports-to"
                label="Reports to"
                shown={through}
                saved={agent.reports_to ?? ""}
                field={() => null}
                save={() => Promise.resolve()}
              />
            ) : (
            <Line<string>
              {...line}
              id="reports-to"
              label="Reports to"
              shown={manager ? `${manager.name}, ${manager.title}` : "You"}
              saved={agent.reports_to ?? ""}
              field={({ draft, set, id, busy }) => (
                <Pick id={id} value={draft} onChange={(e) => set(e.target.value)} disabled={busy}>
                  <option value="">You</option>
                  {bosses.map((boss) => (
                    <option key={boss.id} value={boss.id}>
                      {boss.name}, {boss.title}
                    </option>
                  ))}
                </Pick>
              )}
              hint={(draft) =>
                agent.independent && draft !== ""
                  ? `${agent.name} stops working on its own when it reports to someone.`
                  : "It can see tasks assigned to itself and anyone below it in the tree."
              }
              // An agent on its own takes no manager, so the two change together.
              save={(value) =>
                onUpdate({
                  reports_to: value || null,
                  ...(now.current.independent && value ? { independent: false } : {}),
                })
              }
            />
          )}
          {teams !== undefined && !agent.independent ? (
            <Line<string>
              {...line}
              id="team"
              label="Team"
              shown={currentTeam ? teamPath(currentTeam, teams) : quiet("No team")}
              saved={agent.team_id ?? ""}
              field={({ draft, set, id, busy }) => (
                <Pick id={id} value={draft} onChange={(e) => set(e.target.value)} disabled={busy}>
                  <option value="">No team</option>
                  {joinable.map(({ team, path }) => (
                    <option key={team.id} value={team.id}>
                      {path}
                    </option>
                  ))}
                </Pick>
              )}
              hint={(draft) =>
                draft
                  ? "Everyone in a team reports to the agent above it."
                  : agent.team_id
                    ? `Out of the team, ${agent.name} keeps its manager.`
                    : "It reports to whom you choose under Reports to."
              }
              save={(value) => onUpdate({ team_id: value || null })}
            />
          ) : null}
          {projects !== undefined ? (
            <Line<ProjectDraft>
              {...line}
              id="projects"
              label="Projects"
              group
              shown={
                (agent.project_ids ?? []).length === 0 ? (
                  quiet("None")
                ) : (
                  <span className="line-secrets">
                    {(agent.project_ids ?? []).map((pid) => (
                      <span key={pid}>
                        <span className="path">
                          {projects.find((p) => p.id === pid)?.name ?? pid}
                        </span>{" "}
                        {pid === agent.default_project_id ? quiet("default") : null}
                      </span>
                    ))}
                  </span>
                )
              }
              saved={{
                ids: [...(agent.project_ids ?? [])],
                defaultId: agent.default_project_id ?? null,
              }}
              clean={(draft) => ({
                ids: draft.ids,
                defaultId: draft.defaultId,
              })}
              field={({ draft, set, id, busy }) => (
                <ProjectMenu projects={projects} draft={draft} set={set} id={id} busy={busy} />
              )}
              hint={() =>
                "Its tasks are filed under these. The default project is what a task without a project of its own joins; one project becomes the default."
              }
              save={(value) =>
                onUpdate({ project_ids: value.ids, default_project_id: value.defaultId })
              }
            />
          ) : null}
          {canWorkOnItsOwn && agent.reports_to == null && !agent.team_id ? (
            <Line<boolean>
              {...line}
              id="independent"
              label="Works on its own"
              group
              shown={
                agent.independent ? (
                  <>
                    On {quiet("outside the team, with its own memory and its own folder")}
                  </>
                ) : (
                  quiet("Off")
                )
              }
              saved={Boolean(agent.independent)}
              field={({ draft, set, id, busy }) => (
                <Switch id={id} label="Works on its own" checked={draft} onChange={set} disabled={busy} />
              )}
              hint={(draft) =>
                draft
                  ? "It works for you outside the team, with a memory of its own. Its memory tools do not reach company memory; it is not sandboxed."
                  : "Off: it is on the team and uses company memory."
              }
              save={(value) => onUpdate({ independent: value })}
            />
          ) : null}
          <Line<string>
            {...line}
            id="heartbeat"
            label="Wakes"
            shown={formatHeartbeat(agent.heartbeat_interval_s)}
            saved={agent.heartbeat_interval_s != null ? String(agent.heartbeat_interval_s) : ""}
            clean={(draft) => draft.trim()}
            check={(draft) => {
              const text = draft.trim();
              return text === "" || (Number.isInteger(Number(text)) && Number(text) > 0)
                ? null
                : "Wakes takes a positive whole number of seconds.";
            }}
            field={({ draft, set, id, busy }) => (
              <input
                id={id}
                className="line-input"
                type="text"
                inputMode="numeric"
                placeholder="Only when woken"
                autoComplete="off"
                value={draft}
                onChange={(e) => set(e.target.value)}
                disabled={busy}
              />
            )}
            hint={() => "Seconds between wake-ups. Leave blank to run only when woken by a task or comment."}
            save={(value) => onUpdate({ heartbeat_interval_s: value === "" ? null : Number(value) })}
          />
          <Line<AgentTrust>
            {...line}
            id="trust"
            label="Memory trust"
            shown={
              <>
                {trust.main} {quiet(trust.note)}
              </>
            }
            saved={agent.trust}
            field={({ draft, set, id, busy }) => (
              <Pick id={id} value={draft} onChange={(e) => set(e.target.value as AgentTrust)} disabled={busy}>
                <option value="trusted">Trusted</option>
                <option value="low">Low</option>
              </Pick>
            )}
            hint={(draft) =>
              draft === "trusted"
                ? "Trusted: writes to memory directly."
                : "Low: its changes wait for your approval."
            }
            save={(value) => onUpdate({ trust: value })}
          />
          {ownInstructions && ownInstructions.company !== undefined ? (
            <Line<OwnInstructionsChoice>
              {...line}
              id="own-instructions"
              label="Can change its own instructions"
              shown={ownInstructionsWords(agent.can_edit_own_instructions, ownInstructions.company)}
              saved={ownInstructionsCurrent(agent.can_edit_own_instructions)}
              field={({ draft, set, id, busy }) => (
                <Pick
                  id={id}
                  value={draft}
                  onChange={(e) => set(e.target.value as OwnInstructionsChoice)}
                  disabled={busy}
                >
                  <option value="company">
                    {ownInstructionsWords(null, ownInstructions.company ?? false)}
                  </option>
                  <option value="on">On</option>
                  <option value="off">Off</option>
                </Pick>
              )}
              hint={(draft) =>
                (ownInstructionsChoice(draft) ?? ownInstructions.company)
                  ? `On: ${agent.name} may rewrite its instructions in any run. Each change says it wrote them.`
                  : `Off: ${agent.name} writes its instructions only during its introduction, and never over yours.`
              }
              save={(value) => onUpdate({ can_edit_own_instructions: ownInstructionsChoice(value) })}
            />
          ) : null}
          {useAllConnectors && useAllConnectors.company !== undefined ? (
            <Line<OwnInstructionsChoice>
              {...line}
              id="use-all-connectors"
              label="Uses every connector"
              shown={ownInstructionsWords(agent.use_all_connectors, useAllConnectors.company)}
              saved={ownInstructionsCurrent(agent.use_all_connectors)}
              field={({ draft, set, id, busy }) => (
                <Pick
                  id={id}
                  value={draft}
                  onChange={(e) => set(e.target.value as OwnInstructionsChoice)}
                  disabled={busy}
                >
                  <option value="company">
                    {ownInstructionsWords(null, useAllConnectors.company ?? false)}
                  </option>
                  <option value="on">On</option>
                  <option value="off">Off</option>
                </Pick>
              )}
              hint={(draft) =>
                (ownInstructionsChoice(draft) ?? useAllConnectors.company)
                  ? `On: ${agent.name} can use every enabled connector without an explicit grant (explicit grants still narrow scope; per-call approvals still ask).`
                  : `Off: ${agent.name} sees and can call only the connectors you explicitly grant it.`
              }
              save={(value) => onUpdate({ use_all_connectors: ownInstructionsChoice(value) })}
            />
          ) : null}
          {fullSubagentControl && fullSubagentControl.company !== undefined && !agent.independent ? (
            agent.trust === "low" ? (
              <li className="line">
                <div className="line-row">
                  <span className="line-name">Has full control of its sub-agents</span>
                  <span className="line-value">{quiet("Unavailable for low-trust agents")}</span>
                </div>
              </li>
            ) : (
              <Line<OwnInstructionsChoice>
                {...line}
                id="full-subagent-control"
                label="Has full control of its sub-agents"
                shown={ownInstructionsWords(agent.full_subagent_control, fullSubagentControl.company)}
                saved={ownInstructionsCurrent(agent.full_subagent_control)}
                field={({ draft, set, id, busy }) => (
                  <Pick
                    id={id}
                    value={draft}
                    onChange={(e) => set(e.target.value as OwnInstructionsChoice)}
                    disabled={busy}
                  >
                    <option value="company">
                      {ownInstructionsWords(null, fullSubagentControl.company ?? false)}
                    </option>
                    <option value="on">On</option>
                    <option value="off">Off</option>
                  </Pick>
                )}
                hint={(draft) =>
                  (ownInstructionsChoice(draft) ?? fullSubagentControl.company)
                    ? `On: ${agent.name} can inspect subordinates, reparent or move teams, adjust fallback and workspace settings, manage connector grants, set subordinate or team budgets, run or cancel runs, and list skills. Hiring and deleting still follow your Hiring settings.`
                    : `Off: ${agent.name} gets the narrow tools only.`
                }
                save={(value) => onUpdate({ full_subagent_control: ownInstructionsChoice(value) })}
              />
            )
          ) : null}
          {canWorkspaceMode ? (
            <Line<"" | "worktree" | "in_place">
              {...line}
              id="workspace-mode"
              label="Workspace mode"
              shown={
                agent.workspace_mode === "worktree"
                  ? "Per-task git worktree"
                  : agent.workspace_mode === "in_place"
                    ? "In place (shared folder)"
                    : quiet("Follow project setting")
              }
              saved={agent.workspace_mode ?? ""}
              field={({ draft, set, id, busy }) => (
                <Pick
                  id={id}
                  value={draft}
                  onChange={(e) => set(e.target.value as "" | "worktree" | "in_place")}
                  disabled={busy}
                >
                  <option value="">Follow project setting</option>
                  <option value="worktree">Per-task git worktree</option>
                  <option value="in_place">In place (shared folder)</option>
                </Pick>
              )}
              hint={() =>
                "Overrides the project's workspace mode when this agent runs on a git project."
              }
              save={(value) => onUpdate({ workspace_mode: value || null })}
            />
          ) : null}
          <li className="line">
            <div className="line-row">
              <span className="line-name">Budget</span>
              <span className="line-value">{budget}</span>
            </div>
          </li>
        </ul>
      </section>

      <section aria-labelledby="agent-tool-title" data-testid="agent-settings">
        <h2 className="label" id="agent-tool-title">
          How it runs
        </h2>
        <ul className="lines">
          <Line<{ kind: AdapterKind; need: string }>
            {...line}
            id="adapter"
            label="Runs on"
            shown={spec ? toolName : `${toolName} ${"(not available yet)"}`}
            saved={{ kind: agent.adapter, need: "" }}
            clean={(draft) => ({ kind: draft.kind, need: draft.kind === agent.adapter ? "" : draft.need.trim() })}
            check={(draft) => {
              const needs = requiredOf(draft.kind);
              if (draft.kind === agent.adapter || !needs) return null;
              const text = draft.need.trim();
              if (text === "") return `${needs.label} is required.`;
              return draft.kind === "http" && !/^https?:\/\/\S+$/i.test(text)
                ? "An address starts with http:// or https://."
                : null;
            }}
            field={({ draft, set, id, busy }) => {
              const needs = draft.kind === agent.adapter ? null : requiredOf(draft.kind);
              return (
                <>
                  <Pick
                    id={id}
                    value={draft.kind}
                    onChange={(e) => set({ kind: e.target.value as AdapterKind, need: "" })}
                    disabled={busy}
                  >
                    {spec ? null : (
                      <option value={agent.adapter} disabled>
                        {toolName} (not available yet)
                      </option>
                    )}
                    {AVAILABLE_KINDS.filter(
                      (kind) => kind !== "antigravity" || canAntigravity || agent.adapter === "antigravity",
                    ).map((kind) => (
                      <option key={kind} value={kind}>
                        {ADAPTER_LABELS[kind]}
                      </option>
                    ))}
                  </Pick>
                  {needs ? (
                    <>
                      <label className="line-sub" htmlFor={`${id}-need`}>
                        {needs.label}
                      </label>
                      <input
                        id={`${id}-need`}
                        className="line-input line-mono"
                        type="text"
                        placeholder={"placeholder" in needs ? needs.placeholder : undefined}
                        autoComplete="off"
                        autoCapitalize="off"
                        spellCheck={false}
                        value={draft.need}
                        onChange={(e) => set({ ...draft, need: e.target.value })}
                        disabled={busy}
                      />
                      <p className="line-hint">
                        <Ticked text={needs.hint} />
                      </p>
                    </>
                  ) : null}
                </>
              );
            }}
            hint={(draft) => {
              const note = limitNote(draft.kind);
              return (
                <>
                  {draft.kind !== agent.adapter ? (
                    <p>Settings do not carry over to another tool. Its own are set here once it is changed.</p>
                  ) : null}
                  {note ? <p data-testid="limit-note">{note}</p> : null}
                  <ToolNotice adapter={draft.kind} who={agent.name} />
                </>
              );
            }}
            save={(value) =>
              new Promise((resolve, reject) => {
                const needs = requiredOf(value.kind);
                setAsking({
                  kind: value.kind,
                  patch: {
                    adapter: value.kind,
                    ...(needs ? { adapter_config: { [needs.key]: value.need } } : {}),
                  },
                  resolve,
                  reject,
                });
              })
            }
          />
          {offersOpenRouter ? (
            <Line<{ on: boolean; model: ModelPickerValue }>
              {...line}
              id="openrouter"
              label="Use OpenRouter"
              group
              shown={
                slug !== null ? (
                  <>On {quiet(modelLabel(slug, effectiveOpenRouterCatalog.models))}</>
                ) : (
                  quiet("Off")
                )
              }
              saved={{ on: slug !== null, model: { value: savedModel, other: null } }}
              clean={(draft) => {
                const raw = draft.model.other !== null ? draft.model.other.trim() : draft.model.value.trim();
                return { on: draft.on, model: { value: raw, other: null } };
              }}
              check={(draft) => {
                if (!draft.on) return null;
                const raw = draft.model.other !== null ? draft.model.other.trim() : draft.model.value.trim();
                return slugProblem(raw);
              }}
              field={({ draft, set, id, busy }) => (
                <>
                  <Switch
                    id={id}
                    label="Use OpenRouter"
                    checked={draft.on}
                    // Off hides the model, and a hidden field holds nothing: what was typed
                    // there is neither saved nor counted as a change.
                    onChange={(on) =>
                      set(on ? { ...draft, on } : { on, model: { value: savedModel, other: null } })
                    }
                    disabled={busy}
                  />
                  {draft.on ? (
                    <>
                      <label className="line-sub" htmlFor={`${id}-model`}>
                        OpenRouter model
                      </label>
                      <ModelPicker
                        id={`${id}-model`}
                        label="OpenRouter model"
                        models={effectiveOpenRouterCatalog.models}
                        draft={draft.model}
                        onChange={(model) => set({ ...draft, model })}
                        allowDefault={false}
                        placeholder="anthropic/claude-sonnet-4-5"
                        disabled={busy}
                        caption={openRouterCatalogCaption(effectiveOpenRouterCatalog)}
                        onRefresh={onRefreshOpenRouterModels}
                        refreshing={refreshingOpenRouterModels}
                      />
                    </>
                  ) : null}
                </>
              )}
              hint={(draft) =>
                draft.on && !ownKey && openRouter?.keySet === false ? (
                  <p data-testid="openrouter-key-notice">
                    No OpenRouter key is set, so this agent will wait.{" "}
                    <Link to={OPENROUTER_SETTINGS_PATH} className="line-link">
                      Add your OpenRouter key in Settings
                    </Link>
                  </p>
                ) : null
              }
              save={(value) => {
                const settings = savedSettings(now.current);
                if (value.on) {
                  return onUpdate({
                    adapter_config: configForOpenRouter(agent.adapter, value.model.value, settings),
                  });
                }
                // Off: the tool's own provider and model again.
                delete settings.provider;
                if (value.model.value) settings.model = value.model.value;
                else delete settings.model;
                return onUpdate({ adapter_config: settings });
              }}
            />
          ) : null}
          {shownFields(agent.adapter, config, canBlockTools, canModelCatalog).map(setting)}
          {spec ? (
            <Line<SecretRow[]>
              {...line}
              id="list"
              label={spec.list.label}
              group
              mustReload
              shown={
                names.length === 0 ? (
                  quiet("None")
                ) : (
                  <span className="line-secrets">
                    {names.map((name) => (
                      <span key={name}>
                        <span className="path">{name}</span> {quiet("set")}
                      </span>
                    ))}
                  </span>
                )
              }
              saved={keptRows(names)}
              reload={async () => keptRows(savedNames(await onReload()))}
              check={(rows) => {
                const built = rowsToConfig(rows, spec.list);
                return built.ok ? null : built.error;
              }}
              clean={(rows) => {
                // As it would be saved: the names kept, in order, when nothing was typed.
                const built = rowsToConfig(rows, spec.list);
                const kept =
                  built.ok && Object.values(built.value).every((value) => typeof value !== "string");
                return kept ? keptRows(Object.keys(built.value)) : rows;
              }}
              field={({ draft, set, busy }) => (
                <SecretListEditor spec={spec.list} rows={draft} onChange={set} disabled={busy} />
              )}
              hint={() => spec.list.hint}
              save={(rows) =>
                settingsWith((settings) => {
                  const built = rowsToConfig(rows, spec.list);
                  if (!built.ok) throw new Error(built.error);
                  if (Object.keys(built.value).length > 0) settings[spec.list.key] = built.value;
                  else delete settings[spec.list.key];
                })
              }
            />
          ) : null}
        </ul>
        {/* The limit that applies to the tool it runs on now. */}
        {spec && limitNote(agent.adapter, { openrouter: slug !== null }) && editor.open !== "adapter" ? (
          <p className="lines-note" data-testid="limit-note">
            {limitNote(agent.adapter, { openrouter: slug !== null })}
          </p>
        ) : null}
        {spec ? null : (
          <>
            <p className="home-note" role="status">
              {toolName} is not available yet, so this agent cannot run. Choose something else for it
              to run on to give it settings.
            </p>
            <UnavailableSettings config={config} />
          </>
        )}
        {notes.length > 0 ? (
          <details className="task-details lines-about">
            <summary>How {toolName} runs</summary>
            <div className="lines-notes" data-testid="adapter-notes">
              {notes.map((text) => (
                <p key={text}>
                  <Ticked text={text} />
                </p>
              ))}
            </div>
          </details>
        ) : null}
      </section>

      <ConfirmDialog
        open={asking !== null}
        onOpenChange={(isOpen) => {
          if (isOpen || !asking) return;
          asking.reject(KEPT);
          setAsking(null);
        }}
        title={`Change what ${agent.name} runs on?`}
        description={`Settings do not carry over. Changing ${agent.name} to ${
          asking ? ADAPTER_LABELS[asking.kind] : ""
        } clears its command, model, environment and the other settings of ${toolName}.`}
        confirmLabel={`Change to ${asking ? ADAPTER_LABELS[asking.kind] : ""}`}
        cancelLabel={`Keep ${toolName}`}
        confirmVariant="primary"
        onConfirm={() => {
          if (!asking) return;
          const { patch, resolve, reject } = asking;
          setAsking(null);
          onUpdate(patch).then(resolve, reject);
        }}
      />
    </>
  );
}

/** The one setting a tool cannot run without (a program's command, a web service's address). */
function requiredOf(kind: AdapterKind): SettingField | null {
  return KIND_SPECS[kind].fields.find((field) => "required" in field && field.required === true) ?? null;
}
