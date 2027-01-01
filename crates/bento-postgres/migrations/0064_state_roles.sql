-- Teams edit their states (ADR-0051). Where a review and a merge send an issue no longer follows from the order.
ALTER TABLE workflow_states ADD COLUMN role TEXT;
-- As it was until now: the last started state, and the first completed one.
UPDATE workflow_states s SET role = 'review' WHERE s.id = (
    SELECT x.id FROM workflow_states x WHERE x.team_id = s.team_id AND x.category = 'started'
    ORDER BY x.position DESC, x.id DESC LIMIT 1);
UPDATE workflow_states s SET role = 'done' WHERE s.id = (
    SELECT x.id FROM workflow_states x WHERE x.team_id = s.team_id AND x.category = 'completed'
    ORDER BY x.position, x.id LIMIT 1);
ALTER TABLE workflow_states
    ADD CONSTRAINT workflow_states_role_check CHECK (
        role IS NULL OR (role = 'review' AND category = 'started') OR (role = 'done' AND category = 'completed')),
    ADD CONSTRAINT workflow_states_team_id_role_key UNIQUE (team_id, role);
-- `QA` and `qa` are the same to people, to the tools of agents and to imports.
CREATE UNIQUE INDEX workflow_states_team_id_lower_name ON workflow_states (team_id, lower(name));
