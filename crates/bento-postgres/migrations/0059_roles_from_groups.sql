-- Roles given by the groups of a provider (ADR-0047): the issuer they came from, so that they go with the group. What
-- was given by hand has none.
ALTER TABLE users ADD COLUMN admin_from TEXT;
ALTER TABLE workspace_members
    ADD COLUMN role_from TEXT,
    -- The lower role they were given by hand, to go back to.
    ADD COLUMN role_before TEXT CHECK (role_before IN ('admin', 'member', 'guest')),
    ADD CHECK (role_before IS NULL OR role_from IS NOT NULL);
ALTER TABLE pending_links ADD COLUMN groups TEXT[] NOT NULL DEFAULT '{}';
