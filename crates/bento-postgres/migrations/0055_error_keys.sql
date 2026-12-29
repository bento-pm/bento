-- Keys that only report errors: each one makes the issues of one team, in one project. `errors` is their only scope.
ALTER TABLE api_keys ADD COLUMN team_id UUID, ADD COLUMN project_id UUID,
    ADD FOREIGN KEY (workspace_id, team_id) REFERENCES teams(workspace_id, id) ON DELETE CASCADE,
    ADD FOREIGN KEY (workspace_id, project_id) REFERENCES projects(workspace_id, id) ON DELETE CASCADE,
    ADD CHECK (('errors' = ANY(scopes)) = (team_id IS NOT NULL) AND (team_id IS NULL) = (project_id IS NULL)),
    ADD CHECK (NOT 'errors' = ANY(scopes) OR cardinality(scopes) = 1);
CREATE INDEX api_keys_team_id ON api_keys(team_id) WHERE team_id IS NOT NULL;
CREATE INDEX api_keys_project_id ON api_keys(project_id) WHERE project_id IS NOT NULL;
