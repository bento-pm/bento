-- Bento is the OAuth authorization server of its /mcp (#161, ADR-0013).

-- Clients that registered themselves (RFC 7591). One known by its metadata document has no row: it is read each time.
CREATE TABLE oauth_clients (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL CHECK (name <> ''),
    site           TEXT,
    redirect_uris  TEXT[] NOT NULL CHECK (cardinality(redirect_uris) > 0),
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- What a client asks for, while the person decides, then the code it gets. Gone when used, and in ten minutes.
CREATE TABLE oauth_requests (
    token_hash     TEXT PRIMARY KEY,
    client_id      TEXT NOT NULL,
    client_name    TEXT NOT NULL,
    client_site    TEXT,
    redirect_uri   TEXT NOT NULL,
    challenge      TEXT NOT NULL,
    state          TEXT,
    expires_at     TIMESTAMPTZ NOT NULL,
    -- Once allowed.
    code_hash      TEXT UNIQUE,
    workspace_id   UUID,
    member_id      UUID,
    writes         BOOLEAN,
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX oauth_requests_expires_at ON oauth_requests(expires_at);

-- An application a member let act as them, as a key would (ADR-0009).
CREATE TABLE oauth_grants (
    id             UUID PRIMARY KEY,
    workspace_id   UUID NOT NULL,
    member_id      UUID NOT NULL,
    client_id      TEXT NOT NULL,
    client_name    TEXT NOT NULL,
    client_site    TEXT,
    scopes         TEXT[] NOT NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at   TIMESTAMPTZ,
    revoked_at     TIMESTAMPTZ,
    FOREIGN KEY (workspace_id, member_id) REFERENCES workspace_members(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX oauth_grants_member ON oauth_grants(workspace_id, member_id);

-- Only their hashes. A traded refresh token stays, used: one that comes back revokes its grant.
CREATE TABLE oauth_tokens (
    token_hash     TEXT PRIMARY KEY,
    grant_id       UUID NOT NULL REFERENCES oauth_grants(id) ON DELETE CASCADE,
    kind           TEXT NOT NULL CHECK (kind IN ('access', 'refresh')),
    expires_at     TIMESTAMPTZ NOT NULL,
    used_at        TIMESTAMPTZ
);
CREATE INDEX oauth_tokens_grant_id ON oauth_tokens(grant_id);
