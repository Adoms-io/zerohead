import { describe, expect, it } from "vitest";
import generated from "./generated/Methods.ts?raw";
import { MUTATING_METHODS, READING_METHODS } from "./methodKinds";

// The generated list of every method the server has, read as text: it is a type, so it cannot be
// listed at run time.
const ALL = [...generated.matchAll(/"([a-z_]+(?:\.[a-z_]+)+)": MethodDef/g)].map((m) => m[1]!);

describe("what each method of the protocol does", () => {
  it("finds the generated list", () => {
    expect(ALL.length).toBeGreaterThan(60);
    expect(ALL).toContain("connectors.set_credential");
  });

  it("classifies every method as changing or as reading, so a new one fails here until it is decided", () => {
    const undecided = ALL.filter((name) => !MUTATING_METHODS.has(name) && !READING_METHODS.has(name));
    expect(undecided, `decide these in api/methodKinds.ts: ${undecided.join(", ")}`).toEqual([]);
  });

  it("never lists a method as both, or a method that does not exist", () => {
    for (const name of MUTATING_METHODS) expect(READING_METHODS.has(name), name).toBe(false);
    for (const name of [...MUTATING_METHODS, ...READING_METHODS]) expect(ALL, name).toContain(name);
  });

  it("lists the connector methods that change something", () => {
    for (const name of ["create", "update", "set_credential", "delete", "set_tool_approval", "grant", "revoke"]) {
      expect(MUTATING_METHODS.has(`connectors.${name}`), name).toBe(true);
    }
    for (const name of ["presets", "list", "grants", "calls"]) expect(READING_METHODS.has(`connectors.${name}`), name).toBe(true);
  });
});

it.each([
  "personal_skills.list",
  "personal_skills.get",
  "personal_skills.scan",
  "personal_skills.sources.list",
  "harness.commands",
  "slash.catalog",
  "voice.status",
  "people.resolve",
])("classifies %s as reading", (method) => {
  expect(READING_METHODS.has(method)).toBe(true);
});

it.each([
  "personal_skills.save",
  "personal_skills.delete",
  "personal_skills.undo",
  "personal_skills.import",
  "personal_skills.sources.add",
  "personal_skills.sources.remove",
  "personal_skills.sources.sync",
  "slash.execute",
  "voice.configure",
  "voice.test",
  "capture.audio_start",
  "capture.audio_chunk",
  "capture.audio_finish",
  "capture.audio_abort",
  "capture.create",
])("classifies %s as mutating", (method) => {
  expect(MUTATING_METHODS.has(method)).toBe(true);
});
