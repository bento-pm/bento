-- A grant works in one or several workspaces, as the member its person is in each (#360, ADR-0042).
CREATE TABLE oauth_grant_members (
    grant_id       UUID NOT NULL REFERENCES oauth_grants(id) ON DELETE CASCADE,
    workspace_id   UUID NOT NULL,
    member_id      UUID NOT NULL,
    PRIMARY KEY (grant_id, workspace_id),
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX oauth_grant_members_member ON oauth_grant_members(workspace_id, member_id);

-- Those there are keep their one workspace.
INSERT INTO oauth_grant_members (grant_id, workspace_id, member_id)
    SELECT id, workspace_id, member_id FROM oauth_grants;
ALTER TABLE oauth_grants DROP COLUMN workspace_id, DROP COLUMN member_id;

-- Once allowed. The members are looked up again when the code is traded, a minute later at most.
ALTER TABLE oauth_requests ADD COLUMN member_ids UUID[];
UPDATE oauth_requests SET member_ids = ARRAY[member_id] WHERE member_id IS NOT NULL;
ALTER TABLE oauth_requests DROP COLUMN workspace_id, DROP COLUMN member_id;
