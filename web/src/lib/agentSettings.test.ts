import { describe, expect, it } from "vitest";
import { KIND_SPECS, MODELS, OTHER_CHOICE, splitTicks } from "./agentSettings";

describe("splitTicks", () => {
  it("splits on spaces and commas, as Claude Code and Pi take their lists", () => {
    expect(splitTicks("Bash Edit")).toEqual(["Bash", "Edit"]);
    expect(splitTicks("read,bash, write")).toEqual(["read", "bash", "write"]);
    expect(splitTicks("  ")).toEqual([]);
    expect(splitTicks("")).toEqual([]);
  });

  it("keeps a rule whole: nothing inside parentheses splits", () => {
    expect(splitTicks("Bash(git log *) Read Bash(git:*)")).toEqual(["Bash(git log *)", "Read", "Bash(git:*)"]);
    expect(splitTicks("WebFetch(domain:example.com),Bash(npm run test, lint)")).toEqual([
      "WebFetch(domain:example.com)",
      "Bash(npm run test, lint)",
    ]);
    // A bracket that never closes takes the rest, so nothing typed is thrown away.
    expect(splitTicks("Read Bash(git log")).toEqual(["Read", "Bash(git log"]);
  });

  it("lists a name once", () => {
    expect(splitTicks("Bash Read Bash")).toEqual(["Bash", "Read"]);
  });
});

describe("what the menus offer", () => {
  it("is something the computer accepts: no blank, no repeat, and never the menu's own last item", () => {
    const lists: (readonly string[])[] = Object.values(MODELS);
    for (const spec of Object.values(KIND_SPECS)) {
      for (const field of spec.fields) {
        if (field.input === "choice") lists.push(field.options);
        if (field.input === "ticks") lists.push(field.options.map((option) => option.name));
      }
    }
    for (const list of lists) {
      expect(list.length).toBeGreaterThan(0);
      expect(new Set(list).size).toBe(list.length);
      for (const value of list) {
        expect(value.trim()).toBe(value);
        expect(value).not.toBe("");
        expect(value).not.toBe(OTHER_CHOICE);
        // One line, and nothing a command line would read as a flag (the computer's own checks).
        expect(value).not.toMatch(/^-|\n/);
      }
    }
  });

  it("a number's ladder is whole numbers above 0", () => {
    for (const spec of Object.values(KIND_SPECS)) {
      for (const field of spec.fields) {
        if (field.input !== "choice" || !field.number) continue;
        for (const value of field.options) {
          expect(Number.isInteger(Number(value)) && Number(value) > 0).toBe(true);
        }
      }
    }
  });
});
