-- What agents may spend (#319, ADR-0039): one row for the workspace, whose limits hold for all its teams, and one by team.
CREATE TABLE agent_budgets (
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- NULL: the whole workspace.
    team_id        UUID,
    -- Millionths of a US dollar. NULL: no limit.
    session_micros BIGINT CHECK (session_micros > 0),
    month_micros   BIGINT CHECK (month_micros > 0),
    -- How many sessions run at once.
    running        INTEGER CHECK (running > 0),
    -- Refuses the agents whose last session ended without a cost.
    priced_only    BOOLEAN NOT NULL DEFAULT FALSE,
    -- The month its admins were told that most of it is spent.
    told_month     DATE,
    UNIQUE NULLS NOT DISTINCT (workspace_id, team_id),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX agent_sessions_month ON agent_sessions (workspace_id, created_at);
