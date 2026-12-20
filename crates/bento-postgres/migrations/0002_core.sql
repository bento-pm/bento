-- Core multi-tenant schema. A tenant is a workspace (ADR-0003).
-- Business rows carry workspace_id, and foreign keys between them are composite
-- (workspace_id, ...): the database refuses a link between two tenants.
-- Ids are UUIDv7 made by the application. Deleting a user-facing row sets deleted_at.

CREATE EXTENSION IF NOT EXISTS btree_gist;

-- Tenants and people ---------------------------------------------------------

CREATE TABLE workspaces (
    id          UUID PRIMARY KEY,
    slug        TEXT NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9]([a-z0-9-]{0,46}[a-z0-9])?$'),
    name        TEXT NOT NULL CHECK (name <> ''),
    -- Last number given out in change_log. Bumped in the transaction that writes the change.
    change_seq  BIGINT NOT NULL DEFAULT 0,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at  TIMESTAMPTZ
);

-- Whoever can act in a workspace: a person, an AI agent or an integration.
CREATE TABLE members (
    id              UUID PRIMARY KEY,
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    kind            TEXT NOT NULL CHECK (kind IN ('user', 'agent', 'integration')),
    user_id         UUID REFERENCES users(id) ON DELETE RESTRICT,
    -- Agents and integrations only: a person's name lives in users.
    name            TEXT CHECK (name <> ''),
    role            TEXT NOT NULL CHECK (role IN ('owner', 'admin', 'member', 'guest')),
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deactivated_at  TIMESTAMPTZ,
    CHECK ((kind = 'user') = (user_id IS NOT NULL)),
    CHECK ((kind = 'user') = (name IS NULL)),
    UNIQUE (workspace_id, id),
    UNIQUE (workspace_id, user_id)
);
CREATE INDEX members_user_id ON members(user_id);

CREATE TABLE invitations (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    email         TEXT NOT NULL CHECK (email = lower(email)),
    role          TEXT NOT NULL CHECK (role IN ('admin', 'member', 'guest')),
    -- sha256, like sessions.token_hash.
    token_hash    TEXT NOT NULL UNIQUE,
    invited_by    UUID NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at    TIMESTAMPTZ NOT NULL,
    accepted_at   TIMESTAMPTZ,
    FOREIGN KEY (workspace_id, invited_by) REFERENCES members(workspace_id, id)
);
CREATE UNIQUE INDEX invitations_pending ON invitations(workspace_id, email) WHERE accepted_at IS NULL;

-- Teams ----------------------------------------------------------------------

CREATE TABLE teams (
    id                 UUID PRIMARY KEY,
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- The ENG of ENG-123.
    key                TEXT NOT NULL CHECK (key ~ '^[A-Z][A-Z0-9]{0,6}$'),
    name               TEXT NOT NULL CHECK (name <> ''),
    private            BOOLEAN NOT NULL DEFAULT FALSE,
    next_issue_number  BIGINT NOT NULL DEFAULT 1,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at         TIMESTAMPTZ,
    UNIQUE (workspace_id, id),
    UNIQUE (workspace_id, key)
);

CREATE TABLE team_members (
    workspace_id  UUID NOT NULL,
    team_id       UUID NOT NULL,
    member_id     UUID NOT NULL,
    PRIMARY KEY (team_id, member_id),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, member_id) REFERENCES members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX team_members_member_id ON team_members(member_id);

-- Teams rename states freely; cycles and statistics only read the category.
CREATE TABLE workflow_states (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL,
    team_id       UUID NOT NULL,
    name          TEXT NOT NULL CHECK (name <> ''),
    category      TEXT NOT NULL CHECK (category IN ('backlog', 'unstarted', 'started', 'completed', 'canceled')),
    color         TEXT NOT NULL CHECK (color ~ '^#[0-9a-f]{6}$'),
    position      INTEGER NOT NULL,
    UNIQUE (team_id, id),
    UNIQUE (team_id, name),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE
);

