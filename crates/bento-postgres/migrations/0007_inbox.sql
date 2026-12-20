-- The inbox (ADR-0007). Notifications are written in the transaction of what caused them, through `inbox::notify`.
-- 0007: 0006 is taken by the members branch.

-- Who hears about an issue: its creator, its assignee, who commented, and who chose to.
CREATE TABLE issue_subscribers (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    issue_id     UUID NOT NULL,
    member_id    UUID NOT NULL,
    PRIMARY KEY (issue_id, member_id),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX issue_subscribers_member ON issue_subscribers (member_id);

INSERT INTO issue_subscribers (workspace_id, issue_id, member_id)
SELECT workspace_id, id, creator_id FROM issues
UNION SELECT workspace_id, id, assignee_id FROM issues WHERE assignee_id IS NOT NULL
UNION SELECT workspace_id, issue_id, author_id FROM comments
ON CONFLICT DO NOTHING;

CREATE TABLE notifications (
    id           UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    recipient_id UUID NOT NULL,
    -- None: the server did it.
    actor_id     UUID,
    -- `inbox::Kind`, such as `assigned`.
    kind         TEXT NOT NULL CHECK (kind ~ '^[a-z_]{1,32}$'),
    issue_id     UUID,
    comment_id   UUID,
    -- What the kind needs to be told, such as the states before and after.
    payload      JSONB NOT NULL DEFAULT '{}',
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    read_at      TIMESTAMPTZ,
    -- Out of the inbox; kept until the workspace goes.
    archived_at  TIMESTAMPTZ,
    FOREIGN KEY (workspace_id, recipient_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, actor_id) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (actor_id),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (issue_id, comment_id) REFERENCES comments(issue_id, id) ON DELETE CASCADE
);
CREATE INDEX notifications_inbox ON notifications (recipient_id, created_at DESC) WHERE archived_at IS NULL;
