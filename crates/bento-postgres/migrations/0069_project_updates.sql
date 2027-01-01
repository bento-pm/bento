-- How a project goes, as its people say it from time to time (#408, ADR-0056): a health and a text. The latest gives the
-- health of the project.
CREATE TABLE project_updates (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id    UUID NOT NULL,
    author_id     UUID NOT NULL,
    health        TEXT NOT NULL CHECK (health IN ('on_track', 'at_risk', 'off_track')),
    body          TEXT NOT NULL CHECK (body <> ''),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    edited_at     TIMESTAMPTZ,
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, author_id) REFERENCES workspace_members(workspace_id, id)
);
CREATE INDEX project_updates_project ON project_updates (project_id, created_at DESC, id DESC);
ALTER TABLE project_updates ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON project_updates USING (workspace_id = bento_workspace());
SELECT bento_guard();