-- A group is exclusive: an issue holds at most one label of it (checked by the application).
CREATE TABLE label_groups (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- NULL: shared by the whole workspace.
    team_id       UUID,
    name          TEXT NOT NULL CHECK (name <> ''),
    UNIQUE (workspace_id, id),
    UNIQUE NULLS NOT DISTINCT (workspace_id, team_id, name),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE
);

CREATE TABLE labels (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- NULL: shared by the whole workspace.
    team_id       UUID,
    group_id      UUID,
    name          TEXT NOT NULL CHECK (name <> ''),
    color         TEXT NOT NULL CHECK (color ~ '^#[0-9a-f]{6}$'),
    UNIQUE (workspace_id, id),
    UNIQUE NULLS NOT DISTINCT (workspace_id, team_id, name),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, group_id) REFERENCES label_groups(workspace_id, id) ON DELETE SET NULL (group_id)
);

-- Collaborative text (ADR-0005) ----------------------------------------------

CREATE TABLE documents (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- yrs state with every update up to compacted_seq merged in.
    state         BYTEA NOT NULL,
    compacted_seq BIGINT NOT NULL DEFAULT 0,
    last_seq      BIGINT NOT NULL DEFAULT 0,
    -- The text after last_seq, for search and the API.
    markdown      TEXT NOT NULL DEFAULT '',
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, id)
);

CREATE TABLE document_updates (
    workspace_id  UUID NOT NULL,
    document_id   UUID NOT NULL,
    seq           BIGINT NOT NULL,
    data          BYTEA NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, seq),
    FOREIGN KEY (workspace_id, document_id) REFERENCES documents(workspace_id, id) ON DELETE CASCADE
);

-- Projects and cycles --------------------------------------------------------

CREATE TABLE projects (
    id              UUID PRIMARY KEY,
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name            TEXT NOT NULL CHECK (name <> ''),
    description_id  UUID NOT NULL UNIQUE,
    status          TEXT NOT NULL DEFAULT 'backlog'
                    CHECK (status IN ('backlog', 'planned', 'started', 'paused', 'completed', 'canceled')),
    lead_id         UUID,
    start_date      DATE,
    target_date     DATE,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at      TIMESTAMPTZ,
    CHECK (target_date >= start_date),
    UNIQUE (workspace_id, id),
    FOREIGN KEY (workspace_id, description_id) REFERENCES documents(workspace_id, id),
    FOREIGN KEY (workspace_id, lead_id) REFERENCES members(workspace_id, id)
);

