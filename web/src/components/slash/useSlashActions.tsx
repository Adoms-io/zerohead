import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import { useExecuteSlash } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasSlashDispatch } from "../../api/serverInfo";
import type { SlashExecuteParams, SlashOutcome } from "../../api/types";
import { formatErrorMessage } from "../../lib/errors";
import { Button } from "../ui";

type Confirmation = Extract<SlashOutcome, { kind: "confirm_required" }>;

export function useSlashActions(
  target: Omit<SlashExecuteParams, "input" | "confirm_agent_update">,
) {
  const { connection, getSwitchGen } = useApi();
  const execute = useExecuteSlash();
  const navigate = useNavigate();
  const [confirmation, setConfirmation] = useState<Confirmation>();
  const [notice, setNotice] = useState("");
  const generation = useRef(0);
  const pending = useRef(false);

  useEffect(() => {
    setConfirmation(undefined);
    setNotice("");
    pending.current = false;
    return () => {
      generation.current++;
    };
  }, [target.company_id, target.agent_id, target.task_id, target.chat_id]);

  // A dispatch-ready response is resolved again at write time. Only send the original input
  // through the normal turn/comment RPC, never the expanded preview.
  async function resolve(input: string, retry?: SlashExecuteParams) {
    if (!hasSlashDispatch(connection.server) || !/^\/[^/\s]+(?:\s|$)/.test(input)) return false;
    if (pending.current) throw new Error("Another command is running.");
    if (!retry) setConfirmation(undefined);
    const gen = generation.current;
    const computer = getSwitchGen();
    pending.current = true;
    setNotice("");
    try {
      const outcome = await execute.mutateAsync(retry ?? { ...target, input });
      if (generation.current !== gen || computer !== getSwitchGen()) return true;
      if (outcome.kind === "dispatch_ready") return false;
      if (outcome.kind === "confirm_required") {
        setConfirmation(outcome);
        return true;
      }
      setConfirmation(undefined);
      if (outcome.created_thread_id) {
        void navigate(`/assistants/${target.agent_id}/${outcome.created_thread_id}`);
      } else if (/^\/(skills|help)$/.test(input.trim())) {
        void navigate("/skills");
      } else if (!outcome.message || !outcome.updated_chat) {
        setNotice(outcome.notice);
      }
      return true;
    } finally {
      if (gen === generation.current) pending.current = false;
    }
  }

  return {
    resolve,
    feedback: (
      <>
        {notice && (
          <p className="slash-notice" role="status">
            {notice}
          </p>
        )}
        {confirmation && (
          <div className="slash-confirm">
            <strong>{confirmation.summary}</strong>
            <Button
              type="button"
              size="sm"
              disabled={execute.isPending}
              onClick={() => {
                const payload = confirmation.action_payload;
                void resolve(payload.input, { ...payload, confirm_agent_update: true }).catch(
                  (err) => setNotice(formatErrorMessage(err, "Could not change settings.")),
                );
              }}
            >
              Confirm
            </Button>
            <Button
              type="button"
              size="sm"
              variant="secondary"
              disabled={execute.isPending}
              onClick={() => setConfirmation(undefined)}
            >
              Cancel
            </Button>
          </div>
        )}
      </>
    ),
  };
}
