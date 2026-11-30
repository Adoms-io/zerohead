import { useState } from "react";
import { Hourglass, Plug } from "lucide-react";
import { useCreateConnector } from "../../api/hooks";
import type {
  CompanyId,
  Connector,
  ConnectorAuth,
  ConnectorPreset,
  ConnectorsCreateParams,
} from "../../api/types";
import { formatErrorMessage } from "../../lib/errors";
import { Button, Field, InlineAlert, Input, Select } from "../ui";

type Step = { kind: "choose" } | { kind: "preset"; preset: ConnectorPreset } | { kind: "custom" };

/** `My GitHub Server` becomes `mygithubserve`: lowercase letters and digits, 12 at most. */
export function suggestSlug(name: string): string {
  const slug = name.toLowerCase().replace(/[^a-z0-9]/g, "");
  return slug.replace(/^[0-9]+/, "").slice(0, 12);
}

export function AddConnectorForm({
  companyId,
  presets,
  onCreated,
  onCancel,
}: {
  companyId: CompanyId;
  presets: ConnectorPreset[];
  onCreated: (connector: Connector) => void;
  onCancel: () => void;
}) {
  const [step, setStep] = useState<Step>({ kind: "choose" });
  if (step.kind === "choose") {
    return (
      <div className="space-y-4">
        <ul className="space-y-2.5" aria-label="Presets">
          {presets.map((preset) => {
            const ready = preset.status === "ready";
            return (
              <li
                key={preset.id}
                className="space-y-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3.5"
              >
                <div className="flex flex-wrap items-center gap-2">
                  <span className="text-sm font-semibold text-[var(--text)]">{preset.name}</span>
                  <span
                    className={`rounded px-1.5 py-0.5 text-xs font-medium ${
                      ready
                        ? "bg-[var(--success-soft)] text-[var(--success)]"
                        : "bg-[var(--surface-subtle)] text-[var(--text-secondary)]"
                    }`}
                  >
                    {ready ? "Works now" : "Waiting on sign-in"}
                  </span>
                </div>
                <p className="text-xs text-[var(--text-secondary)]">{preset.status_note}</p>
                {ready ? (
                  <Button
                    size="sm"
                    variant="primary"
                    onClick={() => setStep({ kind: "preset", preset })}
                  >
                    <Plug className="h-3.5 w-3.5" aria-hidden="true" />
                    Add {preset.name}
                  </Button>
                ) : (
                  <Button size="sm" variant="secondary" disabled>
                    <Hourglass className="h-3.5 w-3.5" aria-hidden="true" />
                    Cannot be added yet
                  </Button>
                )}
              </li>
            );
          })}
        </ul>
        <div className="space-y-2 rounded-xl border border-[var(--border)] p-3.5">
          <p className="text-sm font-semibold text-[var(--text)]">Any other MCP server</p>
          <p className="text-xs text-[var(--text-secondary)]">
            Give its address. An address must be https, or http on this computer only.
          </p>
          <Button size="sm" variant="secondary" onClick={() => setStep({ kind: "custom" })}>
            Add a custom server
          </Button>
        </div>
        <Button variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    );
  }
  return (
    <ConnectorFields
      companyId={companyId}
      preset={step.kind === "preset" ? step.preset : null}
      onBack={() => setStep({ kind: "choose" })}
      onCreated={onCreated}
    />
  );
}

