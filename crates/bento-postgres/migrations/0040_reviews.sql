-- What people decided on a merge request, at one of its commits (#306). Never updated: a new one takes its place.
CREATE TABLE reviews (
    id           UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    issue_id     UUID NOT NULL,
    -- Of the link, which may be taken off the issue: the decision stays.
    url          TEXT NOT NULL CHECK (url <> ''),
    session_id   UUID,
    head         TEXT NOT NULL CHECK (head <> ''),
    author_id    UUID NOT NULL,
    verdict      TEXT NOT NULL CHECK (verdict IN ('approved', 'changes_requested')),
    text         TEXT NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Which came last: written while the issue is locked, unlike the time, which is when the transaction began.
    seq          BIGINT GENERATED ALWAYS AS IDENTITY,
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (issue_id, session_id) REFERENCES agent_sessions(issue_id, id) ON DELETE SET NULL (session_id),
    FOREIGN KEY (workspace_id, author_id) REFERENCES workspace_members(workspace_id, id)
);
CREATE INDEX reviews_issue_id ON reviews(issue_id, url, seq);
CREATE INDEX reviews_session_id ON reviews(session_id) WHERE session_id IS NOT NULL;

CREATE TABLE review_notes (
    review_id UUID NOT NULL REFERENCES reviews(id) ON DELETE CASCADE,
    position  INTEGER NOT NULL,
    path      TEXT NOT NULL CHECK (path <> ''),
    line      INTEGER NOT NULL CHECK (line > 0),
    side      TEXT NOT NULL CHECK (side IN ('old', 'new')),
    text      TEXT NOT NULL CHECK (text <> ''),
    PRIMARY KEY (review_id, position)
);
