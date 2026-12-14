import { describe, expect, it } from "vitest";
import {
  joinChildPath,
  looksAbsolutePath,
  pathBasename,
  pathParent,
  splitBreadcrumbs,
} from "./paths";

describe("paths helpers", () => {
  it("recognizes POSIX, Windows drive, and UNC absolute paths", () => {
    expect(looksAbsolutePath("/")).toBe(true);
    expect(looksAbsolutePath("/home/jawad/code")).toBe(true);
    expect(looksAbsolutePath("C:\\Users\\jawad")).toBe(true);
    expect(looksAbsolutePath("D:/repos/app")).toBe(true);
    expect(looksAbsolutePath("\\\\server\\share\\repo")).toBe(true);
    expect(looksAbsolutePath("relative/path")).toBe(false);
    expect(looksAbsolutePath("  ")).toBe(false);
  });

  it("extracts basenames and returns empty string for roots", () => {
    expect(pathBasename("/")).toBe("");
    expect(pathBasename("///")).toBe("");
    expect(pathBasename("/home/jawad/code/")).toBe("code");
    expect(pathBasename("C:\\")).toBe("");
    expect(pathBasename("C:\\Users\\jawad\\code\\")).toBe("code");
    expect(pathBasename("\\\\server\\share")).toBe("");
    expect(pathBasename("\\\\server\\share\\repo")).toBe("repo");
  });

  it("computes parents cleanly across POSIX, Windows drive, and UNC paths", () => {
    expect(pathParent("/")).toBeNull();
    expect(pathParent("/home")).toBe("/");
    expect(pathParent("/home/jawad/code/")).toBe("/home/jawad");
    expect(pathParent("C:\\")).toBeNull();
    expect(pathParent("C:\\Users")).toBe("C:\\");
    expect(pathParent("C:\\Users\\jawad\\code")).toBe("C:\\Users\\jawad");
    expect(pathParent("\\\\server\\share")).toBeNull();
    expect(pathParent("\\\\server\\share\\repo")).toBe("\\\\server\\share");
    expect(pathParent("\\\\server\\share\\repo\\sub")).toBe("\\\\server\\share\\repo");
  });

  it("splits breadcrumbs on POSIX, Windows drive, and UNC paths", () => {
    expect(splitBreadcrumbs("/")).toEqual([{ label: "/", path: "/" }]);
    expect(splitBreadcrumbs("/home/jawad/code")).toEqual([
      { label: "/", path: "/" },
      { label: "home", path: "/home" },
      { label: "jawad", path: "/home/jawad" },
      { label: "code", path: "/home/jawad/code" },
    ]);
    expect(splitBreadcrumbs("C:\\")).toEqual([{ label: "C:\\", path: "C:\\" }]);
    expect(splitBreadcrumbs("C:\\Users\\jawad\\code")).toEqual([
      { label: "C:\\", path: "C:\\" },
      { label: "Users", path: "C:\\Users" },
      { label: "jawad", path: "C:\\Users\\jawad" },
      { label: "code", path: "C:\\Users\\jawad\\code" },
    ]);
    expect(splitBreadcrumbs("\\\\server\\share\\repo")).toEqual([
      { label: "\\\\server\\share", path: "\\\\server\\share" },
      { label: "repo", path: "\\\\server\\share\\repo" },
    ]);
  });

  it("joins child paths using the base path style", () => {
    expect(joinChildPath("/tmp/app", ".agents/skills")).toBe("/tmp/app/.agents/skills");
    expect(joinChildPath("/", "srv")).toBe("/srv");
    expect(joinChildPath("C:\\dev\\app\\", ".agents\\skills")).toBe("C:\\dev\\app\\.agents\\skills");
    expect(joinChildPath(joinChildPath("C:/dev/app", ".agents"), "skills")).toBe(
      "C:/dev/app/.agents/skills",
    );
  });
});
