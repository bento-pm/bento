-- People change their password and their email, and sign in with a second factor (ADR-0060).

-- A code from an app on their phone, asked after the password. Not on until a first code was typed.
CREATE TABLE two_factor (
    user_id         UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    -- Sealed with `server.instance_key`.
    secret          BYTEA NOT NULL,
    enabled         BOOLEAN NOT NULL DEFAULT FALSE,
    -- The 30 seconds of the last code used: none works twice.
    last_step       BIGINT NOT NULL DEFAULT 0,
    -- Hashes of the recovery codes left.
    recovery_hashes TEXT[] NOT NULL DEFAULT '{}'
);

-- A new email waits for its link to be opened by the account that asked. Asking again replaces the earlier link.
CREATE TABLE email_changes (
    user_id    UUID PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT NOT NULL UNIQUE,
    email      TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);
