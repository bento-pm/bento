-- The diff a review was made on (#308): kept through later pushes, to show what changed since, until the merge request
-- is closed.
ALTER TABLE reviews ADD COLUMN attachment_id UUID REFERENCES attachments(id) ON DELETE SET NULL;
CREATE INDEX reviews_attachment_id ON reviews(attachment_id) WHERE attachment_id IS NOT NULL;
