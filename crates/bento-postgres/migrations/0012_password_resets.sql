-- Forgotten passwords (#124).

-- The links sent by email to choose a new password. Deleted when used, and gone in 30 minutes.
CREATE TABLE password_resets (
    token_hash TEXT PRIMARY KEY,
    user_id    UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX password_resets_user_id ON password_resets(user_id);
