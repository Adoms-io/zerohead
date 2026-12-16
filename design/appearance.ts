/** Cut the new view into square tiles, revealing rows outwards from the control.
 * Each row is a single rectangle. The path has a fixed number of commands so the
 * browser can interpolate the circular edge without creating a DOM node per tile. */
function tileFrames(x: number, y: number, width: number, height: number): Keyframe[] {
  const size = Math.max(14, Math.ceil(Math.max(width, height) / 64));
  const radius = Math.hypot(Math.max(x, width - x), Math.max(y, height - y)) + size;
  const first = -Math.ceil(y / size);
  const last = Math.ceil((height - y) / size);
  return Array.from({ length: 41 }, (_, frame) => {
    const r = radius * frame / 40;
    const strips: string[] = [];
    for (let row = first; row <= last; row++) {
      const dy = row * size;
      const half = Math.abs(dy) < r
        ? (Math.floor(Math.sqrt(r * r - dy * dy) / size) + 0.5) * size
        : 0;
      strips.push(`M${x - half} ${y + dy - Math.floor(size / 2)}h${half * 2}v${size}h${-half * 2}Z`);
    }
    return { clipPath: `path("${strips.join("")}")` };
  });
}

let active: ViewTransition | undefined;

/** Capture the old and new pages only. The actual UI, keyboard focus and scroll stay in place. */
export function revealAppearance(control: HTMLElement, apply: () => void | Promise<void>) {
  active?.skipTransition();
  if (!document.startViewTransition || window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    void apply();
    return;
  }

  const rect = control.getBoundingClientRect();
  const root = document.documentElement;
  const frames = tileFrames(
    Math.round(rect.left + rect.width / 2),
    Math.round(rect.top + rect.height / 2),
    window.innerWidth,
    window.innerHeight,
  );
  root.dataset.appearanceReveal = "";
  const transition = document.startViewTransition(apply);
  active = transition;
  transition.ready.then(() => {
    root.animate(frames, {
      pseudoElement: "::view-transition-new(root)",
      duration: 570,
      easing: "cubic-bezier(0.28, 0.08, 0.18, 1)",
    });
  }).catch(() => transition.skipTransition());
  void transition.finished.finally(() => {
    if (active === transition) {
      active = undefined;
      delete root.dataset.appearanceReveal;
    }
  });
}
