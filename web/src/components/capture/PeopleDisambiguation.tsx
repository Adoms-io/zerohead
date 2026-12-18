import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { useResolvePeople } from "../../api/hooks";
import type {
  CaptureCreatePerson, CompanyId, PeopleResolutionResult, PersonMatchCandidate,
} from "../../api/types";
import { memoryPageHref } from "../../lib/memory";
import { Button, Input } from "../ui";

const MAX_RESOLVE_QUERIES = 64;
const MAX_QUERY_CHARS = 256;
const MAX_NEW_PEOPLE = 32;
const skip = new Set((
  "the this that these those today tomorrow yesterday monday tuesday wednesday thursday friday saturday sunday " +
  "january february march april may june july august september october november december please remember follow " +
  "check call email send schedule meeting note notes need make update review talk ask tell also next first last " +
  "after before when what where who why how yes no okay ok met contact"
).split(" "));

/** Like transcript mentions, look for handles, emails and up to three capitalized name words. */
export function mentionQueries(text: string): string[] {
  const queries = new Map<string, string>();
  const words = text.split(/\s+/);
  const clean = (word: string) => word.replace(/^[,.;:!?()[\]"']+|[,.;:!?()[\]"']+$/g, "");
  const name = (word: string) =>
    /^\p{Lu}[\p{L}'-]+$/u.test(word) && /\p{Ll}/u.test(word) && !skip.has(word.toLowerCase());
  for (let i = 0; i < words.length && queries.size < MAX_RESOLVE_QUERIES; i++) {
    let query = clean(words[i]!);
    if (name(query)) {
      for (let n = 1; n < 3 && i + 1 < words.length && !/[.,;:!?]$/.test(words[i]!); n++) {
        const next = clean(words[i + 1]!);
        if (!name(next)) break;
        query += " " + next;
        i++;
      }
    } else if (!/^@.+|^.+@.+\..+$/u.test(query)) continue;
    if ([...query].length <= MAX_QUERY_CHARS) queries.set(query.toLowerCase(), query);
  }
  return [...queries.values()];
}

type Choice = PersonMatchCandidate | CaptureCreatePerson | "text";

function containsMention(text: string, query: string) {
  const literal = query.replace(/[.*+?^{}$()|[\]\\]/g, "\\$&");
  return new RegExp("(^|[^\\p{L}\\p{N}])" + literal + "($|[^\\p{L}\\p{N}])", "iu").test(text);
}

export function useCapturePeople(companyId: CompanyId, text: string) {
  const { mutateAsync: resolve } = useResolvePeople();
  const [voice, setVoice] = useState<PeopleResolutionResult[]>([]);
  const [typed, setTyped] = useState<PeopleResolutionResult[]>([]);
  const [failed, setFailed] = useState(false);
  const [choices, setChoices] = useState(new Map<string, Choice>());
  const queries = useMemo(() => mentionQueries(text), [text]);
  const queryKey = queries.join("\0");

  useEffect(() => {
    let current = true;
    setFailed(false);
    if (!queries.length) {
      setTyped([]);
      return;
    }
    const timer = window.setTimeout(async () => {
      try {
        const result = await resolve({ company_id: companyId, queries });
        if (current) setTyped(result.results);
      } catch {
        if (current) setFailed(true);
      }
    }, 300);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [companyId, queryKey, resolve]);

  const matches = new Map<string, PeopleResolutionResult>();
  for (const match of typed) {
    if (queries.includes(match.query)) matches.set(match.query.toLowerCase(), match);
  }
  // A transcript can contain names the browser's heuristic didn't extract.
  for (const match of voice) {
    if (containsMention(text, match.query)) matches.set(match.query.toLowerCase(), match);
  }
  const linked = new Map<string, PersonMatchCandidate>();
  const pending: PeopleResolutionResult[] = [];
  const creating: [string, CaptureCreatePerson][] = [];
  for (const [query, match] of matches) {
    const first = match.candidates[0];
    if (!first) continue;
    const choice = choices.get(query) ?? (match.requires_disambiguation ? undefined : first);
    if (choice === "text") continue;
    if (!choice) pending.push(match);
    else if ("path" in choice) linked.set(query, choice);
    else creating.push([query, choice]);
  }
  function choose(query: string, choice: Choice) {
    setChoices((prev) => new Map(prev).set(query.toLowerCase(), choice));
  }
  const paths = [...new Set([...linked.values()].map((person) => person.path))];
  const limitError = paths.length > 64 ? "Remove links until 64 or fewer people remain."
    : creating.length > MAX_NEW_PEOPLE ? "You can add up to 32 new people at once." : null;
  return {
    limitError,
    addVoice: (matches: PeopleResolutionResult[]) => setVoice((prev) => [...prev, ...matches]),
    choose, linked, pending, creating, failed,
    params: {
      people_paths: paths,
      create_people: creating.map(([, person]) => person),
      disambiguation_pending: pending.length > 0,
    },
  };
}

type People = ReturnType<typeof useCapturePeople>;

export function PeopleDisambiguation({ people, onNavigate }: { people: People; onNavigate: () => void }) {
  const { choose, linked, pending, creating, failed } = people;
  if (!linked.size && !pending.length && !creating.length && !failed) return null;
  return (
    <section className="capture-people" aria-label="People">
      {failed && <p role="status">Couldn’t check names. You can still save this note.</p>}
      {[...linked].map(([query, person]) => (
        <span key={query} className="capture-chip">
          <Link to={memoryPageHref(person.path)} onClick={onNavigate}>{person.name}</Link>
          <button type="button" aria-label={`Remove ${person.name}`} onClick={() => choose(query, "text")}>×</button>
        </span>
      ))}
      {pending.map(({ query, candidates }) => (
        <div key={query} className="capture-question" role="group" aria-label={`Who is ${query}?`}>
          <strong>Who is {query}?</strong>
          <div className="capture-row">
            {candidates.map((person) => (
              <Button key={person.path} size="sm" onClick={() => choose(query, person)}>
                {[person.name, person.role, person.email].filter(Boolean).join(" · ")}
              </Button>
            ))}
            <Button size="sm" variant="ghost" onClick={() => choose(query, "text")}>Keep as text</Button>
            <Button size="sm" disabled={creating.length >= MAX_NEW_PEOPLE}
              onClick={() => choose(query, { name: [...query].slice(0, 120).join("") })}>+ New person</Button>
          </div>
        </div>
      ))}
      {creating.map(([query, person]) => (
        <fieldset key={query} className="capture-new">
          <legend>New person</legend>
          <Input aria-label="Name" placeholder="Name" required maxLength={120} value={person.name}
            onChange={(e) => choose(query, { ...person, name: e.target.value })} />
          <Input aria-label="Email" placeholder="Email (optional)" type="email" maxLength={200}
            value={person.email ?? ""} onChange={(e) => choose(query, { ...person, email: e.target.value || undefined })} />
          <Input aria-label="Role" placeholder="Role (optional)" maxLength={200}
            value={person.role ?? ""} onChange={(e) => choose(query, { ...person, role: e.target.value || undefined })} />
          <Button size="sm" onClick={() => choose(query, "text")}>Keep as text</Button>
        </fieldset>
      ))}
    </section>
  );
}
