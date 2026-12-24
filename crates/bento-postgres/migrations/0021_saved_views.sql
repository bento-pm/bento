-- Saved views (#61): a named filter over the issues of a team, personal or shared with whoever sees the team.

CREATE TABLE saved_views (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    team_id       UUID NOT NULL,
    owner_id      UUID NOT NULL,
    name          TEXT NOT NULL CHECK (name <> '' AND length(name) <= 64),
    shared        BOOLEAN NOT NULL DEFAULT FALSE,
    -- The API's ViewFilter, checked by the server: a new field of it needs no migration.
    filter        JSONB NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(filter) = 'object'),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, owner_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX saved_views_owner ON saved_views (workspace_id, owner_id);
CREATE INDEX saved_views_team ON saved_views (team_id) WHERE shared;
