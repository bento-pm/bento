-- What lives outside Bento, attached to an issue or to one of its sessions (#185): a merge request, a pipeline, a page.
ALTER TABLE attachments ADD UNIQUE (issue_id, id);
ALTER TABLE agent_sessions ADD UNIQUE (issue_id, id);

CREATE TABLE external_links (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    issue_id      UUID NOT NULL,
    session_id    UUID,
    kind          TEXT NOT NULL CHECK (kind IN ('merge_request', 'issue', 'pipeline', 'page')),
    provider      TEXT NOT NULL CHECK (provider IN ('github', 'gitlab', 'forgejo', 'vitrine', 'other')),
    url           TEXT NOT NULL CHECK (url <> ''),
    title         TEXT,
    state         TEXT CHECK (state IN ('open', 'draft', 'merged', 'closed')),
    ci_status     TEXT NOT NULL DEFAULT 'none'
                  CHECK (ci_status IN ('none', 'pending', 'running', 'success', 'failure', 'canceled')),
    ci_url        TEXT,
    -- The diff of a merge request, the capture of a page: one of the issue's attachments.
    attachment_id UUID,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (issue_id, url),
    CHECK (kind <> 'page' OR state IS NULL),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (issue_id, session_id) REFERENCES agent_sessions(issue_id, id) ON DELETE SET NULL (session_id),
    FOREIGN KEY (issue_id, attachment_id) REFERENCES attachments(issue_id, id) ON DELETE SET NULL (attachment_id)
);
CREATE INDEX external_links_session_id ON external_links(session_id) WHERE session_id IS NOT NULL;
CREATE INDEX external_links_attachment_id ON external_links(attachment_id) WHERE attachment_id IS NOT NULL;

-- A session's pull request was a column of its own: it becomes its first link.
INSERT INTO external_links (id, workspace_id, issue_id, session_id, kind, provider, url, updated_at)
SELECT DISTINCT ON (issue_id, pull_request) gen_random_uuid(), workspace_id, issue_id, id, 'merge_request',
       CASE WHEN pull_request LIKE 'https://github.com/%' THEN 'github'
            WHEN pull_request LIKE 'https://gitlab.com/%' THEN 'gitlab' ELSE 'other' END,
       pull_request, coalesce(ended_at, updated_at)
FROM agent_sessions WHERE pull_request IS NOT NULL AND pull_request <> ''
ORDER BY issue_id, pull_request, created_at DESC;

-- Where an issue is on a forge: sync finds the Bento issue behind a forge issue by it.
CREATE TABLE issue_external_refs (
    issue_id     UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    provider     TEXT NOT NULL CHECK (provider IN ('github', 'gitlab', 'forgejo', 'vitrine', 'other')),
    repository   TEXT NOT NULL CHECK (repository <> ''),
    number       BIGINT NOT NULL CHECK (number > 0),
    UNIQUE (workspace_id, provider, repository, number),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE
);

-- Forges and page hosts on a domain of their own, which a URL alone does not tell.
CREATE TABLE workspace_forges (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    host         TEXT NOT NULL CHECK (host <> '' AND host = lower(host)),
    provider     TEXT NOT NULL CHECK (provider IN ('github', 'gitlab', 'forgejo', 'vitrine')),
    PRIMARY KEY (workspace_id, host)
);
