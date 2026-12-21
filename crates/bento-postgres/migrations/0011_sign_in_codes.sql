-- Sign-in with a provider from the desktop app (#120).

-- What the browser brings back to the app, for it to open its session. Deleted when used, and gone in a minute.
CREATE TABLE sign_in_codes (
    code_hash  TEXT PRIMARY KEY,
    user_id    UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- The hash of the secret the app kept: without it, the code opens nothing.
    challenge  TEXT NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX sign_in_codes_user_id ON sign_in_codes(user_id);
