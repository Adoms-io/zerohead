import { useEffect, useRef, useState } from "react";
import { spanWords, type RawLine } from "../../lib/whatHappened";

/** How many lines are drawn at first: the newest. A long log does not fill the page with rows. */
export const RAW_LINES_SHOWN = 300;
const STEP = 300;

function secondTime(ms: number): string {
  return new Date(ms).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

function reducedMotion(): boolean {
  return typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** How a call went, at the right of its line. A quick call that worked says nothing. */
function outcomeWords(line: RawLine, now: number): string {
  const long = line.took !== undefined && line.took >= 2000 ? spanWords(0, line.took) : "";
  switch (line.outcome) {
    case "failed":
      return long ? `failed, ${long}` : "failed";
    case "going":
      return `going, ${spanWords(line.at, Math.max(now, line.at))}`;
    case "unanswered":
      return "no answer";
    default:
      return long;
  }
}

/**
 * The raw log (plan/17 §5.5): what the agent said and each call, one line each, a call and its
 * result on one line. The process, the session and the usage lines are not lines here.
 * While the run goes it follows the newest line until the owner scrolls up. Nothing here acts.
 */
export function RawLog({
  lines,
  live,
  loading = false,
  agentName,
  now,
  shown = RAW_LINES_SHOWN,
}: {
  lines: readonly RawLine[];
  live: boolean;
  loading?: boolean;
  agentName: string;
  now: number;
  shown?: number;
}) {
  const end = useRef<HTMLDivElement | null>(null);
  const [follow, setFollow] = useState(true);
  const [count, setCount] = useState(shown);

  // Whatever element scrolls (the window, or the working area): the newest line is "in view"
  // when the log's end is near the bottom of the screen.
  useEffect(() => {
    const onScroll = () => {
      const rect = end.current?.getBoundingClientRect();
      if (rect) setFollow(rect.bottom <= window.innerHeight + 120);
    };
    document.addEventListener("scroll", onScroll, { capture: true, passive: true });
    return () => document.removeEventListener("scroll", onScroll, { capture: true });
  }, []);

  const toEnd = () => {
    if (typeof end.current?.scrollIntoView === "function") {
      end.current.scrollIntoView({ behavior: reducedMotion() ? "auto" : "smooth", block: "nearest" });
    }
  };
  useEffect(() => {
    if (live && follow) toEnd();
    // Only a new line moves the page: not the clock.
  }, [lines.length, live, follow]);

  if (loading && lines.length === 0) return <p className="home-note">Loading the log.</p>;
  if (lines.length === 0) {
    return <p className="home-note">{live ? "Nothing in the log yet." : "This run wrote nothing to its log."}</p>;
  }

  const from = Math.max(0, lines.length - Math.max(1, count));
  const drawn = from > 0 ? lines.slice(from) : lines;
  const widened = count > shown && lines.length > shown;

  return (
    <>
      {from > 0 || widened ? (
        <p className="rawlog-more">
          <span>
            Showing the latest {drawn.length} of {lines.length} lines.
          </span>
          {from > 0 ? (
            <button type="button" className="link-btn" onClick={() => setCount((n) => Math.min(lines.length, n + STEP))}>
              Show {Math.min(from, STEP)} earlier
            </button>
          ) : null}
          {widened ? (
            <button type="button" className="link-btn" onClick={() => setCount(shown)}>
              Show the latest {shown}
            </button>
          ) : null}
        </p>
      ) : null}
      <div className="rawlog" role="log" aria-label="Raw log">
        {drawn.map((line) => {
          const outcome = line.kind === "call" ? outcomeWords(line, now) : "";
          return (
            <div className="ev" key={line.key} data-kind={line.kind}>
              <span className="t">{secondTime(line.at)}</span>
              <span className="n">{line.kind === "says" ? agentName : line.name}</span>
              <span className="s">{line.text}</span>
              <span className="o">{outcome}</span>
              {line.result ? <span className="res">{line.result}</span> : null}
            </div>
          );
        })}
        <div ref={end} />
      </div>
      {live && !follow ? (
        <p className="rawlog-more">
          <button
            type="button"
            className="link-btn"
            onClick={() => {
              setFollow(true);
              toEnd();
            }}
          >
            Go to the newest line
          </button>
        </p>
      ) : null}
    </>
  );
}
