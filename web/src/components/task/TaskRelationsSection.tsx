import { Link } from "react-router";
import { AlertTriangle } from "lucide-react";
import type { TaskRelationRow, TaskRelationsModel } from "../../lib/taskRelations";

export interface TaskRelationsSectionProps {
  relations: TaskRelationsModel;
}

function RelationRow({ row }: { row: TaskRelationRow }) {
  const dotTone = row.tone === "plain" ? undefined : row.tone;
  const stateTone = row.tone === "you" ? "you" : row.done ? "done" : undefined;
  const content = (
    <>
      {row.number !== null ? (
        <span className="rel-num">#{row.number}</span>
      ) : null}
      <span className={row.missing ? "rel-title rel-missing-id" : "rel-title"}>
        {row.title}
      </span>
      {row.owner ? <span className="rel-owner">{row.owner}</span> : null}
      <span className="rel-state" data-tone={stateTone}>
        {row.alert ? (
          <AlertTriangle className="alert-icon" aria-hidden="true" />
        ) : (
          <span className="dot" data-tone={dotTone} aria-hidden="true" />
        )}
        {row.statusText}
      </span>
    </>
  );

  if (!row.href) {
    return (
      <li>
        <div className="rel-row rel-row-missing" data-done={row.done ? "true" : undefined}>
          {content}
        </div>
      </li>
    );
  }

  return (
    <li>
      <Link to={row.href} className="rel-row" data-done={row.done ? "true" : undefined}>
        {content}
      </Link>
    </li>
  );
}

/**
 * Quiet hairline parent, subtasks, blockers, and what this task unblocks section on a task page.
 * Omitted completely when the task has none of them.
 */
export function TaskRelationsSection({ relations }: TaskRelationsSectionProps) {
  if (!relations.hasRelations) return null;

  return (
    <section className="task-relations" aria-label="Related tasks">
      {relations.parent ? (
        <div className="rel-group">
          <h2 className="rel-heading" id="task-rel-parent">
            Parent
          </h2>
          <ul className="rel-list" aria-labelledby="task-rel-parent">
            <RelationRow row={relations.parent} />
          </ul>
        </div>
      ) : null}

      {relations.subtasks.length > 0 && relations.subtasksSummary ? (
        <div className="rel-group">
          <h2 className="rel-heading" id="task-rel-subtasks">
            {relations.subtasksSummary}
          </h2>
          <ul className="rel-list" aria-labelledby="task-rel-subtasks">
            {relations.subtasks.map((row) => (
              <RelationRow key={row.id} row={row} />
            ))}
          </ul>
        </div>
      ) : null}

      {relations.blockers.length > 0 && relations.blockersSummary ? (
        <div className="rel-group">
          <h2 className="rel-heading" id="task-rel-blockers">
            {relations.blockersSummary}
          </h2>
          <ul className="rel-list" aria-labelledby="task-rel-blockers">
            {relations.blockers.map((row) => (
              <RelationRow key={row.id} row={row} />
            ))}
          </ul>
        </div>
      ) : null}

      {relations.unblocks.length > 0 && relations.unblocksSummary ? (
        <div className="rel-group">
          <h2 className="rel-heading" id="task-rel-unblocks">
            {relations.unblocksSummary}
          </h2>
          <ul className="rel-list" aria-labelledby="task-rel-unblocks">
            {relations.unblocks.map((row) => (
              <RelationRow key={row.id} row={row} />
            ))}
          </ul>
        </div>
      ) : null}
    </section>
  );
}
