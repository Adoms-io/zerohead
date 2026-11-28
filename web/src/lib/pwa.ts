export interface PwaUpdateState {
  needRefresh: boolean;
  applyUpdate: () => Promise<void>;
}

type Listener = (state: PwaUpdateState) => void;

let currentState: PwaUpdateState = {
  needRefresh: false,
  applyUpdate: async () => {
    window.location.reload();
  },
};

const listeners = new Set<Listener>();

function emit(): void {
  for (const listener of listeners) {
    listener(currentState);
  }
}

export function getPwaUpdateState(): PwaUpdateState {
  return currentState;
}

export function setPwaUpdateAvailable(applyUpdate: () => Promise<void>): void {
  currentState = { needRefresh: true, applyUpdate };
  emit();
}

export function dismissPwaUpdate(): void {
  if (!currentState.needRefresh) return;
  currentState = { ...currentState, needRefresh: false };
  emit();
}

export function subscribePwaUpdate(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/**
 * Registers the generated Workbox service worker in production and surfaces
 * a reload prompt whenever an updated worker is waiting to activate.
 */
export function registerServiceWorker(): void {
  if (
    !import.meta.env.PROD ||
    typeof window === "undefined" ||
    !("serviceWorker" in navigator)
  ) {
    return;
  }

  let reloading = false;
  navigator.serviceWorker.addEventListener("controllerchange", () => {
    if (reloading) return;
    reloading = true;
    window.location.reload();
  });

  const promptForWaiting = (registration: ServiceWorkerRegistration) => {
    const waiting = registration.waiting;
    if (!waiting) return;
    setPwaUpdateAvailable(async () => {
      waiting.postMessage({ type: "SKIP_WAITING" });
    });
  };

  window.addEventListener("load", () => {
    void navigator.serviceWorker
      .register("/sw.js", { scope: "/" })
      .then((registration) => {
        if (registration.waiting && navigator.serviceWorker.controller) {
          promptForWaiting(registration);
        }
        registration.addEventListener("updatefound", () => {
          const installing = registration.installing;
          if (!installing) return;
          installing.addEventListener("statechange", () => {
            if (
              installing.state === "installed" &&
              navigator.serviceWorker.controller
            ) {
              promptForWaiting(registration);
            }
          });
        });
      })
      .catch(() => {
        // Ignore registration failures in unsupported/restricted contexts
      });
  });
}
