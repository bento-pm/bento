-- Initiatives (#62): goals above projects. A project is in one at most.
CREATE TABLE initiatives (
    id              UUID PRIMARY KEY,
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name            TEXT NOT NULL CHECK (name <> ''),
    description_id  UUID NOT NULL UNIQUE,
    status          TEXT NOT NULL DEFAULT 'planned' CHECK (status IN ('planned', 'active', 'completed', 'canceled')),
    owner_id        UUID,
    target_date     DATE,
    creator_id      UUID,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, description_id) REFERENCES documents(workspace_id, id),
    FOREIGN KEY (workspace_id, owner_id) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (owner_id),
    FOREIGN KEY (workspace_id, creator_id) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (creator_id)
);

ALTER TABLE projects ADD COLUMN initiative_id UUID,
    ADD FOREIGN KEY (workspace_id, initiative_id) REFERENCES initiatives(workspace_id, id) ON DELETE SET NULL (initiative_id);
CREATE INDEX projects_initiative ON projects (initiative_id) WHERE initiative_id IS NOT NULL;

-- Workspace documents (#63): pages of their own, written as descriptions are (ADR-0005). One may belong to a project
-- or an initiative.
CREATE TABLE docs (
    id             UUID PRIMARY KEY,
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    title          TEXT NOT NULL CHECK (title <> ''),
    content_id     UUID NOT NULL UNIQUE,
    project_id     UUID,
    initiative_id  UUID,
    creator_id     UUID,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at     TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    CHECK (project_id IS NULL OR initiative_id IS NULL),
    FOREIGN KEY (workspace_id, content_id) REFERENCES documents(workspace_id, id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects(workspace_id, id) ON DELETE SET NULL (project_id),
    FOREIGN KEY (workspace_id, initiative_id) REFERENCES initiatives(workspace_id, id) ON DELETE SET NULL (initiative_id),
    FOREIGN KEY (workspace_id, creator_id) REFERENCES workspace_members(workspace_id, id) ON DELETE SET NULL (creator_id)
);
CREATE INDEX docs_workspace ON docs (workspace_id, updated_at DESC) WHERE deleted_at IS NULL;
