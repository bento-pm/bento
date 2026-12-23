-- Agent sessions (#50): one run of an agent on an issue. The table is in the core schema; this adds what a run tells.

ALTER TABLE agent_sessions
    -- The labels, or the name of the runner, that may take it. Empty: any runner of the agent.
    ADD COLUMN runs_on       TEXT[] NOT NULL DEFAULT '{}',
    -- The name the runner that took it gave itself.
    ADD COLUMN runner        TEXT,
    ADD COLUMN summary       TEXT,
    ADD COLUMN branch        TEXT,
    ADD COLUMN pull_request  TEXT,
    ADD COLUMN updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    ADD CHECK ((status IN ('succeeded', 'failed', 'canceled')) = (ended_at IS NOT NULL));

-- One open session of an agent on an issue at a time.
CREATE UNIQUE INDEX agent_sessions_open ON agent_sessions (issue_id, agent_id)
    WHERE status IN ('pending', 'running', 'waiting');
-- What runners claim (#135).
CREATE INDEX agent_sessions_pending ON agent_sessions (agent_id, created_at) WHERE status = 'pending';
