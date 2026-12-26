-- Open sign-up (#246): who asks gives a name, an email and a password; the account is made only once the link sent
-- to that email is opened. Asking again replaces the earlier link.
CREATE TABLE sign_ups (
    token_hash    TEXT PRIMARY KEY,
    email         TEXT NOT NULL UNIQUE,
    name          TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    expires_at    TIMESTAMPTZ NOT NULL
);
CREATE INDEX sign_ups_expires_at ON sign_ups (expires_at);

-- Who signs up with an email at one of these domains joins the workspace as a member.
ALTER TABLE workspaces ADD COLUMN join_domains TEXT[] NOT NULL DEFAULT '{}';
