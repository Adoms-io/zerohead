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
 */
export function renderDeviceApprovalPage(initialUserCode = ""): string {
  const safeCode = escapeHtml(initialUserCode);
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>zerohead Connect — Approve Computer</title>
  <style>
    :root { color-scheme: light dark; font-family: system-ui, -apple-system, sans-serif; }
    body { margin: 0; padding: 2rem 1rem; display: flex; justify-content: center; }
    main { width: 100%; max-width: 420px; border: 1px solid #8884; border-radius: 12px; padding: 1.5rem; }
    h1 { margin: 0 0 0.5rem; font-size: 1.25rem; }
    p { color: #666; font-size: 0.92rem; line-height: 1.45; }
    label { display: block; font-weight: 600; margin-top: 0.9rem; font-size: 0.9rem; }
    input { width: 100%; box-sizing: border-box; padding: 0.6rem; margin-top: 0.3rem; border: 1px solid #8886; border-radius: 8px; font-size: 1rem; }
    .code-input { font-family: ui-monospace, monospace; letter-spacing: 0.12em; text-transform: uppercase; text-align: center; font-size: 1.2rem; }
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
  </style>
</head>
<body>
  <main>
    <h1>zerohead Connect</h1>
    <p>Approve a computer to link to your zerohead account.</p>

    <section id="auth-section" class="hidden">
      <p>Sign in first to review and approve this computer.</p>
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
        <label for="user-code">Device code</label>
        <input id="user-code" class="code-input" name="user_code" value="${safeCode}" placeholder="ABCD1234" required />
        <div class="row">
          <button type="submit" class="primary">Check code</button>
        </div>
      </form>
      <div id="review-box" class="box hidden">
        <div id="review-details"></div>
        <div class="row">
          <button type="button" id="approve-btn" class="primary">Approve</button>
          <button type="button" id="deny-btn">Deny</button>
        </div>
      </div>
    </section>

    <div id="status" class="box hidden" role="status"></div>
  </main>

  <script>
    (function () {
      const authSection = document.getElementById("auth-section");
      const verifySection = document.getElementById("verify-section");
      const signedInAs = document.getElementById("signed-in-as");
      const codeInput = document.getElementById("user-code");
      const reviewBox = document.getElementById("review-box");
      const reviewDetails = document.getElementById("review-details");
      const statusBox = document.getElementById("status");
      let activeUserCode = "";

      function showStatus(msg, cls) {
        statusBox.textContent = msg;
        statusBox.className = "box " + (cls || "");
      }

      async function checkSession() {
        const res = await fetch("/api/auth/get-session", { credentials: "same-origin" });
        const data = res.ok ? await res.json() : null;
        if (data && data.user) {
          authSection.classList.add("hidden");
          verifySection.classList.remove("hidden");
          signedInAs.textContent = "Signed in as " + data.user.email;
          if (codeInput.value.trim()) {
            await verifyCode(codeInput.value.trim());
          }
        } else {
          verifySection.classList.add("hidden");
          authSection.classList.remove("hidden");
        }
      }

      async function verifyCode(code) {
        reviewBox.classList.add("hidden");
        const res = await fetch("/api/auth/device?user_code=" + encodeURIComponent(code), {
          credentials: "same-origin"
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          showStatus(data.error_description || data.error || "Invalid or expired code.", "error");
          return;
        }
        if (data.status !== "pending") {
          showStatus("This code has already been " + data.status + ".", "error");
          return;
        }
        activeUserCode = data.user_code || code;
        reviewDetails.textContent = "Client: " + (data.client_id || "zerohead") + " | Code: " + activeUserCode;
        reviewBox.classList.remove("hidden");
        statusBox.classList.add("hidden");
      }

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
        if (code) await verifyCode(code);
      });

      document.getElementById("approve-btn").addEventListener("click", async () => {
        const res = await fetch("/api/auth/device/approve", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          credentials: "same-origin",
          body: JSON.stringify({ userCode: activeUserCode })
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          showStatus(data.error_description || data.error || "Approval failed.", "error");
          return;
        }
        reviewBox.classList.add("hidden");
        showStatus("Approved. You can return to your computer now.", "ok");
      });

      document.getElementById("deny-btn").addEventListener("click", async () => {
        const res = await fetch("/api/auth/device/deny", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          credentials: "same-origin",
          body: JSON.stringify({ userCode: activeUserCode })
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          showStatus(data.error_description || data.error || "Denial failed.", "error");
          return;
        }
        reviewBox.classList.add("hidden");
        showStatus("Request denied.", "error");
      });

      checkSession();
    })();
  </script>
</body>
</html>`;
}
