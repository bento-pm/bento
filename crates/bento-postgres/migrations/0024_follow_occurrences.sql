-- A follower of a recurring task hears of its auto-closes; with this, they also follow every issue it creates (#192,
-- ADR-0015).
ALTER TABLE recurring_task_subscribers ADD COLUMN occurrences BOOLEAN NOT NULL DEFAULT FALSE;
