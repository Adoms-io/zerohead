import { Check, ChevronDown } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import type { ModelOption } from "../../api/types";
import { OTHER_CHOICE } from "../../lib/agentSettings";
import {
  defaultModelLabel,
  filterModels,
  isLargeCatalog,
  modelLabel,
  resolveModelOption,
} from "../../lib/models";
import { Pick } from "./Pick";

export interface ModelPickerValue {
  value: string;
  other: string | null;
}

export interface ModelPickerProps {
  id: string;
  label: string;
  models: readonly ModelOption[];
  draft: ModelPickerValue;
  onChange: (next: ModelPickerValue) => void;
  /** Whether a blank/"Default" option is offered (true for harness models, false for OpenRouter). */
  allowDefault?: boolean;
  placeholder?: string;
  disabled?: boolean;
  /** Quiet caption under the picker (e.g. subscription source + updated time, or fallback notice). */
  caption?: string;
  onRefresh?: () => void;
  refreshing?: boolean;
  /** Optional filter for options that the server would refuse (e.g. Pi + OpenRouter). */
  filterOption?: (id: string) => boolean;
  ariaInvalid?: boolean;
  ariaDescribedBy?: string;
}

/**
 * Adaptive model selector (`plan/30` §4.1):
 * - Short catalogs: native `<select>` with human labels, optional "Show older models" toggle for
 *   `secondary` models, and "Other model…" at the bottom.
 * - Large catalogs: accessible searchable listbox with instant client-side filtering and
 *   "Other model…" at the bottom.
 */
export function ModelPicker({
  id,
  label,
  models,
  draft,
  onChange,
  allowDefault = true,
  placeholder,
  disabled = false,
  caption,
  onRefresh,
  refreshing = false,
  filterOption,
  ariaInvalid,
  ariaDescribedBy,
}: ModelPickerProps) {
  const visibleModels = useMemo(
    () => (filterOption ? models.filter((m) => filterOption(m.id)) : [...models]),
    [models, filterOption],
  );
  const large = isLargeCatalog(visibleModels);

  const primaryModels = useMemo(
    () => visibleModels.filter((m) => !m.secondary),
    [visibleModels],
  );
  const olderModels = useMemo(
    () => visibleModels.filter((m) => m.secondary),
    [visibleModels],
  );

  // Auto-expand older models if the currently saved model is one of them.
  const savedInOlder = useMemo(() => {
    if (!draft.value) return false;
    const match = resolveModelOption(draft.value, olderModels);
    return match !== null;
  }, [draft.value, olderModels]);
  const [showOlder, setShowOlder] = useState(savedInOlder);
  useEffect(() => {
    if (savedInOlder) setShowOlder(true);
  }, [savedInOlder]);

  const shownInSelect = useMemo(
    () => (showOlder ? [...primaryModels, ...olderModels] : primaryModels),
    [primaryModels, olderModels, showOlder],
  );
  const resolvedInSelect = useMemo(
    () => (draft.value !== "" ? resolveModelOption(draft.value, shownInSelect) : null),
    [draft.value, shownInSelect],
  );
  const isCustomInSelect = draft.value !== "" && resolvedInSelect === null;

  const selectDefaultLabel = defaultModelLabel(models);

  const otherInput = (
    draft.other !== null ? (
      <>
        <label className="line-sub" htmlFor={`${id}-other`}>
          Other model
        </label>
        <input
          id={`${id}-other`}
          className="line-input line-mono"
          type="text"
          placeholder={placeholder}
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          autoFocus
          value={draft.other}
          onChange={(e) => onChange({ ...draft, other: e.target.value })}
          disabled={disabled}
        />
      </>
    ) : null
  );

  const captionRow =
    caption || onRefresh ? (
      <div className="model-caption">
        {caption ? <span>{caption}</span> : null}
        {onRefresh ? (
          <button
            type="button"
            className="line-link"
            onClick={onRefresh}
            disabled={disabled || refreshing}
          >
            {refreshing ? "Refreshing…" : "Refresh"}
          </button>
        ) : null}
      </div>
    ) : null;

  if (!large) {
    const selectValue =
      draft.other !== null
        ? OTHER_CHOICE
        : resolvedInSelect
          ? resolvedInSelect.option.id
          : draft.value;
    const resolvedOwnLabel = isCustomInSelect
      ? modelLabel(draft.value, models)
      : "";
    return (
      <>
        <Pick
          id={id}
          value={selectValue}
          onChange={(e) =>
            onChange(
              e.target.value === OTHER_CHOICE
                ? { value: draft.value, other: isCustomInSelect ? draft.value : "" }
                : { value: e.target.value, other: null },
            )
          }
          disabled={disabled}
          aria-invalid={ariaInvalid}
          aria-describedby={ariaDescribedBy}
        >
          {allowDefault || draft.value === "" ? (
            <option value="">{allowDefault ? selectDefaultLabel : "Choose a model…"}</option>
          ) : null}
          {primaryModels.map((m) => (
            <option key={m.id} value={m.id}>
              {m.label}
            </option>
          ))}
          {showOlder && olderModels.length > 0 ? (
            <optgroup label="Older models">
              {olderModels.map((m) => (
                <option key={m.id} value={m.id}>
                  {m.label}
                </option>
              ))}
            </optgroup>
          ) : null}
          {isCustomInSelect ? (
            <option value={draft.value}>{resolvedOwnLabel}</option>
          ) : null}
          <option value={OTHER_CHOICE}>Other model…</option>
        </Pick>
        {olderModels.length > 0 ? (
          <div className="model-older-row">
            <button
              type="button"
              className="line-link"
              onClick={() => setShowOlder((v) => !v)}
              disabled={disabled}
            >
              {showOlder ? "Hide older models" : `Show older models (${olderModels.length})`}
            </button>
          </div>
        ) : null}
        {otherInput}
        {captionRow}
      </>
    );
  }

  return (
    <SearchableModelPicker
      id={id}
      label={label}
      models={models}
      visibleModels={visibleModels}
      draft={draft}
      onChange={onChange}
      allowDefault={allowDefault}
      disabled={disabled}
      ariaInvalid={ariaInvalid}
      ariaDescribedBy={ariaDescribedBy}
      otherInput={otherInput}
      captionRow={captionRow}
    />
  );
}

