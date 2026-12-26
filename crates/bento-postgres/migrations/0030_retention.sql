-- The hourly purge deletes expired sessions and invitations, and notifications archived for 90 days.
CREATE INDEX sessions_expires_at ON sessions (expires_at);
CREATE INDEX invitations_expires_at ON invitations (expires_at);
CREATE INDEX notifications_archived_at ON notifications (archived_at) WHERE archived_at IS NOT NULL;
