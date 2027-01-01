//! One search over issues, projects, docs and initiatives (ADR-0057). `bento_find` gives what holds the words, whoever
//! asks; this keeps what the person may open, by the rules of each page, before it ranks or cuts anything.

use async_trait::async_trait;
use bento_domain::ports::{Result, SearchStore, StoreError};
use bento_domain::{Found, FoundWhat, Search, StateCategory, WorkspaceId};
use uuid::Uuid;

use crate::{Postgres, error};

/// Best first: an identifier, one that starts so, a title, a text, then the whole team a bare key names. In each, what is
/// open, then the last created.
const SEARCH: &str = "
    WITH named AS (
        SELECT i.id, i.number::text = $4 AS exact FROM issues i JOIN teams t ON t.id = i.team_id
        WHERE i.team_id = ANY($2) AND ($3 IS NULL OR t.key = $3)
          AND (i.number::text = $4 OR ($3 IS NOT NULL AND i.number::text LIKE $4 || '%'))
        UNION ALL
        SELECT a.issue_id, a.number::text = $4 FROM issue_aliases a
        WHERE a.workspace_id = $1 AND ($3 IS NULL OR a.team_key = $3)
          AND (a.number::text = $4 OR ($3 IS NOT NULL AND a.number::text LIKE $4 || '%'))
    ), found AS MATERIALIZED (
        SELECT kind, id, CASE WHEN titled THEN 2 ELSE 3 END AS rank FROM bento_find($5)
    ), entries AS (
        SELECT 'issue' AS kind, i.id, i.title, concat(t.key, '-', i.number) AS identifier, s.name AS state, s.category, s.color,
               i.completed_at IS NULL AND i.canceled_at IS NULL AS open, m.rank
        FROM (SELECT id, min(rank) AS rank
              FROM (SELECT id, CASE WHEN exact THEN 0 WHEN $4 <> '' THEN 1 ELSE 4 END AS rank FROM named
                    UNION ALL SELECT id, rank FROM found WHERE kind = 'issue') x GROUP BY id) m
        JOIN issues i ON i.id = m.id JOIN teams t ON t.id = i.team_id JOIN workflow_states s ON s.id = i.state_id
        WHERE i.workspace_id = $1 AND i.team_id = ANY($2) AND i.deleted_at IS NULL
        UNION ALL
        SELECT 'project', p.id, p.name, NULL, NULL, NULL, NULL, p.status NOT IN ('completed', 'canceled'), f.rank
        FROM found f JOIN projects p ON p.id = f.id
        WHERE f.kind = 'project' AND NOT $6 AND p.workspace_id = $1 AND p.deleted_at IS NULL
          AND EXISTS (SELECT 1 FROM project_teams x WHERE x.project_id = p.id AND x.team_id = ANY($2))
        UNION ALL
        SELECT 'doc', d.id, d.title, NULL, NULL, NULL, NULL, true, f.rank
        FROM found f JOIN docs d ON d.id = f.id
        WHERE f.kind = 'doc' AND NOT $6 AND d.workspace_id = $1 AND d.deleted_at IS NULL
          -- As its project, if it has one.
          AND (d.project_id IS NULL OR EXISTS (
                SELECT 1 FROM projects p JOIN project_teams x ON x.project_id = p.id
                WHERE p.id = d.project_id AND p.deleted_at IS NULL AND x.team_id = ANY($2)))
        UNION ALL
        SELECT 'initiative', n.id, n.name, NULL, NULL, NULL, NULL, n.status NOT IN ('completed', 'canceled'), f.rank
        FROM found f JOIN initiatives n ON n.id = f.id
        WHERE f.kind = 'initiative' AND NOT $6 AND n.workspace_id = $1 AND n.deleted_at IS NULL
    ), ranked AS (
        SELECT *, row_number() OVER (ORDER BY rank, open DESC, id DESC) AS place FROM entries
    )
    SELECT kind, id, title, identifier, state, category, color FROM ranked
    WHERE $7 IS NULL OR place > (SELECT place FROM ranked WHERE id = $7)
    ORDER BY place LIMIT $8";

type Row = (String, Uuid, String, Option<String>, Option<String>, Option<String>, Option<String>);

