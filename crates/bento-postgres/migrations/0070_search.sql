-- One search over issues, projects, docs and initiatives (#409, ADR-0057): Postgres full text, in no language in
-- particular.

-- The words of a text. Punctuation is a space first: Postgres would keep `src/main.rs` or `a.b` as one word.
-- shortcut: reads the first 200,000 characters, since a tsvector holds 1 MB at most; split longer texts if someone misses them.
CREATE FUNCTION bento_words(said text) RETURNS tsvector LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
    SELECT to_tsvector('pg_catalog.simple'::regconfig,
                       translate(left(said, 200000), '!"#$%&''()*+,-./:;<=>?@[\]^_`{|}~', repeat(' ', 32)))
$$;

CREATE INDEX issues_title_words ON issues USING gin (bento_words(title));
CREATE INDEX projects_name_words ON projects USING gin (bento_words(name));
CREATE INDEX projects_summary_words ON projects USING gin (bento_words(summary));
CREATE INDEX docs_title_words ON docs USING gin (bento_words(title));
CREATE INDEX initiatives_name_words ON initiatives USING gin (bento_words(name));
CREATE INDEX documents_words ON documents USING gin (bento_words(markdown));
CREATE INDEX comments_words ON comments USING gin (bento_words(body));

-- What holds every word of `looked`, in any order, in its title or its texts, and whether its title alone does. A word
-- may be the start of one. What punctuation joins, such as `ENG-12` or `main.rs`, is found in that order.
--
-- It runs as the owner of the tables: for the role of a workspace, a policy comes before any `@@`, which Postgres does
-- not know to keep a secret, and no index of words would serve. So each branch names the workspace itself. It returns
-- ids, never a text, and says nothing of who may open them: the caller must.
CREATE FUNCTION bento_find(looked text) RETURNS TABLE (kind text, id uuid, titled boolean)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp
-- Not a notice in the log each time someone types a word of punctuation only.
SET client_min_messages = warning AS $$
    WITH words AS MATERIALIZED (
        SELECT DISTINCT (phrase || ':*')::tsquery AS word
        FROM regexp_split_to_table(looked, '\s+') AS typed,
             LATERAL (SELECT phraseto_tsquery('pg_catalog.simple'::regconfig,
                          translate(typed, '!"#$%&''()*+,-./:;<=>?@[\]^_`{|}~', repeat(' ', 32)))::text AS phrase) p
        WHERE phrase <> ''
    ), written AS MATERIALIZED (
        SELECT word, d.id FROM words JOIN documents d ON bento_words(d.markdown) @@ word
        WHERE d.workspace_id = bento_workspace()
    ), hits AS (
        SELECT word, 'issue' AS kind, i.id, true AS titled FROM words JOIN issues i ON bento_words(i.title) @@ word
        WHERE i.workspace_id = bento_workspace()
        UNION ALL
        SELECT word, 'issue', i.id, false FROM written w JOIN issues i ON i.description_id = w.id
        UNION ALL
        SELECT word, 'issue', c.issue_id, false FROM words JOIN comments c ON bento_words(c.body) @@ word
        WHERE c.workspace_id = bento_workspace() AND c.deleted_at IS NULL
        UNION ALL
        SELECT word, 'project', p.id, true FROM words JOIN projects p ON bento_words(p.name) @@ word
        WHERE p.workspace_id = bento_workspace()
        UNION ALL
        SELECT word, 'project', p.id, false FROM words JOIN projects p ON bento_words(p.summary) @@ word
        WHERE p.workspace_id = bento_workspace()
        UNION ALL
        SELECT word, 'project', p.id, false FROM written w JOIN projects p ON p.description_id = w.id
        UNION ALL
        SELECT word, 'doc', d.id, true FROM words JOIN docs d ON bento_words(d.title) @@ word
        WHERE d.workspace_id = bento_workspace()
        UNION ALL
        SELECT word, 'doc', d.id, false FROM written w JOIN docs d ON d.content_id = w.id
        UNION ALL
        SELECT word, 'initiative', i.id, true FROM words JOIN initiatives i ON bento_words(i.name) @@ word
        WHERE i.workspace_id = bento_workspace()
        UNION ALL
        SELECT word, 'initiative', i.id, false FROM written w JOIN initiatives i ON i.description_id = w.id
    )
    SELECT h.kind, h.id, count(DISTINCT word) FILTER (WHERE h.titled) = (SELECT count(*) FROM words)
    FROM hits h GROUP BY h.kind, h.id HAVING count(DISTINCT word) = (SELECT count(*) FROM words)
$$;
