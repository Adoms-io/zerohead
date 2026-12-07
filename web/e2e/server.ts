import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
export const WEB_DIR = path.resolve(__dirname, "..");
export const REPO_ROOT = path.resolve(WEB_DIR, "..");
export const WEB_DIST_DIR = path.join(WEB_DIR, "dist");

const EXE_SUFFIX = process.platform === "win32" ? ".exe" : "";
export const ZEROHEAD_BIN = path.join(
  REPO_ROOT,
  "target",
  "debug",
  `zerohead${EXE_SUFFIX}`,
);
export const FAKE_AGENT_BIN = path.join(
  REPO_ROOT,
  "target",
  "debug",
  `zerohead-fake-agent${EXE_SUFFIX}`,
);

export function ensureBinariesBuilt(): void {
  if (!fs.existsSync(WEB_DIST_DIR) || !fs.existsSync(path.join(WEB_DIST_DIR, "index.html"))) {
    throw new Error(
      `Missing built web app at ${WEB_DIST_DIR}. Run "pnpm build" before "pnpm e2e".`,
    );
  }
  if (!fs.existsSync(ZEROHEAD_BIN) || !fs.existsSync(FAKE_AGENT_BIN)) {
    execFileSync(
      "cargo",
      ["build", "-p", "zerohead", "-p", "zerohead-fake-agent"],
      {
        cwd: REPO_ROOT,
        stdio: "inherit",
        env: { ...process.env, CARGO_BUILD_JOBS: "4" },
      },
    );
  }
}

export interface RunningServer {
  baseUrl: string;
  pairingCode: string;
  homeDir: string;
  /** The user's home folder as the agents the server starts see it (`HOME`, `USERPROFILE`). */
  userHomeDir: string;
  projectDir: string;
  webDir: string;
  stop: () => Promise<void>;
  cleanup: () => void;
}

/** The five agent tools; the same names `zerohead harness` takes. */
export const HARNESS_NAMES = ["claude_code", "codex", "cursor", "opencode", "pi"] as const;

export interface StartServerOptions {
  /**
   * Connect the five agent tools to the stand-in program first, with `zerohead harness connect`
   * as the owner would (default). Off for a test that connects them itself.
   */
  connectHarnesses?: boolean;
  fakeScenario?: string;
  /** Extra environment for the server (and so for the fake agents it starts). */
  env?: Record<string, string>;
  /** The program to serve with, a copy of the build somewhere of the test's own (default: the build). */
  program?: string;
}

/**
 * A `PATH` of its own for the server: a folder with only the few programs it needs (`git` for
 * company memory, a shell). The real agent tools on the machine are never on it, so nothing here
 * can find or run one.
 */
function isolatedPath(tempRoot: string): string {
  const bin = path.join(tempRoot, "bin");
  fs.mkdirSync(bin, { recursive: true });
  for (const program of ["git", "sh", "bash", "env"]) {
    for (const folder of (process.env.PATH ?? "").split(path.delimiter)) {
      const found = path.join(folder, program);
      if (folder && fs.existsSync(found)) {
        fs.symlinkSync(found, path.join(bin, program));
        break;
      }
    }
  }
  return bin;
}

