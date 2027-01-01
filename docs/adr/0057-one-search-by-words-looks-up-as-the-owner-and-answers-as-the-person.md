# ADR-0057: One search, by words, looks up as the owner and answers as the person

- Date: 2027-01-01
- Deciders: Alice Snow
- Related: ADR-0018, ADR-0046

## Context

The search found issues only, by a phrase as typed (`ILIKE '%…%'`), the last created first. Projects, docs and initiatives
were not searched at all, "login error" missed "error at login", and an old issue came after every newer one, however well
its title matched (#409).

Postgres has full text search, with indexes. But the tables have row policies since ADR-0046, and Postgres puts a policy
before any operator it does not know to keep a secret, `@@` among them: under the role of a workspace, no index of words
serves. On 8,000 issues, one word in the titles took 225 ms under that role and 0.05 ms as the owner.

## Decision

**Words are those of the `simple` configuration**: no language, so no stemming and no stop words. Bento does not know the
language of a text, and a workspace often has two. Punctuation separates words, `main.rs` is two. A word typed may be the
start of one, so that the list follows the typing. What is typed in one piece, such as `main.rs`, is found in that order.

**Everything typed must be there**, in any order, in the title, the text or the comments together.

**`bento_find` looks words up as the owner of the tables**, a `SECURITY DEFINER` function, so that the indexes serve. Each
branch of it names the workspace of the connection itself. It returns ids, never a text.

**The query around it runs under the policies, and keeps what the person may open before it ranks and counts a page.** An
issue needs one of their teams. A project too. A doc follows its project. An initiative, or a doc without a project, is open
to every member, as in the app. What is in the trash is not found.

**The answer gives no count and no excerpt.** A count that includes what is hidden tells that it exists.

**The best first**: an identifier, then a title, then a text, and in each what is open, then the last created. There is no
`ts_rank`: it has to read each text found, and its order is hard to explain.

`/search` still answers issues, the last created first, for the programs that use it. It finds them by the same words.

## Alternatives considered

- **`ILIKE` on each table**: reads every text at each key typed, and keeps the order of the words.
- **Marking `@@` as `LEAKPROOF`**: needs a superuser, which a hosted Postgres does not give, and is a promise about code that
  is not ours.
- **A table of everything searchable, fed by triggers**: a second copy of each text and of who may see it, to keep right.
- **A search engine beside Postgres**: one more thing to run, for every server.
- **Search by meaning**: not in this step.

## Consequences

- "connect" finds "connection", and "connections" does not. "été" and "ete" are two words.
- The middle of a word finds nothing, which the phrase did: "1.2.3" misses "v1.2.3", whose first word is "v1". Text written without spaces, as in Chinese, is one word, found by
  its start only.
- The first 200,000 characters of a text are read: a `tsvector` holds 1 MB.
- The migration builds seven indexes, and tables cannot be written meanwhile: 11 seconds for 17,000 texts and 32,000
  comments.
- On 8,000 issues, words that few texts hold take 20 to 35 ms, and words that most texts hold up to 0.5 second.
- A table that joins the search needs its branch in `bento_find`, with its workspace, and its rule in the query around it.
