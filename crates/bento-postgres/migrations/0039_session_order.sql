-- What to do this time, and from where (#305): a run that goes on from an earlier one of the same issue.
ALTER TABLE agent_sessions
    ADD COLUMN instructions TEXT CHECK (octet_length(instructions) <= 16384),
    -- Where it starts. `branch` is the one it made.
    ADD COLUMN from_branch TEXT,
    ADD COLUMN follows_id UUID,
    ADD FOREIGN KEY (issue_id, follows_id) REFERENCES agent_sessions(issue_id, id) ON DELETE SET NULL (follows_id);
