-- An agent has an owner, who manages it, and grants: who else may start its sessions (#194, ADR-0016).
ALTER TABLE agents
    ADD COLUMN owner_id       UUID,
    ADD COLUMN on_owner_leave TEXT NOT NULL DEFAULT 'transfer' CHECK (on_owner_leave IN ('transfer', 'deactivate')),
    ADD FOREIGN KEY (workspace_id, owner_id) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (owner_id);

-- A grant to a member, to a team, or, with neither, to the whole workspace.
CREATE TABLE agent_grants (
    workspace_id UUID NOT NULL,
    agent_id     UUID NOT NULL REFERENCES agents(member_id) ON DELETE CASCADE,
    member_id    UUID,
    team_id      UUID,
    CHECK (member_id IS NULL OR team_id IS NULL),
    UNIQUE NULLS NOT DISTINCT (agent_id, member_id, team_id),
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE
);

-- Agents made before have no owner and start for everyone, as they did.
INSERT INTO agent_grants (workspace_id, agent_id) SELECT workspace_id, member_id FROM agents;
