-- A runner's calls carry the token of its claim (#145, ADR-0011): a runner that lost its session cannot report on it,
-- nor hold it for the runner that took it next. Cleared when its lease runs out; a new claim makes a new one.
ALTER TABLE agent_sessions ADD COLUMN claim_id UUID;
