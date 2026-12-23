-- A person answers a waiting agent from Bento (#137): what it may pick, and the answer its runner has not taken up yet.
ALTER TABLE agent_sessions
    ADD COLUMN choices TEXT[] NOT NULL DEFAULT '{}',
    ADD COLUMN answer TEXT;
