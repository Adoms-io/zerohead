import { HSTS } from "../hosted-app.js";

/**
 * The page's own style and script, as constants. The policy the page is served with names their
 * hashes, computed from these same constants (`devicePageHeaders`), so the page and the policy
 * cannot drift apart. Only the escaped code is filled in, in the body, never in either of them.
 */
export const DEVICE_PAGE_STYLE = `
    :root { color-scheme: light dark; font-family: system-ui, -apple-system, sans-serif; }
    body { margin: 0; padding: 2rem 1rem; display: flex; justify-content: center; }
    main { width: 100%; max-width: 440px; border: 1px solid #8884; border-radius: 12px; padding: 1.5rem; }
    h1 { margin: 0 0 0.5rem; font-size: 1.25rem; }
    p { color: #666; font-size: 0.92rem; line-height: 1.45; }
    label { display: block; font-weight: 600; margin-top: 0.9rem; font-size: 0.9rem; }
    input { width: 100%; box-sizing: border-box; padding: 0.6rem; margin-top: 0.3rem; border: 1px solid #8886; border-radius: 8px; font-size: 1rem; }
    .code-input { font-family: ui-monospace, monospace; letter-spacing: 0.12em; text-transform: uppercase; text-align: center; font-size: 1.2rem; }
    .code-display { font-family: ui-monospace, monospace; letter-spacing: 0.14em; font-size: 1.35rem; font-weight: 700; text-align: center; padding: 0.75rem; border-radius: 8px; background: #8882; margin: 0.75rem 0; }
    .warning { margin-top: 1rem; padding: 0.85rem; border-radius: 8px; border: 1px solid #d97706; background: #f59e0b1a; font-size: 0.9rem; line-height: 1.45; }
    .warning strong { display: block; margin-bottom: 0.25rem; }
    .row { display: flex; gap: 0.75rem; margin-top: 1rem; }
    button { flex: 1; padding: 0.65rem 1rem; border-radius: 8px; border: 1px solid #8886; font-size: 0.95rem; font-weight: 600; cursor: pointer; }
    button.primary { background: #111; color: #fff; border-color: #111; }
    @media (prefers-color-scheme: dark) {
      p { color: #aaa; }
      button.primary { background: #fff; color: #111; border-color: #fff; }
    }
    .box { margin-top: 1rem; padding: 0.85rem; border-radius: 8px; background: #8882; font-size: 0.9rem; }
    .error { color: #c62828; }
    .ok { color: #2e7d32; }
    .hidden { display: none; }
  `;

export const DEVICE_PAGE_SCRIPT = `
    (function () {
      const authSection = document.getElementById("auth-section");
      const verifySection = document.getElementById("verify-section");
      const signedInAs = document.getElementById("signed-in-as");
      const codeInput = document.getElementById("user-code");
      const decisionBox = document.getElementById("decision-box");
      const codePreview = document.getElementById("code-preview");
      const reviewDetails = document.getElementById("review-details");
      const statusBox = document.getElementById("status");

      function showStatus(msg, cls) {
        statusBox.textContent = msg;
        statusBox.className = "box " + (cls || "");
      }

      function syncCodePreview() {
        const code = codeInput.value.trim();
        codePreview.textContent = code;
        if (code) {
          decisionBox.classList.remove("hidden");
        } else {
          decisionBox.classList.add("hidden");
        }
      }

      async function checkSession() {
        const res = await fetch("/api/auth/get-session", { credentials: "same-origin" });
        const data = res.ok ? await res.json() : null;
        if (data && data.user) {
          authSection.classList.add("hidden");
          verifySection.classList.remove("hidden");
          signedInAs.textContent = "Signed in as " + data.user.email;
          syncCodePreview();
        } else {
          verifySection.classList.add("hidden");
          authSection.classList.remove("hidden");
        }
      }

      async function inspectCode(code) {
        const res = await fetch("/api/auth/device/verify", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          credentials: "same-origin",
          body: JSON.stringify({ userCode: code })
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          showStatus(data.error_description || (data.error && data.error.message) || data.error || "Invalid or expired code.", "error");
          return;
        }
        if (data.status !== "pending") {
          decisionBox.classList.add("hidden");
          showStatus("This code has already been " + data.status + ".", "error");
          return;
        }
        codeInput.value = data.user_code || code;
        syncCodePreview();
        const scopePart = data.scope ? " | Scope: " + data.scope : "";
        reviewDetails.textContent = "Client: " + (data.client_id || "zerohead") + scopePart + " | Status: pending";
        statusBox.classList.add("hidden");
      }

      codeInput.addEventListener("input", () => {
        reviewDetails.textContent = "Confirm this exact code appears on your computer before choosing Approve or Deny.";
        syncCodePreview();
      });

      document.getElementById("signin-form").addEventListener("submit", async (e) => {
        e.preventDefault();
        const email = document.getElementById("email").value;
        const password = document.getElementById("password").value;
        const res = await fetch("/api/auth/sign-in/email", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          credentials: "same-origin",
          body: JSON.stringify({ email, password })
        });
        if (!res.ok) {
          showStatus("Sign-in failed. Check your email and password.", "error");
          return;
        }
        statusBox.classList.add("hidden");
        await checkSession();
      });

      document.getElementById("lookup-form").addEventListener("submit", async (e) => {
        e.preventDefault();
        const code = codeInput.value.trim();
        if (code) await inspectCode(code);
      });

      document.getElementById("approve-btn").addEventListener("click", async () => {
        const code = codeInput.value.trim();
        if (!code) {
          showStatus("Enter the code shown on your computer first.", "error");
          return;
        }
        const res = await fetch("/api/auth/device/approve", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          credentials: "same-origin",
          body: JSON.stringify({ userCode: code })
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          showStatus(data.error_description || (data.error && data.error.message) || data.error || "Approval failed.", "error");
          return;
        }
        decisionBox.classList.add("hidden");
        showStatus("Approved. You can return to your computer now.", "ok");
      });

      document.getElementById("deny-btn").addEventListener("click", async () => {
        const code = codeInput.value.trim();
        if (!code) {
          showStatus("Enter the code shown on your computer first.", "error");
          return;
        }
        const res = await fetch("/api/auth/device/deny", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          credentials: "same-origin",
          body: JSON.stringify({ userCode: code })
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          showStatus(data.error_description || (data.error && data.error.message) || data.error || "Denial failed.", "error");
          return;
        }
        decisionBox.classList.add("hidden");
        showStatus("Request denied.", "error");
      });

      checkSession();
    })();
  `;

