-- A new workspace has a first team: give one to those created before, as the application does now.

CREATE TEMP TABLE first_teams ON COMMIT DROP AS
    SELECT gen_random_uuid() AS id, w.id AS workspace_id, w.name,
           -- The first three letters and digits, when they can be a key.
           coalesce(substring(upper(regexp_replace(w.name, '[^A-Za-z0-9]', '', 'g')) FROM '^[A-Z][A-Z0-9]{0,2}'), 'TEAM') AS key
    FROM workspaces w
    WHERE NOT EXISTS (SELECT 1 FROM teams t WHERE t.workspace_id = w.id);

INSERT INTO teams (id, workspace_id, key, name) SELECT id, workspace_id, key, name FROM first_teams;

INSERT INTO team_members (workspace_id, team_id, member_id)
    SELECT t.workspace_id, t.id, m.id FROM first_teams t JOIN workspace_members m ON m.workspace_id = t.workspace_id
    WHERE m.kind = 'user' AND m.deactivated_at IS NULL;

INSERT INTO workflow_states (id, workspace_id, team_id, name, category, color, position)
    SELECT gen_random_uuid(), t.workspace_id, t.id, s.name, s.category, s.color, s.position
    FROM first_teams t CROSS JOIN (VALUES
        ('Backlog', 'backlog', '#95a2b3', 0),
        ('Todo', 'unstarted', '#e2e2e2', 1),
        ('In Progress', 'started', '#f2c94c', 2),
        ('In Review', 'started', '#4cb782', 3),
        ('Done', 'completed', '#5e6ad2', 4),
        ('Canceled', 'canceled', '#95a2b3', 5)
    ) AS s(name, category, color, position);
