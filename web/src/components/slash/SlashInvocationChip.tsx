import type { SlashInvocation } from "../../api/types";
import "../../styles/slash.css";

export function SlashInvocationChip({ invocation }: { invocation?: SlashInvocation }) {
  if (!invocation) return null;
  return (
    <code className="slash-chip" title={invocation.label}>
      {invocation.command}
    </code>
  );
}

export function InvocationText({
  invocation,
  text,
}: {
  invocation?: SlashInvocation;
  text: string;
}) {
  if (!invocation) return <>{text}</>;
  return (
    <>
      <SlashInvocationChip invocation={invocation} />
      <div>{invocation.args}</div>
    </>
  );
}