fn found((kind, id, title, identifier, state, category, color): Row) -> Result<Found> {
    let what = match (kind.as_str(), identifier, state, category.as_deref().and_then(StateCategory::parse), color) {
        ("issue", Some(identifier), Some(state), Some(category), Some(color)) => {
            FoundWhat::Issue { identifier, state, category, color }
        }
        ("project", ..) => FoundWhat::Project,
        ("doc", ..) => FoundWhat::Doc,
        ("initiative", ..) => FoundWhat::Initiative,
        _ => return Err(StoreError::backend(format!("found a {kind}"))),
    };
    Ok(Found { id, title, what })
}

/// The key of a team and the first digits of a number, of what may name an issue: `ENG-12`, `eng-`, `ENG`, or a number.
fn identifier(text: &str) -> Option<(Option<String>, &str)> {
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if digits(text) {
        return Some((None, text));
    }
    let (key, number) = text.split_once('-').unwrap_or((text, ""));
    let is_key = key.bytes().all(|b| b.is_ascii_alphanumeric());
    (is_key && digits(number)).then(|| (Some(key.to_ascii_uppercase()), number))
}

#[async_trait]
impl SearchStore for Postgres {
    async fn search(&self, workspace: WorkspaceId, search: &Search) -> Result<Vec<Found>> {
        let (key, number) = identifier(search.text.trim()).unzip();
        let mut tx = self.tenant(workspace).await?;
        sqlx::query_as::<_, Row>(SEARCH)
            .bind(workspace.0)
            .bind(search.teams.iter().map(|team| team.0).collect::<Vec<_>>())
            .bind(key.flatten())
            .bind(number)
            .bind(&search.text)
            .bind(search.issues_only)
            .bind(search.before)
            .bind(search.limit.map(i64::from))
            .fetch_all(&mut *tx)
            .await
            .map_err(error)?
            .into_iter()
            .map(found)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use bento_domain::ports::{CommentStore, DocStore, InitiativeStore, IssueStore, ProjectStore, TeamStore};
    use bento_domain::{
        DocParent, InitiativeDetails, InitiativeStatus, IssueChange, IssueId, MemberId, NewIssue, ProjectDetails,
        ProjectStatus, TeamDetails, TeamId, TeamKey,
    };
    use sqlx::{AssertSqlSafe, PgPool};

    use super::*;
    use crate::schema_tests::{first_workspace, old_workspace, other_tenant};
    use crate::teams::tests::{admin, new_member};

    struct Fixture {
        pg: Postgres,
        ws: WorkspaceId,
        root: MemberId,
        /// `BEN`.
        team: TeamId,
    }

    impl Fixture {
        async fn new(pool: PgPool) -> Self {
            let pg = Postgres(pool);
            let ws = first_workspace(&pg).await;
            let root = admin(&pg, ws).await;
            let team = TeamStore::list(&pg, ws, root).await.unwrap().remove(0).id;
            Self { pg, ws, root, team }
        }

        async fn team(&self, key: &str, private: bool) -> TeamId {
            let key = TeamKey::try_from(key.to_string()).unwrap();
            let details = TeamDetails { key, name: "Team".into(), private };
            TeamStore::create(&self.pg, self.ws, self.root, &details).await.unwrap()
        }

        async fn issue(&self, team: TeamId, title: &str, description: &str) -> IssueId {
            let new = NewIssue { title: title.into(), description: description.into(), ..NewIssue::default() };
            IssueStore::create(&self.pg, self.ws, self.root, team, &new).await.unwrap()
        }

        async fn project(
            &self,
            team: TeamId,
            name: &str,
            text: &str,
            status: ProjectStatus,
        ) -> bento_domain::ProjectId {
            let color = "#5e6ad2".into();
            let details =
                ProjectDetails { name: name.into(), color, teams: vec![team], status, ..ProjectDetails::default() };
            self.pg.create_project(self.ws, self.root, &details, text).await.unwrap()
        }

        /// What this member finds, as the server asks it.
        async fn found(&self, who: MemberId, text: &str) -> Vec<String> {
            let teams = TeamStore::list(&self.pg, self.ws, who).await.unwrap().into_iter().map(|t| t.id).collect();
            let search = Search { text: text.into(), teams, limit: Some(50), ..Search::default() };
            let found = self.pg.search(self.ws, &search).await.unwrap();
            found
                .into_iter()
                .map(|f| match f.what {
                    FoundWhat::Issue { identifier, .. } => identifier,
                    FoundWhat::Project => format!("project {}", f.title),
                    FoundWhat::Doc => format!("doc {}", f.title),
                    FoundWhat::Initiative => format!("initiative {}", f.title),
                })
                .collect()
        }
    }

    #[sqlx::test]
    async fn words_are_found_in_any_order_in_each_kind(pool: PgPool) {
        let f = Fixture::new(pool).await;
        f.issue(f.team, "Error on login", "").await;
        let split = f.issue(f.team, "The login page", "Shows nothing").await;
        f.pg.comment(f.ws, f.root, split, "An error, says Zoé").await;
        f.issue(f.team, "Fix crates/app/src/main.rs", "Since v1.2.3, `bento_agent` fails").await;
        f.project(f.team, "Login errors", "Budget: small", ProjectStatus::Started).await;
        f.project(f.team, "Payments", "An error at the login", ProjectStatus::Started).await;
        let goal = InitiativeDetails { name: "Errorless login".into(), ..InitiativeDetails::default() };
        f.pg.create_initiative(f.ws, f.root, &goal, "Calm nights").await.unwrap();
        f.pg.create_doc(f.ws, f.root, "Errors of the login", DocParent::Workspace, "How to read them").await.unwrap();

        let titles = ["doc Errors of the login", "initiative Errorless login", "project Login errors", "BEN-1"];
        let texts = ["project Payments", "BEN-2"];
        for text in ["login error", "ERROR  login", "err log"] {
            let mut all = f.found(f.root, text).await;
            let rest = all.split_off(titles.len());
            let sorted = |list: &[String]| {
                let mut list = list.to_vec();
                list.sort();
                list
            };
            assert_eq!(sorted(&all), sorted(&titles.map(String::from)), "{text}: titles first");
            assert_eq!(sorted(&rest), sorted(&texts.map(String::from)), "{text}: then texts, a comment included");
        }
        for (text, found) in [
            ("budget", "project Login errors"),
            ("nights calm", "initiative Errorless login"),
            ("read how", "doc Errors of the login"),
            ("main.rs", "BEN-3"),
            ("src/main", "BEN-3"),
            ("v1.2", "BEN-3"),
            ("2.3", "BEN-3"),
            ("bento_agent", "BEN-3"),
            ("zoé", "BEN-2"),
        ] {
            assert_eq!(f.found(f.root, text).await, [found], "{text}");
        }
        for text in ["login errors nowhere", "ogin", "1.2.3", "rs.main", "???", "' | !", "\\", "zz:* & b", "%", "BEN-"]
        {
            let none = f.found(f.root, text).await;
            assert_eq!(none.len(), if text == "BEN-" { 3 } else { 0 }, "{text}: {none:?}");
        }
    }

    #[sqlx::test]
    async fn the_best_come_first_and_pages_follow(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let closed = f.issue(f.team, "Rocket", "").await;
        f.issue(f.team, "Fuel", "For the rocket").await;
        f.issue(f.team, "Rocket again", "").await;
        f.project(f.team, "Old rocket", "", ProjectStatus::Completed).await;
        let goal = InitiativeDetails {
            name: "No rocket".into(),
            status: InitiativeStatus::Canceled,
            ..InitiativeDetails::default()
        };
        f.pg.create_initiative(f.ws, f.root, &goal, "").await.unwrap();
        let done: Uuid = sqlx::query_scalar("SELECT id FROM workflow_states WHERE category = 'completed'")
            .fetch_one(f.pg.everywhere())
            .await
            .unwrap();
        let change = IssueChange { state: Some(bento_domain::WorkflowStateId(done)), ..IssueChange::default() };
        IssueStore::change(&f.pg, f.ws, f.root, closed, &change).await.unwrap();
        let all = ["BEN-3", "initiative No rocket", "project Old rocket", "BEN-1", "BEN-2"];
        assert_eq!(f.found(f.root, "rocket").await, all, "a title before a text, then what is open");

        let mut search = Search { text: "rocket".into(), teams: vec![f.team], limit: Some(2), ..Search::default() };
        let mut pages = Vec::new();
        loop {
            let page = f.pg.search(f.ws, &search).await.unwrap();
            let Some(last) = page.last() else { break };
            search.before = Some(last.id);
            pages.push(page.len());
        }
        assert_eq!(pages, [2, 2, 1]);
        let issues = Search { issues_only: true, before: None, limit: None, ..search };
        assert_eq!(f.pg.search(f.ws, &issues).await.unwrap().len(), 3);

        IssueStore::trash(&f.pg, f.ws, f.root, closed).await.unwrap();
        assert!(!f.found(f.root, "rocket").await.contains(&"BEN-1".to_owned()), "not in the trash");
        assert_eq!(f.found(f.root, "BEN-1").await, [""; 0]);
    }

    #[sqlx::test]
    async fn an_identifier_is_found_even_an_old_one(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let ops = f.team("OPS", false).await;
        let moved = f.issue(f.team, "Moved", "").await;
        for n in 2..13 {
            f.issue(f.team, &format!("Issue of {n}"), "").await;
        }
        f.issue(f.team, "As in BEN-12", "").await;
        let change = IssueChange { team: Some(ops), ..IssueChange::default() };
        IssueStore::change(&f.pg, f.ws, f.root, moved, &change).await.unwrap();
        assert_eq!(f.found(f.root, "ben-1").await[0], "OPS-1", "by its old name, and first");
        assert_eq!(f.found(f.root, "BEN-1").await.len(), 5, "then BEN-10 to 13");
        assert_eq!(f.found(f.root, " BEN-12 ").await, ["BEN-12", "BEN-13"], "then what names it");
        assert_eq!(f.found(f.root, "12").await[0], "BEN-12");
        assert_eq!(f.found(f.root, "ops").await, ["OPS-1"], "the whole team");
        assert_eq!(f.found(f.root, "BEN-99999999999999999999999").await, [""; 0]);

        // Moved to a team they do not see, its old name leads nowhere.
        let hidden = f.team("HID", true).await;
        let ann = new_member(&f.pg, f.ws, "ann@b.c").await;
        let change = IssueChange { team: Some(hidden), ..IssueChange::default() };
        IssueStore::change(&f.pg, f.ws, f.root, moved, &change).await.unwrap();
        for name in ["OPS-1", "HID-1", "HID", "moved"] {
            assert_eq!(f.found(ann, name).await, [""; 0], "{name}");
            assert_eq!(f.found(f.root, name).await, ["HID-1"], "{name}");
        }
    }

    #[sqlx::test]
    async fn nobody_finds_what_they_may_not_open(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let hidden = f.team("HID", true).await;
        let [member, guest, lost] = [
            new_member(&f.pg, f.ws, "member@b.c").await,
            new_member(&f.pg, f.ws, "guest@b.c").await,
            new_member(&f.pg, f.ws, "lost@b.c").await,
        ];
        sqlx::query("UPDATE workspace_members SET role = 'guest' WHERE id = ANY($1)")
            .bind(vec![guest.0, lost.0])
            .execute(f.pg.everywhere())
            .await
            .unwrap();
        sqlx::query("DELETE FROM team_members WHERE member_id = ANY($1)")
            .bind(vec![guest.0, lost.0])
            .execute(f.pg.everywhere())
            .await
            .unwrap();
        let open = f.team("OPN", false).await;
        f.pg.join(f.ws, f.root, open, guest).await.unwrap();
        // One of each kind in each team, the word in the title of some and in the text of others.
        for (team, name) in [(f.team, "first"), (open, "open"), (hidden, "hidden")] {
            let issue = f.issue(team, &format!("Zebra {name}"), "").await;
            let said = f.issue(team, "Said", &format!("zebra {name}")).await;
            f.pg.comment(f.ws, f.root, said, &format!("{name} zebra")).await;
            f.pg.comment(f.ws, f.root, issue, "lion").await;
            let project = f.project(team, &format!("Zebra {name}"), "lion", ProjectStatus::Started).await;
            f.project(team, &format!("About {name}"), "zebra", ProjectStatus::Started).await;
            f.pg.create_doc(f.ws, f.root, name, DocParent::Project(project), "zebra").await.unwrap();
        }
        let goal = InitiativeDetails { name: "Goal".into(), ..InitiativeDetails::default() };
        let goal = f.pg.create_initiative(f.ws, f.root, &goal, "zebra").await.unwrap();
        f.pg.create_doc(f.ws, f.root, "of goal", DocParent::Initiative(goal), "zebra").await.unwrap();
        f.pg.create_doc(f.ws, f.root, "of all", DocParent::Workspace, "zebra").await.unwrap();

        let of = |team: &str, n: usize, name: &str| {
            let project = |name: String| format!("project {name}");
            vec![
                format!("{team}-{n}"),
                format!("{team}-{}", n.saturating_add(1)),
                project(format!("Zebra {name}")),
                project(format!("About {name}")),
                format!("doc {name}"),
            ]
        };
        let all = vec!["initiative Goal".to_owned(), "doc of goal".to_owned(), "doc of all".to_owned()];
        let (first, opened, secret) = (of("BEN", 1, "first"), of("OPN", 1, "open"), of("HID", 1, "hidden"));
        for (who, name, expected) in [
            (f.root, "an owner", [all.clone(), first.clone(), opened.clone(), secret].concat()),
            (member, "a member out of the private team", [all.clone(), first, opened.clone()].concat()),
            (guest, "a guest of one team", [all.clone(), opened].concat()),
            (lost, "a guest of no team", all),
        ] {
            let (mut found, mut expected) = (f.found(who, "zebra").await, expected);
            found.sort();
            expected.sort();
            assert_eq!(found, expected, "{name}");
        }
        for who in [member, guest, lost] {
            for text in ["hidden", "zebra hidden", "HID-1", "HID"] {
                assert_eq!(f.found(who, text).await, [""; 0], "{text}");
            }
        }

        // A page that starts after something hidden says no more than one that starts after nothing at all.
        let theirs: Uuid = sqlx::query_scalar("SELECT id FROM projects WHERE name = 'Zebra hidden'")
            .fetch_one(f.pg.everywhere())
            .await
            .unwrap();
        for before in [theirs, Uuid::now_v7()] {
            let search =
                Search { text: "zebra".into(), teams: vec![f.team], before: Some(before), ..Search::default() };
            assert_eq!(f.pg.search(f.ws, &search).await.unwrap(), []);
        }

        // What is deleted is found by no one, a doc with its project.
        sqlx::query("UPDATE projects SET deleted_at = now()").execute(f.pg.everywhere()).await.unwrap();
        sqlx::query("UPDATE docs SET deleted_at = now() WHERE title = 'of all'")
            .execute(f.pg.everywhere())
            .await
            .unwrap();
        sqlx::query("UPDATE initiatives SET deleted_at = now()").execute(f.pg.everywhere()).await.unwrap();
        let mut left = f.found(f.root, "zebra").await;
        left.sort();
        assert_eq!(left, ["BEN-1", "BEN-2", "HID-1", "HID-2", "OPN-1", "OPN-2", "doc of goal"]);
    }

    #[sqlx::test]
    async fn another_workspace_is_never_searched(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let (other, team, _, member) = other_tenant(f.pg.everywhere()).await;
        let (other, team, by) = (WorkspaceId(other), TeamId(team), MemberId(member));
        let new = NewIssue { title: "Zebra".into(), description: "zebra".into(), ..NewIssue::default() };
        let issue = IssueStore::create(&f.pg, other, by, team, &new).await.unwrap();
        f.pg.comment(other, by, issue, "zebra").await;
        let details = ProjectDetails {
            name: "Zebra".into(),
            color: "#5e6ad2".into(),
            teams: vec![team],
            ..ProjectDetails::default()
        };
        f.pg.create_project(other, by, &details, "zebra").await.unwrap();
        f.pg.create_doc(other, by, "Zebra", DocParent::Workspace, "zebra").await.unwrap();
        let goal = InitiativeDetails { name: "Zebra".into(), ..InitiativeDetails::default() };
        f.pg.create_initiative(other, by, &goal, "zebra").await.unwrap();

        // Their team is named too: even a caller that gets it wrong finds nothing.
        for text in ["zebra", "BEN-1", "BEN"] {
            let search = Search { text: text.into(), teams: vec![f.team, team], ..Search::default() };
            assert_eq!(f.pg.search(f.ws, &search).await.unwrap(), [], "{text}");
            let theirs = f.pg.search(other, &search).await.unwrap().len();
            assert_eq!(theirs, if text == "zebra" { 4 } else { 1 }, "{text}");
        }
        // Nor does the function that no policy holds, whichever table it reads.
        for (ws, found) in [(f.ws.0.to_string(), 0), (other.0.to_string(), 4), (String::new(), 0)] {
            let mut tx = f.pg.tenant(f.ws).await.unwrap();
            let set = AssertSqlSafe(format!("SET LOCAL bento.workspace = '{ws}'"));
            sqlx::query(set).execute(&mut *tx).await.unwrap();
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM bento_find('zebra')").fetch_one(&mut *tx).await.unwrap();
            assert_eq!(count, found, "{ws:?}");
        }
    }

    #[sqlx::test(migrations = false)]
    async fn the_migration_takes_what_is_already_written(pool: PgPool) {
        let mut migrator = sqlx::migrate!();
        let all = migrator.migrations.clone();
        migrator.migrations = all.iter().filter(|m| m.version < 70).cloned().collect::<Vec<_>>().into();
        migrator.run(&pool).await.unwrap();
        let pg = Postgres(pool.clone());
        let ws = old_workspace(&pg).await;
        // Longer than a tsvector holds, a word longer than it takes, and nothing at all.
        let long = (0..400_000).map(|n| format!("w{n} ")).collect::<String>();
        for (title, text) in [("Long", long), ("Wide", "x".repeat(5_000)), ("Empty", String::new())] {
            sqlx::query(
                "WITH d AS (INSERT INTO documents (id, workspace_id, state, markdown)
                            VALUES (gen_random_uuid(), $1, '', $3) RETURNING id)
                 INSERT INTO docs (id, workspace_id, title, content_id) SELECT gen_random_uuid(), $1, $2, id FROM d",
            )
            .bind(ws.0)
            .bind(title)
            .bind(text)
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::migrate!().run(&pool).await.unwrap();
        for (text, titles) in [("w12", vec!["Long"]), ("empty", vec!["Empty"]), ("w399999", vec![])] {
            let search = Search { text: text.into(), ..Search::default() };
            let found = pg.search(ws, &search).await.unwrap();
            assert_eq!(found.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), titles, "{text}");
        }
    }

