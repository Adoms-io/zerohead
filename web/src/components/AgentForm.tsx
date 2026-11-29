import { useMemo, useState } from "react";
import type { FormEvent } from "react";
import type {
  AdapterKind,
  Agent,
  AgentStatus,
  AgentTrust,
  AgentsCreateParams,
  AgentsUpdateParams,
  CompanyId,
  JsonValue,
} from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import {
  ADAPTER_KINDS,
  ADAPTER_LABELS,
  getAdapterConfigRecord,
  getAgentSubtreeIds,
} from "../lib/format";
import { Button, Field, InlineAlert, Input, Select, Textarea } from "./ui";

export interface AgentFormProps {
  companyId: CompanyId;
  agents: Agent[];
  agent?: Agent;
  submitting?: boolean;
  onCreate?: (params: AgentsCreateParams) => Promise<void> | void;
  onUpdate?: (params: AgentsUpdateParams) => Promise<void> | void;
  onCancel?: () => void;
}

export function AgentForm({
  companyId,
  agents,
  agent,
  submitting = false,
  onCreate,
  onUpdate,
  onCancel,
}: AgentFormProps) {
  const existingConfig = getAdapterConfigRecord(agent?.adapter_config);

  const [name, setName] = useState(agent?.name ?? "");
  const [title, setTitle] = useState(agent?.title ?? "");
  const [reportsTo, setReportsTo] = useState<string>(agent?.reports_to ?? "");
  const [adapter, setAdapter] = useState<AdapterKind>(
    agent?.adapter ?? "claude_code",
  );
  const [model, setModel] = useState<string>(
    typeof existingConfig.model === "string" ? existingConfig.model : "",
  );
  const [command, setCommand] = useState<string>(
    typeof existingConfig.command === "string" ? existingConfig.command : "",
  );
  const [instructions, setInstructions] = useState(agent?.instructions ?? "");
  const [heartbeatSeconds, setHeartbeatSeconds] = useState<string>(
    agent?.heartbeat_interval_s != null ? String(agent.heartbeat_interval_s) : "",
  );
  const [status, setStatus] = useState<AgentStatus>(agent?.status ?? "active");
  const [trust, setTrust] = useState<AgentTrust>(agent?.trust ?? "trusted");
  const [error, setError] = useState<string | null>(null);

  const bossOptions = useMemo(() => {
    if (!agent) return agents;
    const forbidden = getAgentSubtreeIds(agents, agent.id);
    return agents.filter((other) => !forbidden.has(other.id));
  }, [agents, agent]);

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmedName = name.trim();
    const trimmedTitle = title.trim();
    if (!trimmedName) {
      setError("Name is required.");
      return;
    }
    if (!trimmedTitle) {
      setError("Title is required.");
      return;
    }

    let parsedHeartbeat: number | null = null;
    if (heartbeatSeconds.trim() !== "") {
      const parsed = Number(heartbeatSeconds.trim());
      if (!Number.isInteger(parsed) || parsed <= 0) {
        setError("Heartbeat interval must be a positive whole number of seconds.");
        return;
      }
      parsedHeartbeat = parsed;
    }

    // Preserve any extra keys in existing adapter_config while updating model/command
    const nextConfig: Record<string, JsonValue> = {};
    for (const [k, v] of Object.entries(existingConfig)) {
      if (k !== "model" && k !== "command") {
        nextConfig[k] = v as JsonValue;
      }
    }
    if (model.trim()) nextConfig.model = model.trim();
    if (command.trim()) nextConfig.command = command.trim();

    setError(null);
    try {
      if (agent && onUpdate) {
        await onUpdate({
          company_id: companyId,
          agent_id: agent.id,
          name: trimmedName,
          title: trimmedTitle,
          reports_to: reportsTo || null,
          adapter,
          adapter_config: nextConfig,
          status,
          trust,
          heartbeat_interval_s: parsedHeartbeat,
          instructions,
        });
      } else if (onCreate) {
        await onCreate({
          company_id: companyId,
          name: trimmedName,
          title: trimmedTitle,
          ...(reportsTo ? { reports_to: reportsTo } : {}),
          adapter,
          adapter_config: nextConfig,
          trust,
          ...(parsedHeartbeat != null
            ? { heartbeat_interval_s: parsedHeartbeat }
            : {}),
          instructions,
        });
      }
    } catch (err) {
      setError(formatErrorMessage(err, "Could not save agent."));
    }
  }

  return (
    <form onSubmit={handleSubmit} className="space-y-4">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field label="Name" htmlFor="agent-name">
          <Input
            id="agent-name"
            placeholder="Ada"
            value={name}
            onChange={(e) => setName(e.target.value)}
            disabled={submitting}
            autoFocus
          />
        </Field>

        <Field label="Title" htmlFor="agent-title">
          <Input
            id="agent-title"
            placeholder="Staff Engineer"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            disabled={submitting}
          />
        </Field>
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field label="Reports to" htmlFor="agent-reports-to">
          <Select
            id="agent-reports-to"
            value={reportsTo}
            onChange={(e) => setReportsTo(e.target.value)}
            disabled={submitting}
          >
            <option value="">Top of org (no manager)</option>
            {bossOptions.map((boss) => (
              <option key={boss.id} value={boss.id}>
                {boss.name} — {boss.title}
              </option>
            ))}
          </Select>
        </Field>

        <Field label="Adapter" htmlFor="agent-adapter">
          <Select
            id="agent-adapter"
            value={adapter}
            onChange={(e) => setAdapter(e.target.value as AdapterKind)}
            disabled={submitting}
          >
            {ADAPTER_KINDS.map((kind) => (
              <option key={kind} value={kind}>
                {ADAPTER_LABELS[kind]}
              </option>
            ))}
          </Select>
        </Field>
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field
          label="Model"
          htmlFor="agent-model"
          hint="Optional adapter model override."
        >
          <Input
            id="agent-model"
            placeholder="sonnet"
            value={model}
            onChange={(e) => setModel(e.target.value)}
            disabled={submitting}
          />
        </Field>

        <Field
          label="Command override"
          htmlFor="agent-command"
          hint="Optional path or binary name for the adapter."
        >
          <Input
            id="agent-command"
            placeholder="claude"
            className="font-mono"
            value={command}
            onChange={(e) => setCommand(e.target.value)}
            disabled={submitting}
          />
        </Field>
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Field
          label="Memory trust"
          htmlFor="agent-trust"
          hint={
            trust === "trusted"
              ? "Trusted: writes to memory directly."
              : "Low: its changes wait for your approval."
          }
        >
          <Select
            id="agent-trust"
            value={trust}
            onChange={(e) => setTrust(e.target.value as AgentTrust)}
            disabled={submitting}
          >
            <option value="trusted">Trusted — writes to memory directly</option>
            <option value="low">Low — its changes wait for your approval</option>
          </Select>
        </Field>

        <Field
          label="Heartbeat interval (seconds)"
          htmlFor="agent-heartbeat"
          hint="Leave blank to run only when woken by a task or comment."
        >
          <Input
            id="agent-heartbeat"
            type="number"
            min={1}
            step={1}
            placeholder="Only when woken"
            value={heartbeatSeconds}
            onChange={(e) => setHeartbeatSeconds(e.target.value)}
            disabled={submitting}
          />
        </Field>

        {agent ? (
          <Field label="Status" htmlFor="agent-status">
            <Select
              id="agent-status"
              value={status}
              onChange={(e) => setStatus(e.target.value as AgentStatus)}
              disabled={submitting}
            >
              <option value="active">Active</option>
              <option value="paused">Paused</option>
            </Select>
          </Field>
        ) : null}
      </div>

      <Field
        label="Instructions"
        htmlFor="agent-instructions"
        hint="Appended to the agent's prompt on every run."
      >
        <Textarea
          id="agent-instructions"
          rows={4}
          placeholder="Focus on clean, tested changes and leave concise progress comments."
          value={instructions}
          onChange={(e) => setInstructions(e.target.value)}
          disabled={submitting}
        />
      </Field>

      {error ? <InlineAlert>{error}</InlineAlert> : null}

      <div className="flex justify-end gap-2 pt-2">
        {onCancel ? (
          <Button variant="ghost" onClick={onCancel} disabled={submitting}>
            Cancel
          </Button>
        ) : null}
        <Button type="submit" variant="primary" disabled={submitting}>
          {submitting
            ? "Saving…"
            : agent
              ? "Save changes"
              : "Create agent"}
        </Button>
      </div>
    </form>
  );
}