function ConnectorFields({
  companyId,
  preset,
  onBack,
  onCreated,
}: {
  companyId: CompanyId;
  preset: ConnectorPreset | null;
  onBack: () => void;
  onCreated: (connector: Connector) => void;
}) {
  const create = useCreateConnector();
  const [server, setServer] = useState(preset?.servers[0]?.slug ?? "");
  const [name, setName] = useState("");
  const [slug, setSlug] = useState("");
  const [slugTouched, setSlugTouched] = useState(false);
  const [url, setUrl] = useState("");
  const [authType, setAuthType] = useState<ConnectorAuth["type"]>("bearer");
  const [headerName, setHeaderName] = useState("");
  const [credential, setCredential] = useState("");
  const [error, setError] = useState<string | null>(null);

  const auth: ConnectorAuth = preset
    ? preset.auth
    : authType === "header"
      ? { type: "header", name: headerName.trim() }
      : { type: authType };
  const needsCredential = auth.type !== "none";

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    setError(null);
    const params: ConnectorsCreateParams = preset
      ? {
          company_id: companyId,
          preset_id: preset.id,
          preset_server: server,
          ...(credential ? { credential } : {}),
        }
      : {
          company_id: companyId,
          name: name.trim(),
          slug: slug.trim(),
          url: url.trim(),
          auth,
          ...(needsCredential && credential ? { credential } : {}),
        };
    try {
      const connector = await create.mutateAsync(params);
      // The secret is not kept anywhere once it is sent.
      setCredential("");
      onCreated(connector);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not add the connector."));
    }
  }

  return (
    <form onSubmit={(event) => void submit(event)} className="space-y-3.5">
      <h3 className="text-sm font-semibold text-[var(--text)]">
        {preset ? `Add ${preset.name}` : "Add a custom server"}
      </h3>
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      {preset ? (
        <>
          {preset.servers.length > 1 ? (
            <Field label="Server" htmlFor="connector-server">
              <Select
                id="connector-server"
                value={server}
                onChange={(event) => setServer(event.target.value)}
              >
                {preset.servers.map((s) => (
                  <option key={s.slug} value={s.slug}>
                    {s.name}
                  </option>
                ))}
              </Select>
            </Field>
          ) : null}
          <p className="text-xs break-all text-[var(--text-muted)]">
            {preset.servers.find((s) => s.slug === server)?.url}
          </p>
        </>
      ) : (
        <>
          <Field label="Name" htmlFor="connector-name">
            <Input
              id="connector-name"
              value={name}
              maxLength={64}
              required
              onChange={(event) => {
                setName(event.target.value);
                if (!slugTouched) setSlug(suggestSlug(event.target.value));
              }}
            />
          </Field>
          <Field
            label="Short name"
            htmlFor="connector-slug"
            hint="Up to 12 lowercase letters and digits. Agents see its tools as x_<short name>_<tool>."
          >
            <Input
              id="connector-slug"
              value={slug}
              maxLength={12}
              required
              autoCapitalize="none"
              onChange={(event) => {
                setSlugTouched(true);
                setSlug(event.target.value.toLowerCase());
              }}
            />
          </Field>
          <Field label="Address" htmlFor="connector-url" hint="The server's MCP address, https://… ">
            <Input
              id="connector-url"
              type="text"
              inputMode="url"
              value={url}
              required
              autoCapitalize="none"
              onChange={(event) => setUrl(event.target.value)}
            />
          </Field>
          <Field label="Authentication" htmlFor="connector-auth">
            <Select
              id="connector-auth"
              value={authType}
              onChange={(event) => setAuthType(event.target.value as ConnectorAuth["type"])}
            >
              <option value="bearer">Bearer token</option>
              <option value="header">A header of its own</option>
              <option value="none">None</option>
            </Select>
          </Field>
          {authType === "header" ? (
            <Field label="Header name" htmlFor="connector-header">
              <Input
                id="connector-header"
                value={headerName}
                required
                onChange={(event) => setHeaderName(event.target.value)}
              />
            </Field>
          ) : null}
        </>
      )}
      {needsCredential ? (
        <Field
          label="Credential"
          htmlFor="connector-credential"
          hint={
            preset
              ? preset.credential
              : "Typed once. zerohead keeps it sealed and never shows it again."
          }
        >
          <Input
            id="connector-credential"
            type="password"
            autoComplete="new-password"
            value={credential}
            required
            onChange={(event) => setCredential(event.target.value)}
          />
        </Field>
      ) : null}
      <div className="grid grid-cols-2 gap-2">
        <Button variant="ghost" onClick={onBack} disabled={create.isPending}>
          Back
        </Button>
        <Button type="submit" variant="primary" disabled={create.isPending}>
          {create.isPending ? "Adding…" : "Add connector"}
        </Button>
      </div>
    </form>
  );
}