    /// A policy would keep the indexes from the search: `bento_find` reads as the owner of the tables (ADR-0057).
    #[sqlx::test]
    async fn the_indexes_of_words_are_used(pool: PgPool) {
        let f = Fixture::new(pool).await;
        let issue = f.issue(f.team, "One", "").await;
        sqlx::raw_sql(AssertSqlSafe(format!(
            "CREATE TEMP TABLE t AS SELECT gen_random_uuid() doc, n FROM generate_series(1, 3000) n;
             INSERT INTO documents (id, workspace_id, state, markdown) SELECT doc, '{ws}', '', 'text' || n FROM t;
             INSERT INTO issues (id, workspace_id, team_id, number, title, description_id, state_id, creator_id)
                 SELECT gen_random_uuid(), '{ws}', team_id, n + 1, 'title' || n, doc, state_id, creator_id
                 FROM t, issues WHERE id = '{issue}';
             INSERT INTO comments (id, workspace_id, issue_id, author_id, body)
                 SELECT gen_random_uuid(), '{ws}', '{issue}', '{by}', 'said' || n FROM t;
             ANALYZE;",
            ws = f.ws.0,
            by = f.root.0,
        )))
        .execute(&mut *f.pg.everywhere().acquire().await.unwrap())
        .await
        .unwrap();
        let mut owner = f.pg.everywhere().begin().await.unwrap();
        for (table, column, index) in [
            ("issues", "title", "issues_title_words"),
            ("documents", "markdown", "documents_words"),
            ("comments", "body", "comments_words"),
        ] {
            // As `bento_find` joins them: the planner does not know the word.
            let plan: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
                "EXPLAIN WITH words AS MATERIALIZED (SELECT DISTINCT (w || ':*')::tsquery AS word
                                                     FROM regexp_split_to_table('title7 text7', ' ') w)
                 SELECT x.id FROM words JOIN {table} x ON bento_words(x.{column}) @@ word
                 WHERE x.workspace_id = '{}'",
                f.ws.0
            )))
            .fetch_all(&mut *owner)
            .await
            .unwrap();
            assert!(plan.iter().any(|line| line.contains(index)), "{}", plan.join("\n"));
        }
        assert_eq!(f.found(f.root, "title2999").await, ["BEN-3000"]);
        assert_eq!(f.found(f.root, "text2999").await, ["BEN-3000"]);
        assert_eq!(f.found(f.root, "said2999").await, ["BEN-1"]);
    }

    impl Postgres {
        async fn comment(&self, ws: WorkspaceId, by: MemberId, issue: IssueId, body: &str) {
            CommentStore::create(self, ws, by, issue, None, body).await.unwrap();
        }
    }
}
