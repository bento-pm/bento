-- Agents (#134): members of kind 'agent'. Their name is workspace_members.name, their keys are api_keys.

CREATE TABLE agents (
    member_id     UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    mode          TEXT NOT NULL CHECK (mode IN ('headless', 'interactive')),
    -- Handed to runners as is (runner settings).
    settings      JSONB NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(settings) = 'object'),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);

-- Two agents in use never share a name: people pick them by name.
CREATE UNIQUE INDEX workspace_members_agent_name ON workspace_members (workspace_id, lower(name))
    WHERE kind = 'agent' AND deactivated_at IS NULL;