function SearchableModelPicker({
  id,
  label,
  models,
  visibleModels,
  draft,
  onChange,
  allowDefault,
  disabled,
  ariaInvalid,
  ariaDescribedBy,
  otherInput,
  captionRow,
}: {
  id: string;
  label: string;
  models: readonly ModelOption[];
  visibleModels: readonly ModelOption[];
  draft: ModelPickerValue;
  onChange: (next: ModelPickerValue) => void;
  allowDefault: boolean;
  disabled: boolean;
  ariaInvalid?: boolean;
  ariaDescribedBy?: string;
  otherInput: React.ReactNode;
  captionRow: React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const containerRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const listboxId = useId();

  useEffect(() => {
    if (open) {
      searchRef.current?.focus();
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    function handleOutside(e: MouseEvent) {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    }
    document.addEventListener("mousedown", handleOutside);
    return () => document.removeEventListener("mousedown", handleOutside);
  }, [open]);

  const filtered = useMemo(
    () => filterModels(visibleModels, query),
    [visibleModels, query],
  );

  const defLabel = defaultModelLabel(models);
  const showDefaultOption =
    allowDefault && (!query.trim() || defLabel.toLowerCase().includes(query.trim().toLowerCase()));

  const triggerText =
    draft.other !== null
      ? "Other model…"
      : draft.value === ""
        ? allowDefault
          ? defLabel
          : "Choose a model…"
        : modelLabel(draft.value, models);

  const isQuietTrigger = draft.other === null && draft.value === "" && !allowDefault;

  const isCustomValue =
    draft.value !== "" && resolveModelOption(draft.value, visibleModels) === null;

  function choose(next: ModelPickerValue) {
    onChange(next);
    setOpen(false);
    setQuery("");
  }

  return (
    <div ref={containerRef} className="model-combo">
      <button
        ref={triggerRef}
        id={id}
        type="button"
        className="line-input line-menu"
        aria-label={`${label}: ${triggerText}`}
        aria-expanded={open}
        aria-haspopup="listbox"
        aria-controls={open ? listboxId : undefined}
        aria-invalid={ariaInvalid}
        aria-describedby={ariaDescribedBy}
        disabled={disabled}
        onClick={() => setOpen((was) => !was)}
      >
        <span className={isQuietTrigger ? "line-menu-text line-quiet" : "line-menu-text"}>
          {triggerText}
        </span>
        <ChevronDown aria-hidden="true" />
      </button>

      {open ? (
        <div
          className="model-popover"
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              setOpen(false);
              triggerRef.current?.focus();
            }
          }}
        >
          <input
            ref={searchRef}
            type="search"
            className="line-input model-search-input"
            aria-label="Filter models"
            placeholder="Search models…"
            autoComplete="off"
            spellCheck={false}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                e.stopPropagation();
              }
            }}
          />
          <div id={listboxId} role="listbox" aria-label={label} className="model-listbox">
            {showDefaultOption ? (
              <button
                type="button"
                role="option"
                aria-selected={draft.other === null && draft.value === ""}
                className="menu-item model-option"
                data-current={draft.other === null && draft.value === "" ? "true" : undefined}
                onClick={() => choose({ value: "", other: null })}
              >
                <span className="model-option-label">{defLabel}</span>
                {draft.other === null && draft.value === "" ? (
                  <Check className="model-option-check" aria-hidden="true" />
                ) : null}
              </button>
            ) : null}
            {filtered.map((m) => {
              const selected = draft.other === null && draft.value === m.id;
              return (
                <button
                  key={m.id}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  className="menu-item model-option"
                  data-current={selected ? "true" : undefined}
                  onClick={() => choose({ value: m.id, other: null })}
                >
                  <span className="model-option-label">{m.label}</span>
                  {selected ? <Check className="model-option-check" aria-hidden="true" /> : null}
                </button>
              );
            })}
            {filtered.length === 0 && !showDefaultOption ? (
              <p className="model-empty">No matching models</p>
            ) : null}
            <div className="menu-sep" aria-hidden="true" />
            <button
              type="button"
              role="option"
              aria-selected={draft.other !== null}
              className="menu-item model-option"
              data-current={draft.other !== null ? "true" : undefined}
              onClick={() =>
                choose({
                  value: draft.value,
                  other: isCustomValue ? draft.value : "",
                })
              }
            >
              <span className="model-option-label">Other model…</span>
              {draft.other !== null ? (
                <Check className="model-option-check" aria-hidden="true" />
              ) : null}
            </button>
          </div>
        </div>
      ) : null}

      {otherInput}
      {captionRow}
    </div>
  );
}
