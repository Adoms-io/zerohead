import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TEMPLATES_API_LEVEL } from "../api/serverInfo";
import type {
  CompaniesExportResult,
  CompaniesImportPreviewResult,
  ImportResult,
  TemplateSummary,
} from "../api/types";
import { bytesToBase64 } from "../lib/bundleArchive";
import { COMPANY, renderInShell } from "../test/harness";
import { SettingsPage } from "./SettingsPage";

const SOLO_TEMPLATE: TemplateSummary = {
  id: "solo-saas-founder",
  name: "Solo SaaS Founder",
  description: "One generalist co-founder plus product & growth memory.",
  team_count: 1,
  agent_count: 2,
  routine_count: 1,
  budget_count: 1,
  memory_page_count: 3,
  preview: {
    company_name: "Solo SaaS Founder",
    description: "One generalist co-founder plus product & growth memory.",
    schema_version: 1,
    projects: [],
    teams: [{ slug: "product", name: "Product" }],
    agents: [
      {
        slug: "founder",
        name: "Founder",
        title: "Solo Founder",
        team_slug: undefined,
        reports_to_slug: undefined,
        independent: true,
        trust: "trusted",
        recommended_adapter: "claude_code",
        recommended_model: undefined,
      },
      {
        slug: "builder",
        name: "Builder",
        title: "Product Engineer",
        team_slug: "product",
        reports_to_slug: "founder",
        independent: false,
        trust: "trusted",
        recommended_adapter: "codex",
        recommended_model: undefined,
      },
    ],
    routines: [],
    budgets: [],
    memory_page_count: 3,
    task_template_count: 0,
    warnings: [],
  },
};

function makePreviewResult(defaultAdapter?: string): CompaniesImportPreviewResult {
  const target = (defaultAdapter ?? "claude_code") as "claude_code" | "codex";
  return {
    preview: SOLO_TEMPLATE.preview,
    connected_harnesses: ["claude_code", "codex"],
    warnings: [],
    agents: [
      {
        agent_slug: "founder",
        agent_name: "Founder",
        recommended_adapter: "claude_code",
        target_adapter: target,
        connected: true,
        remapped: target !== "claude_code",
      },
      {
        agent_slug: "builder",
        agent_name: "Builder",
        recommended_adapter: "codex",
        target_adapter: defaultAdapter ? target : "codex",
        connected: true,
        remapped: Boolean(defaultAdapter && defaultAdapter !== "codex"),
      },
    ],
  };
}

