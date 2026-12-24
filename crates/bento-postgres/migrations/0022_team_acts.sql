-- A scheduled tick of a recurring task acts as no one (#192, ADR-0015): the issues it creates have no creator, and the
-- agent sessions they open no one who started them.
ALTER TABLE issues ALTER COLUMN creator_id DROP NOT NULL;
ALTER TABLE agent_sessions ALTER COLUMN started_by DROP NOT NULL;

-- Nothing pauses a task when its creator leaves any more, nor tells of it.
DELETE FROM notifications WHERE kind = 'task_paused';