export async function startZeroheadServer(
  options: StartServerOptions = {},
): Promise<RunningServer> {
  ensureBinariesBuilt();

  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "zerohead-web-e2e-"));
  const homeDir = path.join(tempRoot, "home");
  // The agents the server starts get a home folder of their own, never the real one: the Cursor
  // adapter adds an entry to `.cursor/mcp.json` there.
  const userHomeDir = path.join(tempRoot, "user-home");
  const projectDir = path.join(tempRoot, "repo");
  const webDir = path.join(tempRoot, "web");
  fs.mkdirSync(homeDir, { recursive: true });
  fs.mkdirSync(userHomeDir, { recursive: true });
  fs.mkdirSync(projectDir, { recursive: true });
  fs.cpSync(WEB_DIST_DIR, webDir, { recursive: true });
  const isolated = isolatedPath(tempRoot);

  // The shared build may be one with the updater: its daily check goes to the real site 10
  // minutes after start, and a leaked server must never get that far. Mode off never asks by
  // itself. A build from source has no updater and says so; that is fine. A test that gives its
  // own `program` (`updates.spec.ts`) has a stand-in site of its own.
  if (!options.program) {
    try {
      execFileSync(ZEROHEAD_BIN, ["--home", homeDir, "update", "--mode", "off"], {
        env: { ...process.env, HOME: userHomeDir, USERPROFILE: userHomeDir, PATH: isolated },
        stdio: "pipe",
      });
    } catch {
      // Built from source: nothing asks by itself either.
    }
  }

  const child: ChildProcess = spawn(
    options.program ?? ZEROHEAD_BIN,
    [
      "--home",
      homeDir,
      "--bind",
      "127.0.0.1",
      "--port",
      "0",
      "serve",
      "--tick-ms",
      "100",
      "--web-dir",
      webDir,
    ],
    {
      cwd: REPO_ROOT,
      env: {
        ...process.env,
        HOME: userHomeDir,
        USERPROFILE: userHomeDir,
        PATH: isolated,
        ...options.env,
        ZEROHEAD_FAKE_SCENARIO: options.fakeScenario ?? "complete_task",
      },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );

  let stopped = false;
  let cleaned = false;

  const stop = async (): Promise<void> => {
    if (stopped) return;
    stopped = true;
    if (child.exitCode !== null || child.signalCode !== null) return;
    await new Promise<void>((resolve) => {
      const killTimer = setTimeout(() => {
        try {
          child.kill("SIGKILL");
        } catch {
          // ignore
        }
        resolve();
      }, 5_000);
      child.once("exit", () => {
        clearTimeout(killTimer);
        resolve();
      });
      try {
        child.kill("SIGTERM");
      } catch {
        clearTimeout(killTimer);
        resolve();
      }
    });
  };

  const cleanup = (): void => {
    if (cleaned) return;
    cleaned = true;
    try {
      fs.rmSync(tempRoot, { recursive: true, force: true });
    } catch {
      // ignore cleanup errors
    }
  };

  try {
    const { baseUrl, pairingCode } = await new Promise<{
      baseUrl: string;
      pairingCode: string;
    }>((resolve, reject) => {
      let stdoutBuf = "";
      let stderrBuf = "";
      let foundUrl: string | null = null;
      let foundCode: string | null = null;

      const timer = setTimeout(() => {
        reject(
          new Error(
            `Timed out waiting for zerohead server to start.\nSTDOUT:\n${stdoutBuf}\nSTDERR:\n${stderrBuf}`,
          ),
        );
      }, 20_000);

      const maybeResolve = () => {
        if (foundUrl && foundCode) {
          clearTimeout(timer);
          resolve({ baseUrl: foundUrl, pairingCode: foundCode });
        }
      };

      child.stdout?.on("data", (chunk: Buffer) => {
        stdoutBuf += chunk.toString("utf8");
        if (!foundUrl) {
          const urlMatch = stdoutBuf.match(
            /zerohead is listening on (http:\/\/[^\s]+)/,
          );
          if (urlMatch?.[1]) {
            foundUrl = urlMatch[1];
          }
        }
        if (!foundCode) {
          const codeMatch = stdoutBuf.match(/Pairing code:\s*([A-Z0-9-]+)/);
          if (codeMatch?.[1]) {
            foundCode = codeMatch[1];
          }
        }
        maybeResolve();
      });

      child.stderr?.on("data", (chunk: Buffer) => {
        stderrBuf += chunk.toString("utf8");
      });

      child.once("exit", (code, signal) => {
        if (!foundUrl || !foundCode) {
          clearTimeout(timer);
          reject(
            new Error(
              `zerohead exited early (code=${code}, signal=${signal}).\nSTDOUT:\n${stdoutBuf}\nSTDERR:\n${stderrBuf}`,
            ),
          );
        }
      });
    });

    // Wait until /api/health returns 200
    const healthRes = await fetch(`${baseUrl}/api/health`);
    if (!healthRes.ok) {
      throw new Error(`Health check failed with ${healthRes.status}`);
    }

    if (options.connectHarnesses !== false) {
      for (const name of HARNESS_NAMES) {
        execFileSync(
          ZEROHEAD_BIN,
          ["--home", homeDir, "harness", "connect", name, "--path", FAKE_AGENT_BIN],
          {
            env: { ...process.env, HOME: userHomeDir, USERPROFILE: userHomeDir, PATH: isolated },
            stdio: "pipe",
          },
        );
      }
    }

    return { baseUrl, pairingCode, homeDir, userHomeDir, projectDir, webDir, stop, cleanup };
  } catch (err) {
    await stop();
    cleanup();
    throw err;
  }
}