describe("Company templates and portable export/import", () => {
  afterEach(() => {
    cleanup();
    window.localStorage.clear();
    vi.restoreAllMocks();
  });

  it("hides template tabs and export card below TEMPLATES_API_LEVEL", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/settings/company",
      serverApiLevel: TEMPLATES_API_LEVEL - 1,
      routes: [{ path: "/settings/:section", element: <SettingsPage /> }],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
      },
    });

    expect(screen.queryByTestId("export-company-card")).toBeNull();

    await user.click(screen.getByRole("button", { name: "Switch company" }));
    await user.click(await screen.findByText("New company"));

    expect(screen.queryByTestId("new-company-flow")).toBeNull();
    expect(screen.getByLabelText("Company name")).toBeTruthy();
    expect(calls.some((c) => c.method === "templates.list")).toBe(false);
    expect(calls.some((c) => c.method === "companies.export")).toBe(false);
  });

  it("creates a company from a starter template with harness remapping", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/settings/company",
      serverApiLevel: TEMPLATES_API_LEVEL,
      routes: [{ path: "/settings/:section", element: <SettingsPage /> }],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "templates.list": () => ({ templates: [SOLO_TEMPLATE] }),
        "companies.import_preview": (params) => {
          const mapping = params.mapping as { default_adapter?: string } | undefined;
          return makePreviewResult(mapping?.default_adapter);
        },
        "companies.import": (params): ImportResult => ({
          company: {
            id: "comp-imported",
            name: String(params.name ?? "Solo SaaS"),
            created_at: 2,
            updated_at: 2,
          },
          teams_created: 1,
          agents_created: 2,
          projects_created: 0,
          routines_created: 0,
          budgets_created: 0,
          memory_pages_imported: 3,
          tasks_created: 0,
          warnings: [],
        }),
      },
    });

    await user.click(screen.getByRole("button", { name: "Switch company" }));
    await user.click(await screen.findByText("New company"));

    expect(screen.getByTestId("new-company-flow")).toBeTruthy();
    await user.click(screen.getByRole("tab", { name: "Template" }));
    await user.click(await screen.findByTestId("template-option-solo-saas-founder"));

    expect(await screen.findByTestId("bundle-preview-panel")).toBeTruthy();
    expect(screen.getByText(/All imported agents and routines start paused/i)).toBeTruthy();

    await user.click(screen.getByRole("button", { name: "Use Codex for all" }));
    await waitFor(() => {
      const previewCalls = calls.filter((c) => c.method === "companies.import_preview");
      expect(previewCalls.length).toBeGreaterThanOrEqual(2);
    });

    const nameInput = screen.getByLabelText("Company name");
    await user.clear(nameInput);
    await user.type(nameInput, "Orbit AI");
    await user.click(screen.getByLabelText(/Queue an introduction run/i));
    await user.click(screen.getByRole("button", { name: "Create from template" }));

    await waitFor(() => {
      const imp = calls.find((c) => c.method === "companies.import");
      expect(imp).toBeDefined();
      expect(imp?.params.name).toBe("Orbit AI");
      expect(imp?.params.introduce_on_resume).toBe(true);
      expect(imp?.params.source).toEqual({
        kind: "template",
        template_id: "solo-saas-founder",
      });
    });
  });

  it("uploads a .zerohead.tar.gz bundle in Import tab and rejects oversized archives client-side", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/settings/company",
      serverApiLevel: TEMPLATES_API_LEVEL,
      routes: [{ path: "/settings/:section", element: <SettingsPage /> }],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "companies.import_preview": () => makePreviewResult(),
      },
    });

    await user.click(screen.getByRole("button", { name: "Switch company" }));
    await user.click(await screen.findByText("New company"));
    await user.click(screen.getByRole("tab", { name: "Import" }));

    const fileInput = screen.getByLabelText("Choose bundle archive") as HTMLInputElement;

    const tooBig = new File([new Uint8Array(1_500_000)], "huge.zerohead.tar.gz", {
      type: "application/gzip",
    });
    fireEvent.change(fileInput, { target: { files: [tooBig] } });
    expect(await screen.findByText(/above the 1\.4 MB browser upload cap/i)).toBeTruthy();

    const smallBytes = new Uint8Array([1, 2, 3, 4]);
    const validFile = new File([smallBytes], "acme.zerohead.tar.gz", {
      type: "application/gzip",
    });
    Object.defineProperty(validFile, "arrayBuffer", {
      value: async () => smallBytes.buffer,
    });
    fireEvent.change(fileInput, { target: { files: [validFile] } });

    await waitFor(() => {
      const previewCall = calls.find((c) => c.method === "companies.import_preview");
      expect(previewCall).toBeDefined();
      expect(previewCall?.params.source).toEqual({
        kind: "archive_base64",
        data: bytesToBase64(smallBytes),
      });
    });
  });

  it("previews stripped items, secret warnings, and downloads .zerohead.tar.gz on Settings", async () => {
    const user = userEvent.setup();
    const createObjectUrl = vi.fn(() => "blob:zerohead-test");
    const revokeObjectUrl = vi.fn();
    Object.defineProperty(URL, "createObjectURL", { value: createObjectUrl, configurable: true });
    Object.defineProperty(URL, "revokeObjectURL", { value: revokeObjectUrl, configurable: true });
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});

    const sampleBytes = new Uint8Array([31, 139, 8, 0]);
    const dryRunResult: CompaniesExportResult = {
      filename: "acme.zerohead.tar.gz",
      dry_run: true,
      archive_base64: undefined,
      archive_bytes: 512,
      preview: SOLO_TEMPLATE.preview,
      warnings: [{ path: "memory/notes.md", line: 12, kind: "sk-..." }],
      stripped_counts: {
        secrets_stripped: 3,
        connectors_stripped: 2,
        archived_agents_stripped: 1,
        runtime_rows_stripped: 42,
        handoffs_stripped: 4,
        proposals_stripped: 0,
      },
    };

    const { calls } = await renderInShell({
      entry: "/settings/company",
      serverApiLevel: TEMPLATES_API_LEVEL,
      routes: [{ path: "/settings/:section", element: <SettingsPage /> }],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "companies.export": (params): CompaniesExportResult => {
          if (params.dry_run) return dryRunResult;
          return {
            ...dryRunResult,
            dry_run: false,
            archive_base64: bytesToBase64(sampleBytes),
          };
        },
      },
    });

    expect(await screen.findByTestId("export-company-card")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: /Export company/i }));

    expect(await screen.findByTestId("export-secret-warnings")).toBeTruthy();
    expect(screen.getByText(/memory\/notes\.md:12/)).toBeTruthy();
    expect(screen.getByText(/Stripped 3 secret keys · 2 connectors · 1 archived agents · 42 runtime rows/)).toBeTruthy();

    await user.click(screen.getByLabelText(/Block export if anything looks like a secret/i));
    await waitFor(() => {
      const strictDry = calls.find(
        (c) => c.method === "companies.export" && c.params.dry_run === true && c.params.strict === true,
      );
      expect(strictDry).toBeDefined();
    });

    // Strict mode blocks download while secret warnings exist
    expect(screen.getByTestId("export-strict-blocked-note")).toBeTruthy();
    const downloadBtn = screen.getByRole("button", { name: /Download \.zerohead\.tar\.gz/i });
    expect((downloadBtn as HTMLButtonElement).disabled).toBe(true);

    // Unchecking strict mode re-enables download
    await user.click(screen.getByLabelText(/Block export if anything looks like a secret/i));
    await waitFor(() => {
      expect((downloadBtn as HTMLButtonElement).disabled).toBe(false);
    });

    await user.click(downloadBtn);

    await waitFor(() => {
      expect(createObjectUrl).toHaveBeenCalledTimes(1);
      expect(revokeObjectUrl).toHaveBeenCalledWith("blob:zerohead-test");
      expect(screen.getByTestId("export-downloaded-note").textContent).toContain("acme.zerohead.tar.gz");
    });
  });

  it("filters out http/process from harness options and keeps preview on override error", async () => {
    const user = userEvent.setup();
    let previewCalls = 0;

    await renderInShell({
      entry: "/settings",
      serverApiLevel: TEMPLATES_API_LEVEL,
      routes: [{ path: "/settings", element: <SettingsPage /> }],
      handlers: {
        "companies.list": () => ({ companies: [COMPANY] }),
        "templates.list": () => ({ templates: [SOLO_TEMPLATE] }),
        "companies.import_preview": (params): CompaniesImportPreviewResult => {
          previewCalls += 1;
          const overrides = (params.mapping as { agent_overrides?: unknown[] } | undefined)
            ?.agent_overrides;
          if (overrides && overrides.length > 0) {
            throw new Error("override failed");
          }
          const base = makePreviewResult();
          return {
            ...base,
            connected_harnesses: ["claude_code", "codex", "http" as never],
            agents: [
              {
                ...base.agents[0]!,
                recommended_adapter: "process" as never,
                target_adapter: "codex",
              },
            ],
          };
        },
      },
    });

    await user.click(screen.getByRole("button", { name: "Switch company" }));
    await user.click(await screen.findByText("New company"));
    await user.click(await screen.findByRole("tab", { name: /Template/i }));
    await user.click(await screen.findByRole("button", { name: /Solo SaaS Founder/i }));

    const select = (await screen.findByLabelText("Harness for Founder")) as HTMLSelectElement;
    const optionValues = Array.from(select.options).map((o) => o.value);
    expect(optionValues).toEqual(["claude_code", "codex"]);
    expect(optionValues).not.toContain("http");
    expect(optionValues).not.toContain("process");

    // Triggering a failing override preserves the preview panel and shows the error
    await user.selectOptions(select, "codex");
    await waitFor(() => {
      expect(previewCalls).toBe(2);
      expect(screen.getByText(/override failed/i)).toBeTruthy();
      expect(screen.getByTestId("bundle-preview-panel")).toBeTruthy();
    });
  });
});
