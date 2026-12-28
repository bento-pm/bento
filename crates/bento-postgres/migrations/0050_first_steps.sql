-- Whether a workspace still shows the steps to its first agent (#320): until they are done, or an admin puts them away.
ALTER TABLE workspaces ADD COLUMN first_steps BOOLEAN NOT NULL DEFAULT TRUE;
-- Those already in use never asked for them.
UPDATE workspaces w SET first_steps = FALSE
WHERE EXISTS (SELECT 1 FROM issues i WHERE i.workspace_id = w.id)
   OR EXISTS (SELECT 1 FROM agents a WHERE a.workspace_id = w.id);
