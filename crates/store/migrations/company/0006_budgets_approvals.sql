-- Cost rows, monthly budgets, budget incidents and approval requests.
-- A null cost is unpriced. It is never stored as zero. No amount, token count, limit or
-- reservation is ever negative: a negative number would lower spend.

ALTER TABLE agents ADD COLUMN budget_blocked INTEGER NOT NULL DEFAULT 0;
ALTER TABLE agents ADD COLUMN usage_limited_until INTEGER;
ALTER TABLE agents ADD COLUMN hold_reason TEXT;
ALTER TABLE agents ADD COLUMN holds TEXT NOT NULL DEFAULT '[]';
ALTER TABLE runs ADD COLUMN estimated_cost_e7 INTEGER CHECK (estimated_cost_e7 IS NULL OR estimated_cost_e7 >= 0);

CREATE TABLE costs (
    id            TEXT PRIMARY KEY,
    run_id        TEXT NOT NULL REFERENCES runs (id),
    agent_id      TEXT NOT NULL REFERENCES agents (id),
    adapter       TEXT NOT NULL,
    model         TEXT,
    input_tokens  INTEGER NOT NULL CHECK (input_tokens >= 0),
    output_tokens INTEGER NOT NULL CHECK (output_tokens >= 0),
    cost_e7       INTEGER CHECK (cost_e7 IS NULL OR cost_e7 >= 0),
    -- 1: zerohead's charge for a run that ended without any usage report (the largest
    -- reservation that applied to it). Counted toward budgets like priced spend, reported apart.
    estimate      INTEGER NOT NULL DEFAULT 0 CHECK (estimate IN (0, 1)),
    created_at    INTEGER NOT NULL,
    CHECK (estimate = 0 OR cost_e7 IS NOT NULL)
);

CREATE INDEX costs_agent_created ON costs (agent_id, created_at);
CREATE INDEX costs_created ON costs (created_at);

CREATE TABLE budgets (
    id             TEXT PRIMARY KEY,
    scope          TEXT NOT NULL CHECK (scope IN ('company', 'agent')),
    agent_id       TEXT REFERENCES agents (id),
    limit_e7       INTEGER NOT NULL CHECK (limit_e7 >= 0),
    warn_percent   INTEGER NOT NULL DEFAULT 80 CHECK (warn_percent BETWEEN 1 AND 100),
    hard_stop      INTEGER NOT NULL DEFAULT 1,
    reservation_e7 INTEGER NOT NULL CHECK (reservation_e7 >= 0),
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL,
    CHECK (
        (scope = 'company' AND agent_id IS NULL)
        OR (scope = 'agent' AND agent_id IS NOT NULL)
    )
);

CREATE UNIQUE INDEX budgets_one_company ON budgets (scope) WHERE scope = 'company';
CREATE UNIQUE INDEX budgets_one_agent ON budgets (agent_id) WHERE scope = 'agent';

CREATE TABLE budget_incidents (
    id              TEXT PRIMARY KEY,
    budget_id       TEXT NOT NULL REFERENCES budgets (id) ON DELETE CASCADE,
    budget_scope    TEXT NOT NULL CHECK (budget_scope IN ('company', 'agent')),
    budget_agent_id TEXT REFERENCES agents (id),
    agent_id        TEXT REFERENCES agents (id),
    kind            TEXT NOT NULL CHECK (kind IN ('warning', 'stop', 'blocked')),
    month           TEXT NOT NULL,
    spend_e7        INTEGER NOT NULL CHECK (spend_e7 >= 0),
    limit_e7        INTEGER NOT NULL CHECK (limit_e7 >= 0),
    reservation_e7  INTEGER NOT NULL CHECK (reservation_e7 >= 0),
    created_at      INTEGER NOT NULL
);

-- A warning or a stop is once per budget per month. A block is once per budget per agent per month.
CREATE UNIQUE INDEX budget_incidents_threshold
    ON budget_incidents (budget_id, kind, month)
    WHERE kind IN ('warning', 'stop');
CREATE UNIQUE INDEX budget_incidents_blocked
    ON budget_incidents (budget_id, kind, month, agent_id)
    WHERE kind = 'blocked';

CREATE TABLE approvals (
    id                 TEXT PRIMARY KEY,
    kind               TEXT NOT NULL,
    title              TEXT NOT NULL,
    details            TEXT NOT NULL,
    agent_id           TEXT NOT NULL REFERENCES agents (id),
    run_id             TEXT NOT NULL REFERENCES runs (id),
    task_id            TEXT REFERENCES tasks (id),
    blocked_task       INTEGER NOT NULL DEFAULT 0,
    status             TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'rejected')),
    decided_by         TEXT,
    decided_at         INTEGER,
    reason             TEXT,
    included_in_run_id TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL
);

CREATE INDEX approvals_agent_status ON approvals (agent_id, status);

-- Set while spend could not be recorded: no run starts in this company until the owner
-- acknowledges it. At most one row.
CREATE TABLE spend_fault (
    id        INTEGER PRIMARY KEY CHECK (id = 1),
    run_id    TEXT,
    detail    TEXT NOT NULL,
    raised_at INTEGER NOT NULL
);
