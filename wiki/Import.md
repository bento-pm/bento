# Import: bento-import

`bento-import` brings a backlog into a Bento team, from Linear, Jira, a GitHub repository, any CSV file or a Bento
export. Like
`bento-git`, it is outside the server and writes through the API with a key. It only prints what it would do until
given `--apply`, and a second run updates the issues the first one made instead of making them again.

```sh
export BENTO_URL=https://bento.example.com BENTO_API_KEY=bento_…   # a key of a member or an agent of the team
cargo run -p bento-import -- jira export.csv --team ENG --url 'https://acme.atlassian.net/browse/{id}'
cargo run -p bento-import -- jira export.csv --team ENG --url 'https://acme.atlassian.net/browse/{id}' --apply
```

| Source | `<from>` | What it reads |
|---|---|---|
| `linear` | the CSV of Settings → Import / Export | ID, title, description, status, priority, labels, estimate, due date, assignee |
| `jira` | the CSV of a search, all fields | Issue key, summary, description, status and its category, priority, labels, story points, due date, assignee, comments |
| `github` | `owner/name` | every issue, open or closed, with its labels, assignee and comments (pull requests are left out). `GITHUB_TOKEN` for a private repository or a higher rate limit |
| `csv` | any CSV | the columns you name: `--column id=Number --column title=Name …`, with `id` and `title` needed |

A state goes to the team's state of the same name, or else to its first state of the same kind (done, started…). A
label is found by its name, or made in the team. An assignee is the member with that email, or the only one with that
name. Comments are copied with who wrote them where. The issue keeps where it comes from as its external reference,
and its address (from GitHub, a `url` column, or `--url`) as a link. A second run changes only what the source says
differently: a field the source leaves empty keeps its Bento value, and labels are only added.

Jira writes descriptions in its own markup, not Markdown: they come over as they are.

## From a Bento export

`bento-import bento export.tar.gz --team NEW --from-team ENG` reads a [Bento export](Export) back: the issues of one of
its teams, with their states, labels, assignees, criteria and comments. The criteria of an issue already imported stay
as they are. Attached files are not read back.
