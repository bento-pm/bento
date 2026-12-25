-- The day-to-day flow of a team's issues (#166): triage (#64), deadlines by priority (#66) and AI suggestions (#67).

-- Triage: an issue created by someone outside the team waits in its queue until a member accepts or declines it.
ALTER TABLE teams ADD COLUMN triage BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE issues ADD COLUMN triage BOOLEAN NOT NULL DEFAULT FALSE;
CREATE INDEX issues_triage ON issues (team_id) WHERE triage;

-- Deadlines by priority, in minutes: none for a priority without one.
CREATE TABLE team_slas (
    workspace_id UUID NOT NULL,
    team_id      UUID NOT NULL,
    -- 1 urgent to 4 low, as `issues.priority`.
    priority     SMALLINT NOT NULL CHECK (priority BETWEEN 1 AND 4),
    minutes      INTEGER NOT NULL CHECK (minutes > 0),
    PRIMARY KEY (team_id, priority),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE
);
-- When the issue must be done by, and how far its alerts went: 1 near, 2 missed.
ALTER TABLE issues
    ADD COLUMN sla_due_at   TIMESTAMPTZ,
    ADD COLUMN sla_alerted  SMALLINT NOT NULL DEFAULT 0 CHECK (sla_alerted BETWEEN 0 AND 2),
    ADD COLUMN sla_started_at TIMESTAMPTZ;
CREATE INDEX issues_sla_due ON issues (sla_due_at)
    WHERE sla_due_at IS NOT NULL AND sla_alerted < 2 AND completed_at IS NULL AND canceled_at IS NULL
      AND deleted_at IS NULL;

-- AI assistance: how the workspace runs it, and a team's own choice. `NULL` on a team: the workspace's.
CREATE TABLE workspace_ai (
    workspace_id UUID PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    mode         TEXT NOT NULL DEFAULT 'off' CHECK (mode IN ('off', 'agent', 'llm')),
    agent_id     UUID,
    -- An OpenAI-compatible chat completions endpoint, its model, and its key sealed with the instance key.
    llm_url      TEXT,
    llm_model    TEXT,
    llm_key      BYTEA,
    FOREIGN KEY (workspace_id, agent_id) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (agent_id)
);
ALTER TABLE teams
    ADD COLUMN ai_mode     TEXT CHECK (ai_mode IN ('off', 'agent', 'llm')),
    ADD COLUMN ai_agent_id UUID,
    ADD FOREIGN KEY (workspace_id, ai_agent_id) REFERENCES workspace_members(workspace_id, id)
        ON DELETE SET NULL (ai_agent_id);

-- What a session is for: the work of its issue, or suggestions about it.
ALTER TABLE agent_sessions ADD COLUMN purpose TEXT NOT NULL DEFAULT 'work' CHECK (purpose IN ('work', 'suggest'));

-- The last suggestion asked about an issue. A person applies or dismisses it; nothing changes the issue by itself.
CREATE TABLE issue_suggestions (
    issue_id     UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    via          TEXT NOT NULL CHECK (via IN ('agent', 'llm')),
    -- The agent's session, while `via` is `agent`.
    session_id   UUID,
    asked_by     UUID,
    asked_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Set once answered.
    answered_at  TIMESTAMPTZ,
    summary      TEXT,
    duplicates   UUID[] NOT NULL DEFAULT '{}',
    priority     SMALLINT CHECK (priority BETWEEN 0 AND 4),
    labels       UUID[] NOT NULL DEFAULT '{}',
    assignee_id  UUID,
    error        TEXT,
    -- The server calling an LLM holds it until then; another one takes it after.
    lease_until  TIMESTAMPTZ,
    tries        SMALLINT NOT NULL DEFAULT 0,
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (issue_id, session_id) REFERENCES agent_sessions(issue_id, id) ON DELETE SET NULL (session_id),
    FOREIGN KEY (workspace_id, asked_by) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (asked_by)
);
CREATE INDEX issue_suggestions_due ON issue_suggestions (asked_at)
    WHERE via = 'llm' AND answered_at IS NULL AND error IS NULL;
