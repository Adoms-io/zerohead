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
export function AgentFace({
  name,
  ring = null,
  small = false,
}: {
  name: string;
  ring?: FaceRing;
  /** 22 px, for a line of text (the task's header). */
  small?: boolean;
}) {
  return (
    <span className={small ? "face face-sm" : "face"} data-ring={ring ?? undefined} aria-hidden="true">
      {agentInitial(name)}
    </span>
  );
}
