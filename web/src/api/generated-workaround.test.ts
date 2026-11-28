import { describe, expect, it } from "vitest";
import type { AgentId, ProjectId, TasksUpdateParams } from "./types";

interface FsLike {
  readdirSync: (
    dir: string,
    opts: { withFileTypes: true },
  ) => Array<{ name: string; isDirectory: () => boolean }>;
  readFileSync: (file: string, encoding: string) => string;
}

interface PathLike {
  join: (...parts: string[]) => string;
}

async function listNonGeneratedSourceFiles(): Promise<string[]> {
  const fs = (await import(/* @vite-ignore */ `node:${"fs"}`)) as FsLike;
  const path = (await import(/* @vite-ignore */ `node:${"path"}`)) as PathLike;
  const files: string[] = [];

  function walk(dir: string): void {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        if (entry.name === "generated") continue;
        walk(full);
      } else if (
        (entry.name.endsWith(".ts") || entry.name.endsWith(".tsx")) &&
        entry.name !== "generated-globals.d.ts" &&
        entry.name !== "generated-workaround.test.ts"
      ) {
        files.push(full);
      }
    }
  }

  walk("src");
  return files;
}

describe("generated-globals.d.ts workaround guardrail (M13)", () => {
  it("declares only the missing ts-rs imports for TasksUpdateParams and alerts when obsolete", async () => {
    const fs = (await import(/* @vite-ignore */ `node:${"fs"}`)) as FsLike;
    const globalsFile = fs.readFileSync("src/api/generated-globals.d.ts", "utf8");
    const generatedTasksUpdate = fs.readFileSync(
      "src/api/generated/TasksUpdateParams.ts",
      "utf8",
    );

    // Ensure generated-globals.d.ts stays minimal (only AgentId and ProjectId)
    const declaredTypes = Array.from(
      globalsFile.matchAll(/^\s*type\s+(\w+)\s*=/gm),
      (m) => m[1],
    ).sort();
    expect(declaredTypes).toEqual(["AgentId", "ProjectId"]);

    // Verify TasksUpdateParams.ts still omits those imports (if Rust ts-rs is fixed later,
    // this assertion alerts us to delete src/api/generated-globals.d.ts).
    const importsAgentId = /import\s+type\s+\{\s*AgentId\s*\}/.test(
      generatedTasksUpdate,
    );
    const importsProjectId = /import\s+type\s+\{\s*ProjectId\s*\}/.test(
      generatedTasksUpdate,
    );
    expect(
      importsAgentId && importsProjectId,
      "TasksUpdateParams.ts now imports AgentId and ProjectId — delete src/api/generated-globals.d.ts!",
    ).toBe(false);

    // Compile-time check that TasksUpdateParams accepts nullable AgentId and ProjectId
    const samplePatch: TasksUpdateParams = {
      company_id: "comp-1",
      task_id: "task-1",
      project_id: "proj-1" satisfies ProjectId,
      assignee_agent_id: "agent-1" satisfies AgentId,
    };
    expect(samplePatch.project_id).toBe("proj-1");
  });

  it("ensures no non-generated web/src file relies on ambient AgentId/ProjectId globals or no-op ID casts", async () => {
    const fs = (await import(/* @vite-ignore */ `node:${"fs"}`)) as FsLike;
    const files = await listNonGeneratedSourceFiles();
    const implicitGlobalUsers: string[] = [];
    const noopCasts: string[] = [];

    for (const file of files) {
      const content = fs.readFileSync(file, "utf8");

      if (/\bas\s+(?:AgentId|ProjectId|TaskId)\b/.test(content)) {
        noopCasts.push(file);
      }

      for (const idName of ["AgentId", "ProjectId"] as const) {
        if (!new RegExp(`\\b${idName}\\b`).test(content)) continue;
        const hasExplicitImportOrExport = new RegExp(
          `(?:import|export)\\s+(?:type\\s+)?\\{[^}]*\\b${idName}\\b[^}]*\\}`,
          "s",
        ).test(content);
        if (!hasExplicitImportOrExport) {
          implicitGlobalUsers.push(`${file} (${idName})`);
        }
      }
    }

    expect(implicitGlobalUsers).toEqual([]);
    expect(noopCasts).toEqual([]);
  });
});
