-- Archives of whole workspaces (#245): queued by an admin, made in the background, deleted when they expire.
CREATE TABLE workspace_exports (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    requested_by  UUID NOT NULL,
    status        TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'running', 'done', 'failed')),
    size_bytes    BIGINT CHECK (size_bytes >= 0),
    error         TEXT,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    taken_at      TIMESTAMPTZ,
    finished_at   TIMESTAMPTZ,
    expires_at    TIMESTAMPTZ,
    FOREIGN KEY (workspace_id, requested_by) REFERENCES workspace_members(workspace_id, id)
);
-- One at a time in a workspace.
CREATE UNIQUE INDEX workspace_exports_one_at_a_time ON workspace_exports (workspace_id)
    WHERE status IN ('queued', 'running');
CREATE INDEX workspace_exports_expires_at ON workspace_exports (expires_at);
