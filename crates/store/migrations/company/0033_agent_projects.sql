CREATE TABLE agent_projects (
    agent_id   TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    is_default INTEGER NOT NULL DEFAULT 0 CHECK (is_default IN (0, 1)),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (agent_id, project_id)
);
CREATE UNIQUE INDEX agent_projects_one_default
    ON agent_projects(agent_id) WHERE is_default = 1;
CREATE INDEX agent_projects_project ON agent_projects(project_id);