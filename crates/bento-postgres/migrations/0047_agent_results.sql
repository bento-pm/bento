-- What the results by agent need, on top of the sessions, reviews and links there are (#318, ADR-0038).
ALTER TABLE agent_sessions
    -- The model behind the agent, as its runner says.
    ADD COLUMN model TEXT CHECK (model <> '');
ALTER TABLE external_links
    -- Once merged, another merge request reverted it.
    ADD COLUMN undone BOOLEAN NOT NULL DEFAULT false;
