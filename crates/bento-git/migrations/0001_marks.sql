-- In bento-git's own schema (ADR-0033): where the pass of each synced project left off, on each side's own clock.
CREATE TABLE marks (
    project text PRIMARY KEY,
    forge text,
    bento timestamptz
);
