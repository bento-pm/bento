-- Who came into, or out of, a description that is being written (ADR-0050). It is saved every few letters, where a name
-- may be half typed, or cut to be pasted elsewhere: those it mentions are told once its writer stops.
CREATE TABLE issue_mention_drafts (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    issue_id     UUID NOT NULL,
    member_id    UUID NOT NULL,
    -- Who wrote it.
    actor_id     UUID,
    -- The text already mentioned them before this writing: they are not told again.
    was_there    BOOLEAN NOT NULL,
    PRIMARY KEY (issue_id, member_id),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, actor_id) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (actor_id)
);
ALTER TABLE issue_mention_drafts ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON issue_mention_drafts USING (workspace_id = bento_workspace());
SELECT bento_guard();
