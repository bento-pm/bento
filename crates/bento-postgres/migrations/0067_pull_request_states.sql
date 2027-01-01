-- Where the issues of a team go along with their merge requests (#406, ADR-0054). A state that is deleted leaves nothing
-- to do for its step.
ALTER TABLE teams
    ADD COLUMN pr_draft_state  UUID,
    ADD COLUMN pr_open_state   UUID,
    ADD COLUMN pr_merged_state UUID,
    -- In place of `pr_merged_state`: a merge that closes the issue completes it.
    ADD COLUMN pr_merged_completes BOOLEAN NOT NULL DEFAULT TRUE,
    ADD CHECK (NOT pr_merged_completes OR pr_merged_state IS NULL),
    ADD FOREIGN KEY (id, pr_draft_state) REFERENCES workflow_states(team_id, id) ON DELETE SET NULL (pr_draft_state),
    ADD FOREIGN KEY (id, pr_open_state) REFERENCES workflow_states(team_id, id) ON DELETE SET NULL (pr_open_state),
    ADD FOREIGN KEY (id, pr_merged_state) REFERENCES workflow_states(team_id, id) ON DELETE SET NULL (pr_merged_state);

-- Merged while others of its issue were not over: the last of them moves the issue, even closed without a merge.
ALTER TABLE external_links ADD COLUMN merge_waits BOOLEAN NOT NULL DEFAULT FALSE;
