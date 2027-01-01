-- Snoozed notifications, and reminders, which are notifications snoozed from the start (ADR-0058).
ALTER TABLE notifications
    -- Out of the inbox, and of the emails, until then. None: in the inbox.
    ADD COLUMN snoozed_until TIMESTAMPTZ,
    -- When it last came back. The inbox sorts it there; `created_at` still says when it happened.
    ADD COLUMN returned_at TIMESTAMPTZ;
CREATE INDEX notifications_snoozed ON notifications (snoozed_until) WHERE snoozed_until IS NOT NULL AND archived_at IS NULL;
-- The order of the inbox.
DROP INDEX notifications_inbox;
CREATE INDEX notifications_inbox ON notifications (recipient_id, (coalesce(returned_at, created_at)) DESC)
    WHERE archived_at IS NULL;
