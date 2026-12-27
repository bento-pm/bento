-- The merge a person asked for on a merge request, at the commit that was approved (#309). `mergeable`: whoever writes
-- the link can do it; none when it did not say.
ALTER TABLE external_links
    ADD COLUMN mergeable BOOLEAN,
    ADD COLUMN merge_head TEXT CHECK (merge_head <> ''),
    ADD COLUMN merge_by UUID,
    ADD COLUMN merge_at TIMESTAMPTZ,
    ADD COLUMN merge_message TEXT,
    ADD COLUMN merge_state TEXT CHECK (merge_state IN ('asked', 'outdated', 'refused')),
    ADD COLUMN merge_refusal TEXT,
    ADD FOREIGN KEY (workspace_id, merge_by) REFERENCES workspace_members(workspace_id, id),
    ADD CHECK (num_nulls(merge_head, merge_by, merge_at, merge_message, merge_state) IN (0, 5)),
    ADD CHECK (merge_state = 'refused' OR merge_refusal IS NULL);
