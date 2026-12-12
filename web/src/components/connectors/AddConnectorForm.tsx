import { useState } from "react";
import { Link } from "react-router";
import { ExternalLink, Hourglass, KeyRound, Plug, Search } from "lucide-react";
import {
  useComposioCliStatus,
  useComposioStatus,
  useComposioToolkits,
  useConnectComposio,
  useCreateConnector,
} from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasComposio, hasComposioCli } from "../../api/serverInfo";
import type {
  CompanyId,
  ComposioToolkit,
  Connector,
  ConnectorAuth,
  ConnectorPreset,
  ConnectorsCreateParams,
} from "../../api/types";
import { toolkitNeedsApiKey } from "../../lib/composio";
import { formatErrorMessage } from "../../lib/errors";
import { COMPOSIO_SETTINGS_PATH } from "../../lib/settings";
import { Button, Field, InlineAlert, Input, LoadingState, Select } from "../ui";

type Step =
  | { kind: "choose" }
  | { kind: "preset"; preset: ConnectorPreset }
  | { kind: "custom" }
  | { kind: "composio_key"; toolkit: ComposioToolkit };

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
  onCreated: (connector: Connector, meta?: { redirectUrl?: string }) => void;
  onCancel: () => void;
}) {
  const { connection } = useApi();
  const composioSupported = hasComposio(connection.server);
  const composioStatus = useComposioStatus();
  const cliStatus = useComposioCliStatus();
  const keySet = composioSupported && Boolean(composioStatus.data?.key.set);
  const cliReady =
    hasComposioCli(connection.server) &&
    cliStatus.data?.phase === "signed_in" &&
    cliStatus.data.calls === "cli";
  const composioReady = keySet || cliReady;
  const [search, setSearch] = useState("");
  const toolkitsQuery = useComposioToolkits(search, composioReady);
  const connectComposio = useConnectComposio();
  const [connectError, setConnectError] = useState<string | null>(null);
  const [connectingSlug, setConnectingSlug] = useState<string | null>(null);
  const [step, setStep] = useState<Step>({ kind: "choose" });

  async function startComposioConnect(toolkit: ComposioToolkit) {
    if (toolkitNeedsApiKey(toolkit)) {
      setStep({ kind: "composio_key", toolkit });
      return;
    }
    setConnectError(null);
    setConnectingSlug(toolkit.slug);
    try {
      const res = await connectComposio.mutateAsync({
        company_id: companyId,
        toolkit: toolkit.slug,
        name: toolkit.name,
      });
      if (res.redirect_url) {
        window.open(res.redirect_url, "_blank", "noopener,noreferrer");
      }
      onCreated(res.connector, res.redirect_url ? { redirectUrl: res.redirect_url } : undefined);
    } catch (err) {
      setConnectError(formatErrorMessage(err, `Could not connect ${toolkit.name}.`));
    } finally {
      setConnectingSlug(null);
    }
  }

  if (step.kind === "choose") {
    const toolkits = toolkitsQuery.data ?? [];
    const shownToolkits = [...toolkits].sort((a, b) => Number(b.featured) - Number(a.featured));

    return (
      <div className="space-y-4">
        {composioSupported ? (
          <div className="space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <h3 className="text-xs font-semibold tracking-wide text-[var(--text-muted)] uppercase">
                Composio apps
              </h3>
              <Link
                to={COMPOSIO_SETTINGS_PATH}
                onClick={onCancel}
                className="inline-flex min-h-11 items-center text-xs text-[var(--text-secondary)] underline underline-offset-2 hover:text-[var(--text)]"
              >
                Composio settings
              </Link>
            </div>
            {connectError ? <InlineAlert>{connectError}</InlineAlert> : null}
            {!composioStatus.data && !cliStatus.data ? (
              <p className="text-xs text-[var(--text-muted)]">Checking Composio…</p>
            ) : !composioReady ? (
              <div className="space-y-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3.5">
                <p className="text-xs text-[var(--text-secondary)]">
                  {hasComposioCli(connection.server)
                    ? "Turn on Composio in Settings and sign in. Or use a project key instead."
                    : "Connect Gmail, Google Calendar, Slack, GitHub, Linear, Notion and other apps through your own Composio project. Save your Composio API key in Settings first."}
                </p>
                <Link
                  to={COMPOSIO_SETTINGS_PATH}
                  onClick={onCancel}
                  className="inline-flex min-h-11 items-center text-xs font-medium text-[var(--accent-text)] underline underline-offset-2"
                >
                  Open Settings → Composio
                </Link>
              </div>
            ) : (
              <div className="space-y-2.5">
                <div className="relative">
                  <Search
                    className="pointer-events-none absolute top-1/2 left-3 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]"
                    aria-hidden="true"
                  />
                  <Input
                    aria-label="Search Composio apps"
                    placeholder="Search Composio apps (Gmail, Slack, Notion…)"
                    value={search}
                    onChange={(event) => setSearch(event.target.value)}
                    className="pl-8"
                  />
                </div>
                {toolkitsQuery.isLoading ? (
                  <LoadingState label="Loading Composio apps…" />
                ) : toolkitsQuery.isError ? (
                  <InlineAlert>
                    {formatErrorMessage(toolkitsQuery.error, "Could not load Composio apps.")}
                  </InlineAlert>
                ) : shownToolkits.length === 0 ? (
                  <p className="text-xs text-[var(--text-muted)]">No matching Composio apps.</p>
                ) : (
                  <ul className="space-y-2" aria-label="Composio apps">
                    {shownToolkits.map((tk) => {
                      const isApiKey = toolkitNeedsApiKey(tk);
                      const pending = connectingSlug === tk.slug && connectComposio.isPending;
                      return (
                        <li
                          key={tk.slug}
                          className="flex flex-col gap-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3 sm:flex-row sm:items-center sm:justify-between"
                        >
                          <div className="min-w-0 space-y-0.5">
                            <p className="text-sm font-semibold text-[var(--text)]">{tk.name}</p>
                            {tk.description ? (
                              <p className="text-xs text-[var(--text-secondary)]">
                                {tk.description}
                              </p>
                            ) : null}
                          </div>
                          <Button
                            size="sm"
                            variant="primary"
                            disabled={connectComposio.isPending}
                            onClick={() => void startComposioConnect(tk)}
                            className="shrink-0"
                          >
                            {isApiKey ? (
                              <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />
                            ) : (
                              <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
                            )}
                            {pending ? "Connecting…" : `Connect ${tk.name}`}
                          </Button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            )}
          </div>
        ) : null}

        {presets.length > 0 ? (
          <div className="space-y-2.5">
            <h3 className="text-xs font-semibold tracking-wide text-[var(--text-muted)] uppercase">
              MCP presets
            </h3>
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
          </div>
        ) : null}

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

  if (step.kind === "composio_key") {
    return (
      <ComposioApiKeyFields
        companyId={companyId}
        toolkit={step.toolkit}
        onBack={() => setStep({ kind: "choose" })}
        onCreated={(connector) => onCreated(connector)}
      />
    );
  }

  return (
    <ConnectorFields
      companyId={companyId}
      preset={step.kind === "preset" ? step.preset : null}
      onBack={() => setStep({ kind: "choose" })}
      onCreated={(connector) => onCreated(connector)}
    />
  );
}

function ComposioApiKeyFields({
  companyId,
  toolkit,
  onBack,
  onCreated,
}: {
  companyId: CompanyId;
  toolkit: ComposioToolkit;
  onBack: () => void;
  onCreated: (connector: Connector) => void;
}) {
  const connect = useConnectComposio();
  const [apiKey, setApiKey] = useState("");
  const [error, setError] = useState<string | null>(null);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    setError(null);
    const trimmed = apiKey.trim();
    if (!trimmed) return;
    try {
      const res = await connect.mutateAsync({
        company_id: companyId,
        toolkit: toolkit.slug,
        name: toolkit.name,
        api_key: trimmed,
      });
      setApiKey("");
      onCreated(res.connector);
    } catch (err) {
      setError(formatErrorMessage(err, `Could not connect ${toolkit.name}.`));
    }
  }

  return (
    <form onSubmit={(event) => void submit(event)} className="space-y-3.5">
      <h3 className="text-sm font-semibold text-[var(--text)]">Connect {toolkit.name}</h3>
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      <Field
        label={`${toolkit.name} API key`}
        htmlFor="composio-toolkit-api-key"
        hint="Typed once. Sent to Composio to connect this app and never stored by zerohead."
      >
        <Input
          id="composio-toolkit-api-key"
          type="password"
          autoComplete="new-password"
          value={apiKey}
          required
          disabled={connect.isPending}
          onChange={(event) => setApiKey(event.target.value)}
        />
      </Field>
      <div className="grid grid-cols-2 gap-2">
        <Button variant="ghost" onClick={onBack} disabled={connect.isPending}>
          Back
        </Button>
        <Button type="submit" variant="primary" disabled={connect.isPending || !apiKey.trim()}>
          {connect.isPending ? "Connecting…" : `Connect ${toolkit.name}`}
        </Button>
      </div>
    </form>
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
