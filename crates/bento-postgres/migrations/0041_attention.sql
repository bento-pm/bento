-- The failures someone took out of what needs them (#307). The rest of that queue is worked out when it is read.
CREATE TABLE attention_dismissals (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    member_id    UUID NOT NULL,
    session_id   UUID NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
    dismissed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (member_id, session_id),
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX attention_dismissals_session_id ON attention_dismissals(session_id);
-- What waits, what failed, and what is open to review, in a workspace.
CREATE INDEX agent_sessions_attention ON agent_sessions(workspace_id, status) WHERE status IN ('waiting', 'failed');
CREATE INDEX external_links_open ON external_links(workspace_id) WHERE kind = 'merge_request' AND state = 'open';
