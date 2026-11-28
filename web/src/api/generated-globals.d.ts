// Workaround for ts-rs generated TasksUpdateParams.ts referencing ProjectId and AgentId
// without importing them (see report under "Server issues").
// Do not edit web/src/api/generated/ directly.
import type { AgentId as GeneratedAgentId } from "./generated/AgentId";
import type { ProjectId as GeneratedProjectId } from "./generated/ProjectId";

declare global {
  type AgentId = GeneratedAgentId;
  type ProjectId = GeneratedProjectId;
}
