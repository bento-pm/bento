-- Recurring tasks (#151): an issue that comes back on a schedule, once per project of a team. The scheduler (#152)
-- takes the due ones and fires them.

CREATE TABLE recurring_tasks (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    team_id       UUID NOT NULL,
    name          TEXT NOT NULL CHECK (name <> '' AND length(name) <= 255),
    -- The template of its issues.
    title         TEXT NOT NULL CHECK (title <> '' AND length(title) <= 255),
    description   TEXT NOT NULL DEFAULT '',
    priority      SMALLINT NOT NULL DEFAULT 0 CHECK (priority BETWEEN 0 AND 4),
    assignee_id   UUID,
    -- 5 fields, read in the IANA zone `time_zone`: checked by the application.
    cron          TEXT NOT NULL,
    time_zone     TEXT NOT NULL,
    paused        BOOLEAN NOT NULL DEFAULT FALSE,
    next_run_at   TIMESTAMPTZ,
    -- Until when the server that took it fires it alone.
    lease_until   TIMESTAMPTZ,
    created_by    UUID NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (paused = (next_run_at IS NULL)),
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, assignee_id) REFERENCES workspace_members(workspace_id, id),
    FOREIGN KEY (workspace_id, created_by) REFERENCES workspace_members(workspace_id, id)
);
CREATE INDEX recurring_tasks_team ON recurring_tasks (team_id);
-- What the scheduler looks for.
CREATE INDEX recurring_tasks_due ON recurring_tasks (next_run_at) WHERE NOT paused;

-- The projects it covers. None: all those of its team.
CREATE TABLE recurring_task_projects (
    workspace_id  UUID NOT NULL,
    task_id       UUID NOT NULL,
    project_id    UUID NOT NULL,
    PRIMARY KEY (task_id, project_id),
    FOREIGN KEY (workspace_id, task_id) REFERENCES recurring_tasks(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects(workspace_id, id) ON DELETE CASCADE
);

CREATE TABLE recurring_task_labels (
    workspace_id  UUID NOT NULL,
    task_id       UUID NOT NULL,
    label_id      UUID NOT NULL,
    PRIMARY KEY (task_id, label_id),
    FOREIGN KEY (workspace_id, task_id) REFERENCES recurring_tasks(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, label_id) REFERENCES labels(workspace_id, id) ON DELETE CASCADE
);

CREATE TABLE recurring_task_subscribers (
    workspace_id  UUID NOT NULL,
    task_id       UUID NOT NULL,
    member_id     UUID NOT NULL,
    PRIMARY KEY (task_id, member_id),
    FOREIGN KEY (workspace_id, task_id) REFERENCES recurring_tasks(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id)
);

-- The occurrences of a task: whether the last one in a project is still open.
ALTER TABLE issues ADD COLUMN recurring_task_id UUID REFERENCES recurring_tasks(id) ON DELETE SET NULL;
CREATE INDEX issues_recurring_task ON issues (recurring_task_id, project_id) WHERE recurring_task_id IS NOT NULL;
