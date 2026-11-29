import { createContext, useContext } from "react";
import ReactMarkdown from "react-markdown";
import type { Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { safeExternalUrl } from "../../lib/memory";

const InsideLinkContext = createContext(false);

function SafeLink({
  href,
  children,
}: {
  href?: string;
  children?: React.ReactNode;
}) {
  const safe = safeExternalUrl(href);
  if (!safe) {
    return (
      <span className="break-words text-[var(--text-secondary)]">
        {children}
      </span>
    );
  }
  return (
    <a
      href={safe}
      target="_blank"
      rel="noopener noreferrer"
      className="font-medium text-[var(--accent-text)] underline underline-offset-2 break-words hover:opacity-85"
    >
      <InsideLinkContext.Provider value={true}>
        {children}
      </InsideLinkContext.Provider>
    </a>
  );
}

// Security rule: never render <img> from untrusted agent-authored Markdown so
// the browser cannot be forced to fetch external URLs. When an image is nested
// inside a link, render its label as a <span> so we never produce <a> inside <a>.
function SafeImage({ src, alt }: { src?: string; alt?: string }) {
  const insideLink = useContext(InsideLinkContext);
  const safe = safeExternalUrl(src);
  const label = alt?.trim() || safe || "Image";
  if (insideLink) {
    return <span className="break-words">{label}</span>;
  }
  if (!safe) {
    return (
      <span className="break-words text-[var(--text-secondary)]">{label}</span>
    );
  }
  return (
    <a
      href={safe}
      target="_blank"
      rel="noopener noreferrer"
      className="font-medium text-[var(--accent-text)] underline underline-offset-2 break-words hover:opacity-85"
    >
      {label}
    </a>
  );
}

const SAFE_COMPONENTS: Components = {
  h1: ({ children }) => (
    <h1 className="mt-5 mb-2.5 text-xl font-semibold tracking-tight text-[var(--text)] first:mt-0 break-words">
      {children}
    </h1>
  ),
  h2: ({ children }) => (
    <h2 className="mt-5 mb-2 border-b border-[var(--border)] pb-1 text-lg font-semibold text-[var(--text)] first:mt-0 break-words">
      {children}
    </h2>
  ),
  h3: ({ children }) => (
    <h3 className="mt-4 mb-1.5 text-base font-semibold text-[var(--text)] first:mt-0 break-words">
      {children}
    </h3>
  ),
  h4: ({ children }) => (
    <h4 className="mt-3 mb-1 text-sm font-semibold text-[var(--text)] first:mt-0 break-words">
      {children}
    </h4>
  ),
  p: ({ children }) => (
    <p className="my-2.5 text-sm leading-relaxed text-[var(--text)] first:mt-0 last:mb-0 break-words">
      {children}
    </p>
  ),
  ul: ({ children }) => (
    <ul className="my-2.5 list-disc space-y-1 pl-5 text-sm leading-relaxed text-[var(--text)]">
      {children}
    </ul>
  ),
  ol: ({ children }) => (
    <ol className="my-2.5 list-decimal space-y-1 pl-5 text-sm leading-relaxed text-[var(--text)]">
      {children}
    </ol>
  ),
  li: ({ children }) => <li className="break-words">{children}</li>,
  blockquote: ({ children }) => (
    <blockquote className="my-3 border-l-2 border-[var(--border-strong)] bg-[var(--surface-subtle)] px-3 py-2 text-sm text-[var(--text-secondary)]">
      {children}
    </blockquote>
  ),
  hr: () => <hr className="my-4 border-[var(--border)]" />,
  pre: ({ children }) => (
    <pre className="my-3 overflow-x-auto rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3 font-mono text-xs leading-relaxed text-[var(--text)]">
      {children}
    </pre>
  ),
  code: ({ className, children }) => {
    const isBlock = Boolean(className);
    if (isBlock) {
      return <code className="font-mono text-xs">{children}</code>;
    }
    return (
      <code className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-mono text-[0.85em] text-[var(--text)] break-words">
        {children}
      </code>
    );
  },
  table: ({ children }) => (
    <div className="my-3 overflow-x-auto rounded-lg border border-[var(--border)]">
      <table className="w-full border-collapse text-left text-sm">
        {children}
      </table>
    </div>
  ),
  thead: ({ children }) => (
    <thead className="bg-[var(--surface-subtle)] text-xs font-semibold text-[var(--text-secondary)]">
      {children}
    </thead>
  ),
  th: ({ children }) => (
    <th className="border-b border-[var(--border)] px-3 py-2">{children}</th>
  ),
  td: ({ children }) => (
    <td className="border-b border-[var(--border)] px-3 py-2 text-[var(--text)]">
      {children}
    </td>
  ),
  a: ({ href, children }) => <SafeLink href={href}>{children}</SafeLink>,
  img: ({ src, alt }) => <SafeImage src={src} alt={alt} />,
  input: ({ type, checked }) => {
    if (type === "checkbox") {
      return (
        <input
          type="checkbox"
          checked={Boolean(checked)}
          readOnly
          disabled
          className="mr-1.5 align-middle"
        />
      );
    }
    return null;
  },
};

export function SafeMarkdown({
  content,
  className = "",
}: {
  content: string;
  className?: string;
}) {
  return (
    <div className={`min-w-0 ${className}`}>
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        urlTransform={(url) => safeExternalUrl(url) ?? ""}
        components={SAFE_COMPONENTS}
      >
        {content}
      </ReactMarkdown>
    </div>
  );
}