CREATE TABLE project_teams (
    workspace_id  UUID NOT NULL,
    project_id    UUID NOT NULL,
    team_id       UUID NOT NULL,
    PRIMARY KEY (project_id, team_id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX project_teams_team_id ON project_teams(team_id);

CREATE TABLE project_milestones (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL,
    project_id    UUID NOT NULL,
    name          TEXT NOT NULL CHECK (name <> ''),
    target_date   DATE,
    position      INTEGER NOT NULL,
    UNIQUE (project_id, id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects(workspace_id, id) ON DELETE CASCADE
);

CREATE TABLE cycles (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL,
    team_id       UUID NOT NULL,
    number        INTEGER NOT NULL,
    name          TEXT CHECK (name <> ''),
    starts_at     TIMESTAMPTZ NOT NULL,
    ends_at       TIMESTAMPTZ NOT NULL,
    CHECK (ends_at > starts_at),
    UNIQUE (team_id, id),
    UNIQUE (team_id, number),
    CONSTRAINT cycles_no_overlap EXCLUDE USING gist (team_id WITH =, tstzrange(starts_at, ends_at) WITH &&),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE
);

-- Issues ---------------------------------------------------------------------

CREATE TABLE issues (
    id              UUID PRIMARY KEY,
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    team_id         UUID NOT NULL,
    number          BIGINT NOT NULL,
    title           TEXT NOT NULL CHECK (title <> ''),
    description_id  UUID NOT NULL UNIQUE,
    state_id        UUID NOT NULL,
    -- 0 none, 1 urgent, 2 high, 3 medium, 4 low.
    priority        SMALLINT NOT NULL DEFAULT 0 CHECK (priority BETWEEN 0 AND 4),
    estimate        SMALLINT CHECK (estimate >= 0),
    due_date        DATE,
    creator_id      UUID NOT NULL,
    assignee_id     UUID,
    -- No loop in the parent chain: checked by the application.
    parent_id       UUID CHECK (parent_id <> id),
    project_id      UUID,
    milestone_id    UUID,
    cycle_id        UUID,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    started_at      TIMESTAMPTZ,
    completed_at    TIMESTAMPTZ,
    canceled_at     TIMESTAMPTZ,
    deleted_at      TIMESTAMPTZ,
    CHECK (milestone_id IS NULL OR project_id IS NOT NULL),
    UNIQUE (workspace_id, id),
    UNIQUE (team_id, number),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id),
    FOREIGN KEY (workspace_id, description_id) REFERENCES documents(workspace_id, id),
    -- A state or a cycle of another team is refused.
    FOREIGN KEY (team_id, state_id) REFERENCES workflow_states(team_id, id),
    FOREIGN KEY (team_id, cycle_id) REFERENCES cycles(team_id, id) ON DELETE SET NULL (cycle_id),
    FOREIGN KEY (workspace_id, creator_id) REFERENCES members(workspace_id, id),
    FOREIGN KEY (workspace_id, assignee_id) REFERENCES members(workspace_id, id),
    FOREIGN KEY (workspace_id, parent_id) REFERENCES issues(workspace_id, id) ON DELETE SET NULL (parent_id),
    FOREIGN KEY (workspace_id, project_id) REFERENCES projects(workspace_id, id),
    FOREIGN KEY (project_id, milestone_id) REFERENCES project_milestones(project_id, id) ON DELETE SET NULL (milestone_id)
);
CREATE INDEX issues_team_state ON issues(team_id, state_id) WHERE deleted_at IS NULL;
CREATE INDEX issues_assignee ON issues(workspace_id, assignee_id) WHERE deleted_at IS NULL;
CREATE INDEX issues_creator ON issues(workspace_id, creator_id) WHERE deleted_at IS NULL;
CREATE INDEX issues_parent ON issues(parent_id) WHERE parent_id IS NOT NULL;
CREATE INDEX issues_project ON issues(project_id) WHERE project_id IS NOT NULL;
CREATE INDEX issues_cycle ON issues(cycle_id) WHERE cycle_id IS NOT NULL;
CREATE INDEX issues_trash ON issues(deleted_at) WHERE deleted_at IS NOT NULL;

-- Identifiers an issue had before it changed team, or before its team changed key.
CREATE TABLE issue_aliases (
    workspace_id  UUID NOT NULL,
    team_key      TEXT NOT NULL,
    number        BIGINT NOT NULL,
    issue_id      UUID NOT NULL,
    PRIMARY KEY (workspace_id, team_key, number),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX issue_aliases_issue_id ON issue_aliases(issue_id);

-- "relates" goes both ways: the pair is stored once, smallest id first.
CREATE TABLE issue_relations (
    workspace_id  UUID NOT NULL,
    issue_id      UUID NOT NULL,
    related_id    UUID NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('blocks', 'relates', 'duplicates')),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (issue_id, related_id, kind),
    CHECK (issue_id <> related_id),
    CHECK (kind <> 'relates' OR issue_id < related_id),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, related_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX issue_relations_related_id ON issue_relations(related_id);

CREATE TABLE issue_labels (
    workspace_id  UUID NOT NULL,
    issue_id      UUID NOT NULL,
    label_id      UUID NOT NULL,
    PRIMARY KEY (issue_id, label_id),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, label_id) REFERENCES labels(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX issue_labels_label_id ON issue_labels(label_id);

CREATE TABLE comments (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL,
    issue_id      UUID NOT NULL,
    parent_id     UUID,
    author_id     UUID NOT NULL,
    body          TEXT NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    edited_at     TIMESTAMPTZ,
    deleted_at    TIMESTAMPTZ,
    UNIQUE (issue_id, id),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (issue_id, parent_id) REFERENCES comments(issue_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, author_id) REFERENCES members(workspace_id, id)
);

-- The bytes are in the blob store, under <workspace_id>/<id>.
CREATE TABLE attachments (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL,
    issue_id      UUID NOT NULL,
    comment_id    UUID,
    file_name     TEXT NOT NULL CHECK (file_name <> ''),
    content_type  TEXT NOT NULL,
    size_bytes    BIGINT NOT NULL CHECK (size_bytes >= 0),
    uploaded_by   UUID NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (issue_id, comment_id) REFERENCES comments(issue_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, uploaded_by) REFERENCES members(workspace_id, id)
);
CREATE INDEX attachments_issue_id ON attachments(issue_id);

-- Agents and integrations ----------------------------------------------------

-- One run of an agent on an issue. Its steps are rows of events.
CREATE TABLE agent_sessions (
    id             UUID PRIMARY KEY,
    workspace_id   UUID NOT NULL,
    issue_id       UUID NOT NULL,
    agent_id       UUID NOT NULL,
    started_by     UUID NOT NULL,
    status         TEXT NOT NULL DEFAULT 'pending'
                   CHECK (status IN ('pending', 'running', 'waiting', 'succeeded', 'failed', 'canceled')),
    external_url   TEXT,
    input_tokens   BIGINT NOT NULL DEFAULT 0,
    output_tokens  BIGINT NOT NULL DEFAULT 0,
    -- Millionths of a US dollar.
    cost_micros    BIGINT NOT NULL DEFAULT 0,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    ended_at       TIMESTAMPTZ,
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE,
    FOREIGN KEY (workspace_id, agent_id) REFERENCES members(workspace_id, id),
    FOREIGN KEY (workspace_id, started_by) REFERENCES members(workspace_id, id)
);
CREATE INDEX agent_sessions_issue_id ON agent_sessions(issue_id);

CREATE TABLE api_keys (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL,
    -- The key acts as this member.
    member_id     UUID NOT NULL,
    name          TEXT NOT NULL CHECK (name <> ''),
    token_hash    TEXT NOT NULL UNIQUE,
    scopes        TEXT[] NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at    TIMESTAMPTZ,
    last_used_at  TIMESTAMPTZ,
    revoked_at    TIMESTAMPTZ,
    FOREIGN KEY (workspace_id, member_id) REFERENCES members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX api_keys_workspace_id ON api_keys(workspace_id);

CREATE TABLE webhooks (
    id             UUID PRIMARY KEY,
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    url            TEXT NOT NULL CHECK (url ~ '^https?://'),
    -- Needed in clear to sign a delivery, so encrypted and not hashed.
    sealed_secret  BYTEA NOT NULL,
    event_names    TEXT[] NOT NULL,
    enabled        BOOLEAN NOT NULL DEFAULT TRUE,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX webhooks_workspace_id ON webhooks(workspace_id);

-- Logs (ADR-0004) ------------------------------------------------------------

-- What clients replay to catch up. Purged after a few weeks.
CREATE TABLE change_log (
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    seq           BIGINT NOT NULL,
    entity        TEXT NOT NULL,
    entity_id     UUID NOT NULL,
    op            TEXT NOT NULL CHECK (op IN ('upsert', 'delete')),
    payload       JSONB NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, seq)
);
CREATE INDEX change_log_created_at ON change_log(created_at);

-- Activity, audit, agent steps and statistics. No foreign key: rows outlive what they
-- describe, and this table is the one meant to move to another database.
CREATE TABLE events (
    id            UUID PRIMARY KEY,
    -- NULL: an event of the instance, such as a failed login.
    workspace_id  UUID,
    occurred_at   TIMESTAMPTZ NOT NULL,
    name          TEXT NOT NULL CHECK (name <> ''),
    actor_id      UUID,
    subject_kind  TEXT NOT NULL,
    subject_id    UUID NOT NULL,
    payload       JSONB NOT NULL
);
CREATE INDEX events_subject ON events(workspace_id, subject_id, id);
CREATE INDEX events_occurred_at ON events(occurred_at);
