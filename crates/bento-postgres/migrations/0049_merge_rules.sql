-- What may merge without a person (#319, ADR-0040).
CREATE TABLE merge_rulings (
    workspace_id UUID PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    -- No rule approves anything.
    stopped      BOOLEAN NOT NULL,
    -- The agent `bento-git` writes the links as: the only one the rules believe.
    forge_id     UUID,
    person_paths TEXT[] NOT NULL,
    FOREIGN KEY (workspace_id, forge_id) REFERENCES workspace_members(workspace_id, id)
);

CREATE TABLE merge_rules (
    id           UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name         TEXT NOT NULL CHECK (name <> ''),
    -- An agent or a label that is gone fits nothing.
    agents       UUID[] NOT NULL CHECK (cardinality(agents) > 0),
    labels       UUID[] NOT NULL CHECK (cardinality(labels) > 0),
    paths        TEXT[] NOT NULL CHECK (cardinality(paths) > 0),
    max_lines    INTEGER NOT NULL CHECK (max_lines > 0),
    lock_files   BOOLEAN NOT NULL,
    -- Otherwise it only says what it would have done.
    is_on        BOOLEAN NOT NULL DEFAULT FALSE,
    author_id    UUID NOT NULL,
    FOREIGN KEY (workspace_id, author_id) REFERENCES workspace_members(workspace_id, id)
);
CREATE INDEX merge_rules_workspace_id ON merge_rules(workspace_id);

-- What each rule said of a merge request at one of its commits, since the rule was last written.
CREATE TABLE merge_rule_says (
    rule_id      UUID NOT NULL REFERENCES merge_rules(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    issue_id     UUID NOT NULL,
    url          TEXT NOT NULL,
    head         TEXT NOT NULL,
    -- NULL: it would approve it.
    doubt        TEXT,
    about        TEXT,
    PRIMARY KEY (rule_id, issue_id, url, head),
    FOREIGN KEY (workspace_id, issue_id) REFERENCES issues(workspace_id, id) ON DELETE CASCADE
);
CREATE INDEX merge_rule_says_issue_id ON merge_rule_says(issue_id);

-- A review is a person's, or signed by a rule and whoever wrote it.
ALTER TABLE reviews
    ALTER COLUMN author_id DROP NOT NULL,
    ADD COLUMN rule TEXT CHECK (rule <> ''),
    ADD COLUMN rule_by UUID,
    ADD FOREIGN KEY (workspace_id, rule_by) REFERENCES workspace_members(workspace_id, id),
    ADD CHECK (num_nonnulls(author_id, rule) = 1 AND num_nulls(rule, rule_by) IN (0, 2)),
    -- A rule approves, or leaves it to a person.
    ADD CHECK (rule IS NULL OR verdict = 'approved');

-- So is a merge. `merge_diff`: the SHA-256 of the diff the rule read, which must still be the one when it merges.
DO $$
DECLARE told TEXT;
BEGIN
    SELECT conname INTO STRICT told FROM pg_constraint
    WHERE conrelid = 'external_links'::regclass AND contype = 'c' AND pg_get_constraintdef(oid) LIKE '%num_nulls(merge_head%';
    EXECUTE format('ALTER TABLE external_links DROP CONSTRAINT %I', told);
END $$;
ALTER TABLE external_links
    ADD COLUMN merge_rule_id UUID REFERENCES merge_rules(id) ON DELETE SET NULL,
    ADD COLUMN merge_rule TEXT CHECK (merge_rule <> ''),
    ADD COLUMN merge_rule_by UUID,
    ADD COLUMN merge_diff TEXT,
    ADD FOREIGN KEY (workspace_id, merge_rule_by) REFERENCES workspace_members(workspace_id, id),
    ADD CHECK (num_nulls(merge_head, merge_at, merge_message, merge_state) IN (0, 4)),
    ADD CHECK (num_nonnulls(merge_by, merge_rule) = num_nonnulls(merge_head)),
    ADD CHECK (num_nulls(merge_rule, merge_rule_by, merge_diff) IN (0, 3));
CREATE INDEX external_links_url ON external_links(workspace_id, url);

-- Whether a person put it there, or wrote it, with their own hands: neither an agent, nor a key or an application, opens
-- its own door. What is there already does not say, so it does not count.
ALTER TABLE issue_labels ADD COLUMN by_person BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE issue_criteria ADD COLUMN by_person BOOLEAN NOT NULL DEFAULT FALSE;
-- FALSE for good once anything else wrote in it.
ALTER TABLE recurring_tasks ADD COLUMN by_person BOOLEAN NOT NULL DEFAULT FALSE;
