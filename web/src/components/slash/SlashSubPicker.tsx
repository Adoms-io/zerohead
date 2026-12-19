import { useMemo } from "react";
import { useCompanies, useHarnesses, useHarnessModels, useOpenRouterModels } from "../../api/hooks";
import type { AdapterKind } from "../../api/types";
import type { MenuProps } from "./SlashMenu";

type Option = { value: string; label: string };

export function usePickerOptions(adapter?: AdapterKind, model?: string | null) {
  const companies = useCompanies();
  const harnesses = useHarnesses();
  const catalogs = useHarnessModels(adapter, !!adapter);
  const router = useOpenRouterModels(adapter === "pi" || adapter === "opencode");
  return useMemo(() => {
    const models = [...(catalogs.data?.find((c) => c.harness === adapter)?.models ?? [])];
    if (adapter === "pi" || adapter === "opencode") {
      const ids = new Set(models.map((m) => m.id));
      for (const m of router.data?.models ?? []) if (!ids.has(m.id)) models.push(m);
    }
    const selected =
      models.find((m) => (model ? m.id === model || m.resolved_id === model : m.is_default)) ??
      (model?.startsWith("openrouter/") && (adapter === "pi" || adapter === "opencode")
        ? router.data?.models.find((m) => m.id === model.slice("openrouter/".length))
        : undefined);
    const options: Record<string, Option[]> = {
      model: models.map((m) => ({ value: m.id, label: m.label })),
      effort: (selected?.effort_levels ?? []).map((value) => ({ value, label: value })),
      company: [
        { value: "off", label: "Independent" },
        ...(companies.data ?? []).map((c) => ({ value: c.name, label: c.name })),
      ],
      harness: (harnesses.data ?? [])
        .filter((h) => h.state === "connected" && !h.missing)
        .map((h) => ({ value: h.harness, label: h.label })),
    };
    return options;
  }, [adapter, model, companies.data, harnesses.data, catalogs.data, router.data]);
}

export function SlashSubPicker({
  id,
  options,
  active,
  choose,
  picker,
}: MenuProps<Option> & { picker: string }) {
  return (
    <div className="slash-menu" role="listbox" aria-label={"Choose " + picker} id={id}>
      <div role="group" aria-labelledby={id + "-heading"}>
        <div id={id + "-heading"} className="slash-heading">
          Choose {picker}
        </div>
        {options.map((option, i) => (
          <button
            type="button"
            role="option"
            tabIndex={-1}
            key={option.value}
            id={id + i}
            aria-selected={i === active}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => choose(i)}
          >
            <code>{option.label}</code>
            {option.label !== option.value && <span>{option.value}</span>}
          </button>
        ))}
      </div>
    </div>
  );
}
