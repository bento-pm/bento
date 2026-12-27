-- Runners an admin registers, each with its own key, name, labels and agents (ADR-0034).
CREATE TABLE runners (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name          TEXT NOT NULL CHECK (name <> ''),
    labels        TEXT[] NOT NULL DEFAULT '{}',
    token_hash    TEXT NOT NULL UNIQUE,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at  TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    UNIQUE (workspace_id, name)
);

-- The agents whose sessions it may take.
CREATE TABLE runner_agents (
    workspace_id  UUID NOT NULL,
    runner_id     UUID NOT NULL,
    agent_id      UUID NOT NULL REFERENCES agents(member_id) ON DELETE CASCADE,
    PRIMARY KEY (runner_id, agent_id),
    FOREIGN KEY (workspace_id, runner_id) REFERENCES runners(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, agent_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX runner_agents_agent ON runner_agents (agent_id);

-- The registered runner that took it. NULL: it was claimed with the agent's key.
ALTER TABLE agent_sessions
    ADD COLUMN runner_id UUID,
    ADD FOREIGN KEY (workspace_id, runner_id) REFERENCES runners(workspace_id, id) ON DELETE SET NULL (runner_id);
CREATE INDEX agent_sessions_runner ON agent_sessions (runner_id) WHERE runner_id IS NOT NULL;
