CREATE TABLE workspaces (
    id         UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    name       TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    url_key    TEXT NOT NULL UNIQUE CHECK (url_key ~ '^[a-z0-9][a-z0-9-]{1,31}$'),
    color      TEXT NOT NULL DEFAULT 'indigo',
    -- Optional uploaded logo: object key in the file storage (src/storage.rs) and its sniffed type.
    icon_key   TEXT,
    icon_type  TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE workspace_members (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_id      UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role         TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    joined_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id)
);
CREATE INDEX workspace_members_user ON workspace_members(user_id);

ALTER TABLE users ADD COLUMN current_workspace_id UUID REFERENCES workspaces(id) ON DELETE SET NULL;

-- Existing installs: one workspace holding every existing user, admins stay admins.
INSERT INTO workspaces (name, url_key) SELECT 'Bento', 'bento' WHERE EXISTS (SELECT 1 FROM users);
INSERT INTO workspace_members (workspace_id, user_id, role)
    SELECT w.id, u.id, CASE WHEN u.is_admin THEN 'admin' ELSE 'member' END
    FROM users u CROSS JOIN workspaces w;
UPDATE users SET current_workspace_id = (SELECT id FROM workspaces LIMIT 1);
