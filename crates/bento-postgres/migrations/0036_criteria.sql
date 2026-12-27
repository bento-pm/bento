-- What must be true for an issue to be done, one line each (#302): what an agent's work is judged by.
CREATE TABLE issue_criteria (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    issue_id      UUID NOT NULL,
    position      SMALLINT NOT NULL,
    text          TEXT NOT NULL CHECK (text <> '' AND length(text) <= 500),
    -- Who worded it last. NULL: a scheduled tick of a recurring task.
    author_id     UUID,
    UNIQUE (issue_id, id),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, author_id) REFERENCES workspace_members(workspace_id, id)
);

ALTER TABLE recurring_tasks ADD COLUMN criteria TEXT[] NOT NULL DEFAULT '{}';
