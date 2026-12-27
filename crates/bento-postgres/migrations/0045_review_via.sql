-- The application a person decided through, by its name at the time (#311). Null: in Bento itself.
ALTER TABLE reviews ADD COLUMN via TEXT CHECK (via <> '');
ALTER TABLE external_links ADD COLUMN merge_via TEXT CHECK (merge_via <> '');
