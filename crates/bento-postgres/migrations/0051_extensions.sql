-- The extensions an admin added to a workspace (#284), as their manifest was last read.
CREATE TABLE extensions (
    id           UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    -- The URL of its manifest: its OAuth client id.
    client_id    TEXT NOT NULL,
    name         TEXT NOT NULL CHECK (name <> ''),
    site         TEXT NOT NULL,
    version      TEXT NOT NULL,
    actions      JSONB NOT NULL,
    -- What the manifest asks for, and what an admin approved of it: the rest waits.
    asked        TEXT[] NOT NULL,
    scopes       TEXT[] NOT NULL CHECK (scopes <@ asked),
    read_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- When it is read again. Pushed back by whoever takes it, so that one server does.
    next_read_at TIMESTAMPTZ NOT NULL DEFAULT now() + interval '1 day',
    -- Why the last reading was not taken. NULL: it was.
    problem      TEXT,
    UNIQUE (workspace_id, client_id)
);
CREATE INDEX extensions_next_read_at ON extensions(next_read_at);
