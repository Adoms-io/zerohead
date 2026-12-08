import { useState } from "react";
import { Link } from "react-router";
import { AlertTriangle, ChevronRight } from "lucide-react";
import { clockTime } from "../../lib/agentsState";
import { memoryPageHref } from "../../lib/memory";
import type { Did, Part, Passage } from "../../lib/whatHappened";

/**
 * A sentence's pieces: a file or a command in the code font, a memory page as a link. `plain`
 * says a page by its title alone: the line that opens a fold is itself what is pressed, so
 * nothing inside it may be a link (the step inside the fold has the link).
 */
export function Parts({ parts, base, plain = false }: { parts: readonly Part[]; base: string; plain?: boolean }) {
  return (
    <>
      {parts.map((part, i) => {
        switch (part.kind) {
          case "strong":
            return <b key={i}>{part.text}</b>;
          case "code":
            return <code key={i}>{part.text}</code>;
          case "page":
            return plain ? (
              <span key={i}>{part.title}</span>
            ) : (
              <Link key={i} to={memoryPageHref(part.path, base)}>
                {part.title}
              </Link>
            );
          default:
            return <span key={i}>{part.text}</span>;
        }
      })}
    </>
  );
}

/** The time to the second: what a step inside a fold says. */
function secondTime(ms: number): string {
  return new Date(ms).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

/** What the agent did under what it said: a fold that opens in place, or one call said whole. */
function DidLine({ did, base }: { did: Did; base: string }) {
  if (did.steps.length === 0) {
    return (
      <p className="did" data-tone={did.tone}>
        {did.tone === "failed" ? <AlertTriangle className="alert-icon" aria-hidden="true" /> : null}
        <Parts parts={did.parts} base={base} />
      </p>
    );
  }
  return (
    <details className="did">
      <summary>
        <ChevronRight className="fold-icon" aria-hidden="true" />
        <span>
          <Parts parts={did.parts} base={base} plain />
        </span>
      </summary>
      <ul>
        {did.steps.map((step) => (
          <li key={step.key}>
            <span>{step.at === null ? "" : secondTime(step.at)}</span>
            <p>
              <Parts parts={step.parts} base={base} />
            </p>
          </li>
        ))}
      </ul>
    </details>
  );
}

function Said({ passage, base }: { passage: Passage; base: string }) {
  const [whole, setWhole] = useState(false);
  return (
    <p className="said" data-tone={passage.tone}>
      {passage.tone === "you" ? <span className="dot" data-tone="you" aria-hidden="true" /> : null}
      {passage.tone === "failed" ? <AlertTriangle className="alert-icon" aria-hidden="true" /> : null}
      {passage.full && whole ? (
        <span className="said-full">{passage.full}</span>
      ) : (
        <Parts parts={passage.parts} base={base} />
      )}
      {passage.full ? (
        <button type="button" className="link-btn" aria-expanded={whole} onClick={() => setWhole((v) => !v)}>
          {whole ? "Show less" : "Show all"}
        </button>
      ) : null}
    </p>
  );
}

/**
 * "What happened" in passages (plan/17 §5.1): each thing that was said with its time, and under
 * it what the agent did until it spoke again. Folds are `details` elements and start closed. An
 * earlier run is one line that opens to its own passages. Nothing here acts: a fold only opens.
 */
export function Story({ passages, now, base }: { passages: readonly Passage[]; now: number; base: string }) {
  const today = new Date(now).toDateString();
  // A time on another day carries its date, and the column makes room for it.
  const wide = passages.some((p) => new Date(p.at).toDateString() !== today);
  return (
    <ol className="story" data-wide={wide || undefined}>
      {passages.map((passage) => (
        <li className="pass" key={passage.key}>
          <span className="when">{clockTime(passage.at, now)}</span>
          <div className="pass-body">
            {passage.inside ? (
              <details className="earlier">
                <summary>
                  <ChevronRight className="fold-icon" aria-hidden="true" />
                  <span>
                    {passage.tone === "failed" ? <AlertTriangle className="alert-icon" aria-hidden="true" /> : null}
                    <Parts parts={passage.parts} base={base} plain />
                  </span>
                </summary>
                <Story passages={passage.inside} now={now} base={base} />
              </details>
            ) : (
              <Said passage={passage} base={base} />
            )}
            {passage.did.map((did) => (
              <DidLine key={did.key} did={did} base={base} />
            ))}
          </div>
        </li>
      ))}
    </ol>
  );
}
