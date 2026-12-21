-- Projects and their milestones (#31, #32). The tables come from 0004; this adds what the pages show.

ALTER TABLE projects
    ADD COLUMN summary     TEXT NOT NULL DEFAULT '' CHECK (length(summary) <= 255),
    ADD COLUMN color       TEXT NOT NULL DEFAULT '#5e6ad2' CHECK (color ~ '^#[0-9a-f]{6}$'),
    ADD COLUMN creator_id  UUID,
    ADD COLUMN started_at  TIMESTAMPTZ,
    ADD COLUMN completed_at TIMESTAMPTZ,
    ADD COLUMN canceled_at TIMESTAMPTZ,
    ADD CONSTRAINT projects_name_length CHECK (length(name) <= 255),
    ADD CONSTRAINT projects_creator FOREIGN KEY (workspace_id, creator_id) REFERENCES workspace_members(workspace_id, id);
CREATE INDEX projects_workspace ON projects (workspace_id) WHERE deleted_at IS NULL;

ALTER TABLE project_milestones
    ADD COLUMN created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ADD CONSTRAINT project_milestones_name_length CHECK (length(name) <= 255);
CREATE INDEX project_milestones_project ON project_milestones (project_id, position);

-- What a project page counts: the issues of a project, and of each milestone.
CREATE INDEX issues_milestone ON issues (milestone_id) WHERE milestone_id IS NOT NULL;
