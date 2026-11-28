// Narrow workaround for ts-rs generated TasksUpdateParams.ts referencing ProjectId and AgentId
// without importing them (caused by `#[ts(optional, type = "ProjectId | null")]` and
// `#[ts(optional, type = "AgentId | null")]` in crates/core/src/rpc.rs).
// Do not edit web/src/api/generated/ directly; generated-workaround.test.ts verifies that
// no non-generated code relies on these globals and flags this file for deletion once
// Rust's ts-rs export emits the imports.
import type { AgentId as GeneratedAgentId } from "./generated/AgentId";
import type { ProjectId as GeneratedProjectId } from "./generated/ProjectId";

declare global {
  type AgentId = GeneratedAgentId;
  type ProjectId = GeneratedProjectId;
}
