-- Sign-in with OpenID Connect (#91).

-- client_secret is readable here, as the S3 secret is in instance_settings: the API never sends it back.
CREATE TABLE identity_providers (
    id              UUID PRIMARY KEY,
    name            TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64),
    issuer          TEXT NOT NULL CHECK (issuer <> ''),
    client_id       TEXT NOT NULL CHECK (client_id <> ''),
    client_secret   TEXT NOT NULL CHECK (client_secret <> ''),
    -- An account with the same email, when the provider verified it, is taken as theirs.
    link_by_email   BOOLEAN NOT NULL DEFAULT FALSE,
    -- Someone without an account gets one, in this workspace if there is one.
    create_accounts BOOLEAN NOT NULL DEFAULT FALSE,
    workspace_id    UUID REFERENCES workspaces(id) ON DELETE SET NULL,
    role            TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('admin', 'member', 'guest')),
    -- The accounts linked to its issuer no longer sign in with a password, but for instance admins.
    password_off    BOOLEAN NOT NULL DEFAULT FALSE,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX identity_providers_workspace ON identity_providers (workspace_id);

-- Who an account is at an issuer. It outlives the provider's settings: the same issuer added again finds them.
CREATE TABLE linked_identities (
    issuer     TEXT NOT NULL,
    subject    TEXT NOT NULL,
    user_id    UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (issuer, subject),
    -- An email given to someone else at the provider does not open the account of who had it before.
    UNIQUE (user_id, issuer)
);

-- NULL: the account was made by a provider, and has no password.
ALTER TABLE users ALTER COLUMN password_hash DROP NOT NULL;
