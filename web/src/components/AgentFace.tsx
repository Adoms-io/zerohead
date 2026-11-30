import type { FaceRing } from "../lib/agentsState";

export function agentInitial(name: string): string {
  const first = Array.from(name.trim())[0];
  return first ? first.toUpperCase() : "?";
}

/**
 * An agent's face: a circle with its initial. A water ring that pulses while it runs, an amber
 * ring while it waits on the owner or is held by a budget. The state is always said in words
 * next to it, so the face itself is hidden from screen readers.
 */
export function AgentFace({ name, ring = null }: { name: string; ring?: FaceRing }) {
  return (
    <span className="face" data-ring={ring ?? undefined} aria-hidden="true">
      {agentInitial(name)}
    </span>
  );
}
