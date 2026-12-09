-- Teams (plan/22): a team sits under an agent, inside another team, or at the top (neither).
-- Every member reports to the agent above its team; `agents.reports_to` holds that, worked out
-- by the computer in the transaction of each change.
CREATE TABLE teams (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    parent_agent_id TEXT REFERENCES agents (id),
    parent_team_id  TEXT REFERENCES teams (id),
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    CHECK (parent_agent_id IS NULL OR parent_team_id IS NULL)
);

-- The team an agent is in: at most one.
ALTER TABLE agents ADD COLUMN team_id TEXT REFERENCES teams (id);

CREATE INDEX agents_team ON agents (team_id);
