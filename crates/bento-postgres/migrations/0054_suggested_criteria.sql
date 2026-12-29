-- What must be true for the issue to be done, as AI suggests it. Nothing is a criterion until a member takes it.
ALTER TABLE issue_suggestions ADD COLUMN criteria TEXT[] NOT NULL DEFAULT '{}';
