-- Cycles (#33, #34). The table comes from 0004; this adds how a team schedules them, and what ending one did.

-- A team with a row here has cycles. Weeks: how long one lasts; cooldown: weeks between two; start_day: 0 is
-- Monday; upcoming: how many are planned ahead.
CREATE TABLE team_cycles (
    team_id      UUID PRIMARY KEY,
    workspace_id UUID NOT NULL,
    weeks        SMALLINT NOT NULL CHECK (weeks BETWEEN 1 AND 8),
    cooldown     SMALLINT NOT NULL CHECK (cooldown BETWEEN 0 AND 4),
    start_day    SMALLINT NOT NULL CHECK (start_day BETWEEN 0 AND 6),
    upcoming     SMALLINT NOT NULL CHECK (upcoming BETWEEN 1 AND 8),
    FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE
);

-- Set once its unfinished issues went to the next cycle: in the same transaction, so it happens once (#34).
ALTER TABLE cycles
    ADD COLUMN closed_at  TIMESTAMPTZ,
    ADD COLUMN moved      INTEGER NOT NULL DEFAULT 0 CHECK (moved >= 0),
    ADD COLUMN created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ADD CONSTRAINT cycles_name_length CHECK (length(name) <= 255);
-- What the job looks for every minute.
CREATE INDEX cycles_open ON cycles (ends_at) WHERE closed_at IS NULL;
CREATE INDEX cycles_team ON cycles (team_id, starts_at);
