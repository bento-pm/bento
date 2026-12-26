-- What lands in the inbox also goes by email (#244), as each person chose: each one, a digest, or none.
ALTER TABLE users
    ADD COLUMN email_notifications TEXT NOT NULL DEFAULT 'hourly'
        CHECK (email_notifications IN ('all', 'hourly', 'daily', 'none')),
    -- When the last email of notifications went: a digest waits an hour or a day after it.
    ADD COLUMN notifications_mailed_at TIMESTAMPTZ,
    -- In each email's one-click unsubscribe link. Kept in clear, as every email carries it: it can only stop emails.
    ADD COLUMN unsubscribe_token TEXT NOT NULL UNIQUE DEFAULT replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', '');

ALTER TABLE notifications ADD COLUMN mailed_at TIMESTAMPTZ;
-- What came before is not mailed after the upgrade.
UPDATE notifications SET mailed_at = created_at;
CREATE INDEX notifications_to_mail ON notifications (recipient_id) WHERE mailed_at IS NULL AND read_at IS NULL;
