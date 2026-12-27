-- Which commit a merge request is at, and which ones it brought (#304): opaque texts, that any integration may write.
ALTER TABLE external_links
    ADD COLUMN head TEXT,
    -- Too many to keep: only the one it was merged as is.
    ADD COLUMN commits_partial BOOLEAN NOT NULL DEFAULT false;

CREATE TABLE link_commits (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    link_id      UUID NOT NULL REFERENCES external_links(id) ON DELETE CASCADE,
    sha          TEXT NOT NULL CHECK (sha <> ''),
    PRIMARY KEY (link_id, sha)
);
CREATE INDEX link_commits_sha ON link_commits(workspace_id, sha);
