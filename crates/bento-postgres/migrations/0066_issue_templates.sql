-- What new issues start as (#405, ADR-0053): of a team, or of the whole workspace when it has none.
CREATE TABLE issue_templates (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    team_id       UUID,
    name          TEXT NOT NULL CHECK (name <> '' AND length(name) <= 255),
    title         TEXT NOT NULL CHECK (title <> '' AND length(title) <= 255),
    description   TEXT NOT NULL DEFAULT '',
    priority      SMALLINT NOT NULL DEFAULT 0 CHECK (priority BETWEEN 0 AND 4),
    -- They may have left since: whoever reads it checks.
    assignee_id   UUID,
    criteria      TEXT[] NOT NULL DEFAULT '{}',
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, assignee_id) REFERENCES workspace_members(workspace_id, id)
);
CREATE INDEX issue_templates_team ON issue_templates (team_id);

CREATE TABLE issue_template_labels (
    workspace_id  UUID NOT NULL,
    template_id   UUID NOT NULL,
    label_id      UUID NOT NULL,
    PRIMARY KEY (template_id, label_id),
    FOREIGN KEY (workspace_id, template_id) REFERENCES issue_templates(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, label_id) REFERENCES labels(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX issue_template_labels_label ON issue_template_labels (label_id);

-- The one its new issues start from: its own, or one of the workspace.
ALTER TABLE teams ADD COLUMN default_template_id UUID;
ALTER TABLE teams ADD FOREIGN KEY (workspace_id, default_template_id)
    REFERENCES issue_templates(workspace_id, id) ON DELETE SET NULL (default_template_id);
CREATE INDEX teams_default_template ON teams (default_template_id) WHERE default_template_id IS NOT NULL;

ALTER TABLE issue_templates ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON issue_templates USING (workspace_id = bento_workspace());
ALTER TABLE issue_template_labels ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON issue_template_labels USING (workspace_id = bento_workspace());
SELECT bento_guard();
