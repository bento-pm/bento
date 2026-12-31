-- The GitHub App of a workspace, which its issues are read with (ADR-0049). One in a workspace.
CREATE TABLE github_apps (
    workspace_id   UUID PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    app_id         BIGINT NOT NULL,
    slug           TEXT NOT NULL,
    name           TEXT NOT NULL,
    -- Both sealed with server.instance_key. No secret: the app was made without a webhook.
    sealed_key     BYTEA NOT NULL,
    sealed_secret  BYTEA,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
ALTER TABLE github_apps ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON github_apps USING (workspace_id = bento_workspace());
SELECT bento_guard();
