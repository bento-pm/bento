-- A first sign-in with a provider that has to ask before it takes an existing account (ADR-0008). Only made once a
-- provider vouched for someone. The browser holds the token, in a cookie.
CREATE TABLE pending_links (
    token_hash  TEXT PRIMARY KEY,
    provider_id UUID NOT NULL REFERENCES identity_providers(id) ON DELETE CASCADE,
    subject     TEXT NOT NULL,
    email       TEXT NOT NULL,
    name        TEXT NOT NULL,
    asks        TEXT NOT NULL CHECK (asks IN ('agreement', 'password')),
    -- Where the sign-in ends: the desktop app, or a page of this site.
    port        INTEGER,
    challenge   TEXT,
    next        TEXT,
    expires_at  TIMESTAMPTZ NOT NULL,
    CHECK ((port IS NULL) = (challenge IS NULL))
);
CREATE INDEX pending_links_provider_id ON pending_links(provider_id);
