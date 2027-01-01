-- People see their open sessions and close them (#411, ADR-0059). The id is what is shown: the token's hash never is.
-- No address, and the browser only as a name. Those already open stay so, with what was not recorded left NULL: each
-- default comes after its column.
ALTER TABLE sessions
    ADD COLUMN id           UUID NOT NULL DEFAULT gen_random_uuid(),
    ADD COLUMN app          TEXT,
    ADD COLUMN system       TEXT,
    ADD COLUMN opened_at    TIMESTAMPTZ,
    ADD COLUMN last_used_at TIMESTAMPTZ;
ALTER TABLE sessions
    ALTER COLUMN opened_at SET DEFAULT now(),
    ALTER COLUMN last_used_at SET DEFAULT now();
CREATE UNIQUE INDEX sessions_id ON sessions (id);
