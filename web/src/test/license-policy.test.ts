import { describe, expect, it } from "vitest";

interface FsLike {
  existsSync: (p: string) => boolean;
  readdirSync: (
    dir: string,
    opts: { withFileTypes: true },
  ) => Array<{ name: string; isDirectory: () => boolean; isSymbolicLink: () => boolean }>;
  readFileSync: (file: string, encoding: string) => string;
  realpathSync: (p: string) => string;
}

interface PathLike {
  join: (...parts: string[]) => string;
  dirname: (p: string) => string;
  resolve: (...parts: string[]) => string;
}

interface PkgJson {
  name?: string;
  license?: string | { type?: string };
  licenses?: Array<{ type?: string }>;
  dependencies?: Record<string, string>;
}

const STRICT_PERMISSIVE = new Set([
  "MIT",
  "MIT-0",
  "ISC",
  "0BSD",
  "BSD-2-Clause",
  "BSD-3-Clause",
  "Apache-2.0",
  "BlueOak-1.0.0",
  "CC0-1.0",
  "(MIT OR CC0-1.0)",
  "(MIT OR Apache-2.0)",
  "MIT OR Apache-2.0",
]);

/**
 * Only unavoidable dev/build-only transitive packages required by Tailwind CSS v4,
 * Vite, and Workbox are permitted outside STRICT_PERMISSIVE, and NEVER in production
 * runtime dependencies.
 */
const DEV_ONLY_NON_PERMISSIVE_ALLOWLIST: Record<string, string> = {
  lightningcss: "MPL-2.0",
  "caniuse-lite": "CC-BY-4.0",
};

function isAllowlistedDevPackage(name: string, license: string): boolean {
  if (DEV_ONLY_NON_PERMISSIVE_ALLOWLIST[name] === license) {
    return true;
  }
  if (name.startsWith("lightningcss-") && license === "MPL-2.0") {
    return true;
  }
  return false;
}

function readLicense(pkg: PkgJson): string {
  if (typeof pkg.license === "string") return pkg.license.trim();
  if (pkg.license && typeof pkg.license === "object" && pkg.license.type) {
    return pkg.license.type.trim();
  }
  if (Array.isArray(pkg.licenses) && pkg.licenses.length > 0) {
    return pkg.licenses
      .map((l) => l.type ?? "")
      .filter(Boolean)
      .join(" OR ");
  }
  return "UNKNOWN";
}

function resolveDepDir(
  fs: FsLike,
  path: PathLike,
  fromDir: string,
  depName: string,
): string | null {
  let current = fromDir;
  for (let i = 0; i < 20; i += 1) {
    const candidate = path.join(current, "node_modules", depName, "package.json");
    if (fs.existsSync(candidate)) {
      return path.dirname(fs.realpathSync(candidate));
    }
    const parent = path.dirname(current);
    if (parent === current) break;
    current = parent;
  }
  return null;
}

// These tests read every package in node_modules. On a busy machine or a slow CI runner that
// takes longer than the default five seconds.
const LICENSE_SCAN_TIMEOUT_MS = 60_000;

describe("Dependency license policy (M12 guardrail)", () => {
  it("keeps the entire production dependency tree strictly permissive (MIT/ISC/0BSD/BSD/Apache-2.0)", async () => {
    const fs = (await import(/* @vite-ignore */ `node:${"fs"}`)) as FsLike;
    const path = (await import(/* @vite-ignore */ `node:${"path"}`)) as PathLike;

    const rootDir = path.resolve(".");
    const rootPkg = JSON.parse(
      fs.readFileSync(path.join(rootDir, "package.json"), "utf8"),
    ) as PkgJson;

    const visitedDirs = new Set<string>();
    const prodPackages: Array<{ name: string; license: string }> = [];
    const queue: Array<{ fromDir: string; depName: string }> = Object.keys(
      rootPkg.dependencies ?? {},
    ).map((depName) => ({ fromDir: rootDir, depName }));

    while (queue.length > 0) {
      const { fromDir, depName } = queue.shift()!;
      const resolvedDir = resolveDepDir(fs, path, fromDir, depName);
      expect(
        resolvedDir,
        `Could not resolve production dependency ${depName} from ${fromDir}`,
      ).not.toBeNull();
      if (!resolvedDir || visitedDirs.has(resolvedDir)) continue;
      visitedDirs.add(resolvedDir);

      const pkg = JSON.parse(
        fs.readFileSync(path.join(resolvedDir, "package.json"), "utf8"),
      ) as PkgJson;
      const name = pkg.name ?? depName;
      const license = readLicense(pkg);
      prodPackages.push({ name, license });

      for (const childDep of Object.keys(pkg.dependencies ?? {})) {
        queue.push({ fromDir: resolvedDir, depName: childDep });
      }
    }

    expect(prodPackages.length).toBeGreaterThan(0);

    const violations = prodPackages.filter(
      (pkg) => !STRICT_PERMISSIVE.has(pkg.license),
    );
    expect(violations).toEqual([]);

    // Confirm neither lightningcss nor caniuse-lite enters production dependencies
    const prodNames = new Set(prodPackages.map((p) => p.name));
    expect(prodNames.has("lightningcss")).toBe(false);
    expect(prodNames.has("caniuse-lite")).toBe(false);
  }, LICENSE_SCAN_TIMEOUT_MS);

  it("bounds non-permissive dev-only transitive packages strictly to the documented toolchain allowlist", async () => {
    const fs = (await import(/* @vite-ignore */ `node:${"fs"}`)) as FsLike;
    const path = (await import(/* @vite-ignore */ `node:${"path"}`)) as PathLike;

    const pnpmStore = path.resolve("node_modules/.pnpm");
    expect(fs.existsSync(pnpmStore)).toBe(true);

    const unexpected: Array<{ name: string; license: string }> = [];

    for (const storeEntry of fs.readdirSync(pnpmStore, { withFileTypes: true })) {
      if (!storeEntry.isDirectory() || storeEntry.name === "node_modules") continue;
      const nmDir = path.join(pnpmStore, storeEntry.name, "node_modules");
      if (!fs.existsSync(nmDir)) continue;

      for (const pkgEntry of fs.readdirSync(nmDir, { withFileTypes: true })) {
        if (!pkgEntry.isDirectory()) continue;
        const pkgDirs: string[] = [];
        if (pkgEntry.name.startsWith("@")) {
          const scopeDir = path.join(nmDir, pkgEntry.name);
          for (const scoped of fs.readdirSync(scopeDir, { withFileTypes: true })) {
            if (scoped.isDirectory()) {
              pkgDirs.push(path.join(scopeDir, scoped.name));
            }
          }
        } else {
          pkgDirs.push(path.join(nmDir, pkgEntry.name));
        }

        for (const dir of pkgDirs) {
          const pkgJsonPath = path.join(dir, "package.json");
          if (!fs.existsSync(pkgJsonPath)) continue;
          const pkg = JSON.parse(
            fs.readFileSync(pkgJsonPath, "utf8"),
          ) as PkgJson;
          const name = pkg.name ?? path.dirname(pkgJsonPath);
          const license = readLicense(pkg);
          if (
            !STRICT_PERMISSIVE.has(license) &&
            !isAllowlistedDevPackage(name, license)
          ) {
            unexpected.push({ name, license });
          }
        }
      }
    }

    expect(unexpected).toEqual([]);
  }, LICENSE_SCAN_TIMEOUT_MS);
});
