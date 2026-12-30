-- A second guard against reading another tenant's rows (ADR-0046). The owner of the tables is not held by these policies:
-- a transaction for one workspace takes the role `bento_tenant`, which is.

-- Makes the role if it may, and gives it what belongs to workspaces. False: this server cannot use it. Called at each start,
-- since roles are not in a backup, and by each migration that adds a table with a `workspace_id`.
CREATE FUNCTION bento_guard() RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE
    own TEXT := current_setting('role');
    held TEXT;
BEGIN
    BEGIN
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'bento_tenant') THEN
            CREATE ROLE bento_tenant NOLOGIN;
        END IF;
    EXCEPTION
        -- Another database of this server made it meanwhile.
        WHEN duplicate_object OR unique_violation THEN NULL;
        WHEN insufficient_privilege THEN RETURN false;
    END;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'bento_tenant' AND (rolsuper OR rolbypassrls)) THEN
        RETURN false;
    END IF;
    BEGIN
        PERFORM set_config('role', 'bento_tenant', true);
    EXCEPTION WHEN insufficient_privilege THEN
        -- Since Postgres 16, making a role is not enough to take it.
        BEGIN
            GRANT bento_tenant TO CURRENT_USER;
            PERFORM set_config('role', 'bento_tenant', true);
        EXCEPTION WHEN insufficient_privilege THEN
            RETURN false;
        END;
    END;
    PERFORM set_config('role', own, true);

    GRANT USAGE ON SCHEMA public TO bento_tenant;
    -- What is not listed here stays out of its reach: sessions, tokens, settings of the instance.
    FOR held IN
        SELECT c.table_name FROM information_schema.columns c
        JOIN information_schema.tables t USING (table_schema, table_name)
        WHERE c.table_schema = 'public' AND c.column_name = 'workspace_id' AND t.table_type = 'BASE TABLE'
          AND c.table_name NOT IN ('identity_providers', 'oauth_requests')
        UNION ALL VALUES ('review_notes'), ('webhook_deliveries')
    LOOP
        EXECUTE format('GRANT SELECT, INSERT, UPDATE, DELETE ON %I TO bento_tenant', held);
    END LOOP;
    GRANT SELECT, UPDATE ON workspaces TO bento_tenant;
    -- Everything about people but their password.
    SELECT string_agg(quote_ident(column_name), ', ') INTO held FROM information_schema.columns
    WHERE table_schema = 'public' AND table_name = 'users' AND column_name <> 'password_hash';
    EXECUTE format('GRANT SELECT (%s) ON users TO bento_tenant', held);
    RETURN true;
END $$;

-- No workspace set: no row.
CREATE FUNCTION bento_workspace() RETURNS uuid LANGUAGE sql STABLE PARALLEL SAFE
    AS $$ SELECT nullif(current_setting('bento.workspace', true), '')::uuid $$;

ALTER TABLE label_groups ENABLE ROW LEVEL SECURITY;
ALTER TABLE labels ENABLE ROW LEVEL SECURITY;
ALTER TABLE issue_labels ENABLE ROW LEVEL SECURITY;
ALTER TABLE comments ENABLE ROW LEVEL SECURITY;
CREATE POLICY tenant ON label_groups USING (workspace_id = bento_workspace());
CREATE POLICY tenant ON labels USING (workspace_id = bento_workspace());
CREATE POLICY tenant ON issue_labels USING (workspace_id = bento_workspace());
CREATE POLICY tenant ON comments USING (workspace_id = bento_workspace());

SELECT bento_guard();
