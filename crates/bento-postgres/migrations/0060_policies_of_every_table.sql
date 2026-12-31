-- The rest of ADR-0046: every table that a transaction for one workspace may read gets its policy.
DO $$
DECLARE
    open TEXT;
BEGIN
    FOR open IN
        SELECT c.relname FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'workspace_id'
        WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r' AND NOT c.relrowsecurity
          -- Of the instance: out of the reach of the role.
          AND c.relname NOT IN ('identity_providers', 'oauth_requests')
    LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', open);
        EXECUTE format('CREATE POLICY tenant ON %I USING (workspace_id = bento_workspace())', open);
    END LOOP;
END $$;

-- Those that name their workspace another way.
ALTER TABLE workspaces ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON workspaces USING (id = bento_workspace());
ALTER TABLE review_notes ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON review_notes USING (EXISTS (
    SELECT 1 FROM reviews r WHERE r.id = review_id AND r.workspace_id = bento_workspace()));
ALTER TABLE webhook_deliveries ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON webhook_deliveries USING (EXISTS (
    SELECT 1 FROM webhooks w WHERE w.id = webhook_id AND w.workspace_id = bento_workspace()));
-- Those who left too: what they wrote keeps their name.
ALTER TABLE users ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON users USING (EXISTS (
    SELECT 1 FROM workspace_members m WHERE m.user_id = users.id AND m.workspace_id = bento_workspace()));
