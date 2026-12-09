-- Team budgets (plan/22 milestone 2): a budget may cover a team, which counts the spend of the
-- agents in it and in the teams inside it as they are now. SQLite cannot change a CHECK, so both
-- tables are made again. The incidents' new table is made first and points at the new budgets
-- table, so dropping the old ones deletes nothing through ON DELETE CASCADE.
CREATE TABLE budgets_next (
    id             TEXT PRIMARY KEY,
    scope          TEXT NOT NULL CHECK (scope IN ('company', 'agent', 'team')),
    agent_id       TEXT REFERENCES agents (id),
    team_id        TEXT REFERENCES teams (id),
    limit_e7       INTEGER NOT NULL CHECK (limit_e7 >= 0),
    warn_percent   INTEGER NOT NULL DEFAULT 80 CHECK (warn_percent BETWEEN 1 AND 100),
    hard_stop      INTEGER NOT NULL DEFAULT 1,
    reservation_e7 INTEGER NOT NULL CHECK (reservation_e7 >= 0),
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    CHECK (
        (scope = 'company' AND agent_id IS NULL AND team_id IS NULL)
        OR (scope = 'agent' AND agent_id IS NOT NULL AND team_id IS NULL)
        OR (scope = 'team' AND team_id IS NOT NULL AND agent_id IS NULL)
    )
);
INSERT INTO budgets_next (id, scope, agent_id, team_id, limit_e7, warn_percent, hard_stop,
        reservation_e7, created_at, updated_at)
    SELECT id, scope, agent_id, NULL, limit_e7, warn_percent, hard_stop, reservation_e7,
        created_at, updated_at
    FROM budgets;

CREATE TABLE budget_incidents_next (
    id              TEXT PRIMARY KEY,
    budget_id       TEXT NOT NULL REFERENCES budgets_next (id) ON DELETE CASCADE,
    budget_scope    TEXT NOT NULL CHECK (budget_scope IN ('company', 'agent', 'team')),
    budget_agent_id TEXT REFERENCES agents (id),
    budget_team_id  TEXT,
    agent_id        TEXT REFERENCES agents (id),
    kind            TEXT NOT NULL CHECK (kind IN ('warning', 'stop', 'blocked')),
    month           TEXT NOT NULL,
    spend_e7        INTEGER NOT NULL CHECK (spend_e7 >= 0),
    limit_e7        INTEGER NOT NULL CHECK (limit_e7 >= 0),
    reservation_e7  INTEGER NOT NULL CHECK (reservation_e7 >= 0),
    created_at      INTEGER NOT NULL
);
INSERT INTO budget_incidents_next (id, budget_id, budget_scope, budget_agent_id, budget_team_id,
        agent_id, kind, month, spend_e7, limit_e7, reservation_e7, created_at)
    SELECT id, budget_id, budget_scope, budget_agent_id, NULL, agent_id, kind, month, spend_e7,
        limit_e7, reservation_e7, created_at
    FROM budget_incidents;

DROP TABLE budget_incidents;
DROP TABLE budgets;
ALTER TABLE budgets_next RENAME TO budgets;
ALTER TABLE budget_incidents_next RENAME TO budget_incidents;

CREATE UNIQUE INDEX budgets_one_company ON budgets (scope) WHERE scope = 'company';
CREATE UNIQUE INDEX budgets_one_agent ON budgets (agent_id) WHERE scope = 'agent';
CREATE UNIQUE INDEX budgets_one_team ON budgets (team_id) WHERE scope = 'team';

CREATE UNIQUE INDEX budget_incidents_threshold
    ON budget_incidents (budget_id, kind, month)
    WHERE kind IN ('warning', 'stop');
CREATE UNIQUE INDEX budget_incidents_blocked
    ON budget_incidents (budget_id, kind, month, agent_id)
    WHERE kind = 'blocked';
