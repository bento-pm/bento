-- What was decided while an agent worked, and why (#316): kept when the events are purged (ADR-0037).
CREATE TABLE session_decisions (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    issue_id     UUID NOT NULL,
    session_id   UUID NOT NULL,
    what         TEXT NOT NULL CHECK (what <> ''),
    -- The agent's own have a reason. An answer has the question, and who gave it.
    why          TEXT CHECK (why <> ''),
    instead_of   TEXT CHECK (instead_of <> ''),
    question     TEXT,
    answered_by  UUID,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((why IS NULL) = (answered_by IS NOT NULL)),
    FOREIGN KEY (issue_id, session_id) REFERENCES agent_sessions(issue_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, answered_by) REFERENCES workspace_members(workspace_id, id)
);
CREATE INDEX session_decisions_session_id ON session_decisions(session_id, id);
