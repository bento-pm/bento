-- What both sides last had in common of each synced issue (#282): a digest per field, to tell which side changed one.
CREATE TABLE agreed (
    project text NOT NULL,
    number bigint NOT NULL,
    fields jsonb NOT NULL,
    PRIMARY KEY (project, number)
);
