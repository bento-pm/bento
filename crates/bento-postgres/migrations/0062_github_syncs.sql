-- The repositories whose issues come into a project (ADR-0049), once or for good. One in a workspace for each: an issue
-- of GitHub is one issue of Bento. They stop with the app they are read with.
CREATE TABLE github_syncs (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES github_apps(workspace_id) ON DELETE CASCADE,
    project_id    UUID NOT NULL,
    -- Its new issues go there.
    team_id       UUID NOT NULL,
    -- `owner/name`, as GitHub writes it.
    repository    TEXT NOT NULL CHECK (repository <> ''),
    -- Who asked: what changes later is in their name.
    member_id     UUID NOT NULL,
    follow        BOOLEAN NOT NULL,
    status        TEXT NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'running', 'done', 'failed')),
    problem       TEXT,
    -- Issues on GitHub at the last reading of them all, when it said so.
    total         INTEGER,
    -- Issues and comments Bento could not keep, since it was asked for.
    skipped       INTEGER NOT NULL DEFAULT 0,
    -- What changed on GitHub since then is still to be read. NULL: everything is.
    read_since    TIMESTAMPTZ,
    read_at       TIMESTAMPTZ,
    -- NULL: nothing more to read.
    next_at       TIMESTAMPTZ DEFAULT now(),
    -- A server is reading it, and said so then.
    taken_at      TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
CREATE UNIQUE INDEX github_syncs_repository ON github_syncs (workspace_id, lower(repository));
CREATE INDEX github_syncs_due ON github_syncs (next_at) WHERE next_at IS NOT NULL;

-- What GitHub last said of each issue: only a field that changed there since is changed in Bento.
CREATE TABLE github_issues (
    issue_id      UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    title         TEXT NOT NULL,
    -- The MD5 of its description.
    description   TEXT NOT NULL,
    state         TEXT NOT NULL,
    labels        TEXT[] NOT NULL,
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE
);

-- Which comment of Bento one of GitHub is.
CREATE TABLE github_comments (
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    number        BIGINT NOT NULL,
    comment_id    UUID NOT NULL REFERENCES comments(id) ON DELETE CASCADE,
    updated_at    TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (workspace_id, number)
);
CREATE INDEX github_comments_comment ON github_comments (comment_id);

ALTER TABLE github_syncs ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON github_syncs USING (workspace_id = bento_workspace());
ALTER TABLE github_issues ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON github_issues USING (workspace_id = bento_workspace());
ALTER TABLE github_comments ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON github_comments USING (workspace_id = bento_workspace());
SELECT bento_guard();
