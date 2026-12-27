-- What a run says of each criterion of its issue (#303): the agent's word, on one commit, for one wording.
CREATE TABLE session_evidence (
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    issue_id       UUID NOT NULL,
    session_id     UUID NOT NULL,
    -- Not a foreign key: the proof outlives a criterion taken off.
    criterion_id   UUID NOT NULL,
    -- As the criterion was worded.
    criterion      TEXT NOT NULL CHECK (criterion <> ''),
    result         TEXT NOT NULL CHECK (result IN ('met', 'not_met', 'not_checked')),
    kind           TEXT NOT NULL CHECK (kind IN ('test', 'capture', 'page', 'output', 'note')),
    text           TEXT NOT NULL CHECK (octet_length(text) <= 4096),
    attachment_id  UUID,
    url            TEXT,
    head           TEXT,
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (session_id, criterion_id),
    FOREIGN KEY (issue_id, session_id) REFERENCES agent_sessions(issue_id, id) ON DELETE CASCADE,
    FOREIGN KEY (issue_id, attachment_id) REFERENCES attachments(issue_id, id) ON DELETE SET NULL (attachment_id)
);
CREATE INDEX session_evidence_attachment_id ON session_evidence(attachment_id) WHERE attachment_id IS NOT NULL;
