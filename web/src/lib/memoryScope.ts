import { createContext, useContext } from "react";
import type { AgentId } from "../api/types";

/**
 * Whose memory the memory screens show: the company's (`/memory`), or the own memory of an agent
 * that works on its own (`/agents/:id/memory`, `plan/14`). The same screens serve both; they read
 * the agent and the base of their links from here.
 */
export interface MemoryScope {
  agentId: AgentId | null;
  /** The agent's name, for the words of its memory; `null` for company memory. */
  agentName: string | null;
  /** Where the memory screens live: "/memory", or "/agents/<id>/memory". */
  base: string;
  /**
   * The agent is archived (`plan/12`): the owner reads its memory, and nothing on these screens
   * writes to it until it is restored.
   */
  readOnly: boolean;
}

export const COMPANY_MEMORY: MemoryScope = {
  agentId: null,
  agentName: null,
  base: "/memory",
  readOnly: false,
};

export const MemoryScopeContext = createContext<MemoryScope>(COMPANY_MEMORY);

export function useMemoryScope(): MemoryScope {
  return useContext(MemoryScopeContext);
}

/** How the memory screens name this memory: "company memory", or "Sol's memory". */
export function memoryName(scope: MemoryScope): string {
  return scope.agentId ? `${scope.agentName ?? "this agent"}'s memory` : "company memory";
}

/** Who reads this memory's pages, for "before … can read it": agents, or its one agent. */
export function memoryReaders(scope: MemoryScope): string {
  return scope.agentId ? (scope.agentName ?? "its agent") : "agents";
}

export function agentMemoryBase(agentId: AgentId): string {
  return `/agents/${encodeURIComponent(agentId)}/memory`;
}

export function agentMemoryScope(
  agentId: AgentId,
  agentName: string | null,
  readOnly = false,
): MemoryScope {
  return { agentId, agentName, base: agentMemoryBase(agentId), readOnly };
}

/** What a read-only memory screen says once, at its top; `null` when the memory can change. */
export function readOnlyNote(scope: MemoryScope): string | null {
  if (!scope.readOnly) return null;
  const name = scope.agentName ?? "This agent";
  return `${name} is archived. Its memory can be read; restore ${name} to change it.`;
}

/** `agent_id` for a `memory.*` call: only for an agent's own memory, never for the company's. */
export function scopeParams(agentId: AgentId | null | undefined): { agent_id?: AgentId } {
  return agentId ? { agent_id: agentId } : {};
}

/**
 * The memory screen a path is, as if it were under "/memory": "/agents/a1/memory/changes" is
 * "/memory/changes". `null` for a path that is no memory screen.
 */
export function memoryScreenPath(pathname: string): string | null {
  if (pathname === "/memory" || pathname.startsWith("/memory/")) return pathname;
  const match = /^\/agents\/[^/]+\/memory(\/.*)?$/.exec(pathname);
  if (!match) return null;
  return `/memory${match[1] ?? ""}`;
}
