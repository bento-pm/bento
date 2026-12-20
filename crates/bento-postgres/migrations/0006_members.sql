-- Owners and guests, and invitations to join a workspace (issue #39).
--
-- owner:  everything an admin does, and deleting the workspace or naming other owners. There is always one.
-- admin:  the settings of the workspace, its invitations and the roles of everyone but the owners.
-- member: works in the teams they see.
-- guest:  only sees the teams they were added to.

ALTER TABLE workspace_members DROP CONSTRAINT workspace_members_role_check;
ALTER TABLE workspace_members ADD CONSTRAINT workspace_members_role_check
    CHECK (role IN ('owner', 'admin', 'member', 'guest'));

-- Existing workspaces: their first admin owns them.
UPDATE workspace_members m SET role = 'owner'
FROM (
    SELECT DISTINCT ON (workspace_id) id FROM workspace_members
    WHERE role = 'admin' AND deactivated_at IS NULL
    ORDER BY workspace_id, joined_at, id
) first
WHERE m.id = first.id;

-- An invitation is for one email. Its link carries a token, of which only the hash is kept.
CREATE TABLE invitations (
    id           UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- Lower case, as in users.
    email        TEXT NOT NULL CHECK (email = lower(email) AND email LIKE '%_@_%'),
    role         TEXT NOT NULL CHECK (role IN ('admin', 'member', 'guest')),
    -- The teams they join on top of the open ones; a guest joins only these.
    team_ids     UUID[] NOT NULL DEFAULT '{}',
    token_hash   TEXT NOT NULL UNIQUE,
    invited_by   UUID,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at   TIMESTAMPTZ NOT NULL,
    UNIQUE (workspace_id, email),
    FOREIGN KEY (workspace_id, invited_by) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (invited_by)
);
