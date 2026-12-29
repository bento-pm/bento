-- The git repositories of a project (#364): addresses, in order, as people gave them. They are read and written whole
-- with their project, and go with it. The same one may be on several projects.
ALTER TABLE projects ADD COLUMN repositories TEXT[] NOT NULL DEFAULT '{}'
    CHECK (cardinality(repositories) <= 20 AND array_position(repositories, NULL) IS NULL
           AND array_position(repositories, '') IS NULL);

-- Two more forges a link can be on.
ALTER TABLE external_links DROP CONSTRAINT external_links_provider_check, ADD CONSTRAINT external_links_provider_check
    CHECK (provider IN ('github', 'gitlab', 'forgejo', 'gitea', 'bitbucket', 'vitrine', 'other'));
ALTER TABLE issue_external_refs DROP CONSTRAINT issue_external_refs_provider_check,
    ADD CONSTRAINT issue_external_refs_provider_check
    CHECK (provider IN ('github', 'gitlab', 'forgejo', 'gitea', 'bitbucket', 'vitrine', 'other'));
ALTER TABLE workspace_forges DROP CONSTRAINT workspace_forges_provider_check,
    ADD CONSTRAINT workspace_forges_provider_check
    CHECK (provider IN ('github', 'gitlab', 'forgejo', 'gitea', 'bitbucket', 'vitrine'));