async function sha256Source(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return `'sha256-${btoa(String.fromCharCode(...new Uint8Array(digest)))}'`;
}

let hashes: Promise<{ style: string; script: string }> | null = null;

/**
 * The headers of the approval page. It lives on the same address as the hosted app, so it gets
 * the same defences: only its own script and style (by hash), no other address but its own for
 * requests, no framing, no forms posted anywhere (its forms are handled by its script).
 */
export async function devicePageHeaders(origin: string): Promise<Record<string, string>> {
  hashes ??= Promise.all([sha256Source(DEVICE_PAGE_STYLE), sha256Source(DEVICE_PAGE_SCRIPT)]).then(
    ([style, script]) => ({ style, script }),
  );
  const { style, script } = await hashes;
  return {
    "Content-Security-Policy": [
      "default-src 'none'",
      `script-src ${script}`,
      `style-src ${style}`,
      "connect-src 'self'",
      "base-uri 'none'",
      "form-action 'none'",
      "frame-ancestors 'none'",
    ].join("; "),
    "X-Frame-Options": "DENY",
    "X-Content-Type-Options": "nosniff",
    "Referrer-Policy": "no-referrer",
    "Cache-Control": "no-store",
    ...(origin.startsWith("https:") ? { "Strict-Transport-Security": HSTS } : {}),
  };
}

function escapeHtml(input: string): string {
  return input
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

/**
 * Minimal browser verification & approval page for RFC 8628 device authorization.
 * Served at GET /device (supports optional ?user_code=...).
 *
 * Security invariants:
 * - Loading this page NEVER mutates server state (never claims or approves a code).
 * - Inspecting code details uses read-only same-origin POST /api/auth/device/verify.
 * - Claim + approve and claim + deny occur only on explicit user button clicks via
 *   same-origin POST /api/auth/device/approve and POST /api/auth/device/deny.
 */
export function renderDeviceApprovalPage(initialUserCode = ""): string {
  const safeCode = escapeHtml(initialUserCode);
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>zerohead Connect — Approve Computer</title>
  <style>${DEVICE_PAGE_STYLE}</style>
</head>
<body>
  <main>
    <h1>zerohead Connect</h1>
    <p>Confirm a computer sign-in request for your zerohead account.</p>

    <div class="warning" role="alert">
      <strong>Check before you approve</strong>
      Confirm that the code below matches the code shown on your computer.
      Approve only a sign-in you started yourself on your own computer; never approve a code someone sent you.
    </div>

    <section id="auth-section" class="hidden">
      <p>Sign in first to review and approve or deny this computer.</p>
      <form id="signin-form">
        <label for="email">Email</label>
        <input id="email" name="email" type="email" required autocomplete="email" />
        <label for="password">Password</label>
        <input id="password" name="password" type="password" required autocomplete="current-password" />
        <div class="row">
          <button type="submit" class="primary">Sign in</button>
        </div>
      </form>
    </section>

    <section id="verify-section" class="hidden">
      <p id="signed-in-as"></p>
      <form id="lookup-form">
        <label for="user-code">Code shown on your computer</label>
        <input id="user-code" class="code-input" name="user_code" value="${safeCode}" placeholder="ABCD1234" required />
        <div class="row">
          <button type="submit">Check code details</button>
        </div>
      </form>

      <div id="decision-box" class="box ${safeCode ? "" : "hidden"}">
        <div id="code-preview" class="code-display">${safeCode}</div>
        <div id="review-details">Confirm this exact code appears on your computer before choosing Approve or Deny.</div>
        <div class="row">
          <button type="button" id="approve-btn" class="primary">Approve</button>
          <button type="button" id="deny-btn">Deny</button>
        </div>
      </div>
    </section>

    <div id="status" class="box hidden" role="status"></div>
  </main>

  <script>${DEVICE_PAGE_SCRIPT}</script>
</body>
</html>`;
}
