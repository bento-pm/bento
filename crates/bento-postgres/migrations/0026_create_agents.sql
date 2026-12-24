-- Who may make agents of their own (#195, ADR-0016), apart from the role ladder. Admins and owners always may.
ALTER TABLE workspace_members ADD COLUMN create_agents BOOLEAN NOT NULL DEFAULT FALSE;
