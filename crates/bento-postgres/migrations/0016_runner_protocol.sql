-- The runner protocol (#135, ADR-0011): runners claim sessions with a lease and report on them.

ALTER TABLE agent_sessions
    -- Until when its runner holds it, while it runs.
    ADD COLUMN lease_until  TIMESTAMPTZ,
    -- How many times a runner took it: it fails once too many leases ran out.
    ADD COLUMN claims       INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN waiting_for  TEXT;

CREATE INDEX agent_sessions_lease ON agent_sessions (lease_until) WHERE status IN ('running', 'waiting');

-- The runners Bento heard from, by agent.
CREATE TABLE agent_runners (
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    agent_id      UUID NOT NULL,
    name          TEXT NOT NULL CHECK (name <> ''),
    labels        TEXT[] NOT NULL DEFAULT '{}',
    last_seen_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (agent_id, name),
    FOREIGN KEY (workspace_id, agent_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
