-- A task for a team (plan/22 milestone 3). A task goes to an agent or to a team, never both.
-- `asked_agent_id` is the agent above the team that was woken once to pick a member; it is
-- cleared when that agent's run on the task ends or the task leaves the team.
ALTER TABLE tasks ADD COLUMN assignee_team_id TEXT REFERENCES teams (id)
    CHECK (assignee_team_id IS NULL OR assignee_agent_id IS NULL);
ALTER TABLE tasks ADD COLUMN asked_agent_id TEXT REFERENCES agents (id);

CREATE INDEX tasks_team ON tasks (assignee_team_id) WHERE assignee_team_id IS NOT NULL;
