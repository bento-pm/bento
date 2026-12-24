-- Who else the owner of an agent session, or an admin, invited to answer it (#192, ADR-0015).
CREATE TABLE agent_session_answerers (
    workspace_id UUID NOT NULL,
    session_id   UUID NOT NULL,
    member_id    UUID NOT NULL,
    PRIMARY KEY (session_id, member_id),
    FOREIGN KEY (session_id) REFERENCES agent_sessions(id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);

