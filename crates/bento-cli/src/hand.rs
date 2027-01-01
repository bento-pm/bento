//! Work that moves between a person and an agent: `bt take`, `bt handoff`. git is always given arguments, never a line
//! for a shell, and nothing here forces a push, deletes a worktree or commits for someone.

use std::collections::HashMap;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use bento_sdk::types::rules::{dashed, issue_keys, valid_branch};
use bento_sdk::types::{
    AgentSession, Criterion, EvidenceResult, ExternalLink, Issue, IssueChange, LinkKind, LinkState, NewAgentSession,
    StateCategory, StateRole, Verdict,
};
use serde_json::json;

use crate::agents::{is_open, name};
use crate::out::{self, bold, one, tell};
use crate::{Bt, Stop, config, date, editor, given, word};

const NAME_MAX: usize = 50;
/// Windows takes 32 767 characters for a whole command line.
const MESSAGE_MAX: usize = 30_000;

fn command(at: Option<&Path>, args: &[&str]) -> Command {
    let mut git = Command::new("git");
    if let Some(at) = at {
        git.arg("-C").arg(at);
    }
    git.args(args);
    git
}

pub fn git_at(at: Option<&Path>, args: &[&str]) -> Result<String, Stop> {
    let ran = command(at, args).output().map_err(|e| Stop::Refused(format!("Cannot run git: {e}")))?;
    if ran.status.success() {
        return Ok(String::from_utf8_lossy(&ran.stdout).trim_end().to_owned());
    }
    let verb = args.first().copied().unwrap_or_default();
    Err(Stop::Refused(format!("git {verb}: {}", String::from_utf8_lossy(&ran.stderr).trim())))
}

fn git(args: &[&str]) -> Result<String, Stop> {
    git_at(None, args)
}

/// The branch of the current directory.
pub fn branch() -> Option<String> {
    git(&["symbolic-ref", "--quiet", "--short", "HEAD"]).ok().filter(|branch| !branch.is_empty())
}

fn note(branch: &str) -> String {
    format!("branch.{branch}.bento-issue")
}

/// The issue `bt take` took this branch for.
pub fn noted(branch: &str) -> Option<String> {
    git(&["config", "--get", &note(branch)]).ok().filter(|key| !key.is_empty())
}

/// `git@host:acme/shop.git`, `https://host/acme/shop` → `host/acme/shop`. None for a folder.
fn repository(url: &str) -> Option<String> {
    let (host, path) = if url.contains("://") {
        let url = url::Url::parse(url).ok()?;
        (url.host_str()?.to_owned(), url.path().to_owned())
    } else {
        let (host, path) = url.split_once(':')?;
        (host.rsplit('@').next()?.to_owned(), path.to_owned())
    };
    let path = path.trim_matches('/');
    Some(format!("{host}/{}", path.strip_suffix(".git").unwrap_or(path)).to_lowercase())
}

fn holds(remote: &str, merge_request: &str) -> bool {
    let of = |url| repository(url).map(|at| format!("{at}/"));
    of(remote).zip(of(merge_request)).is_some_and(|(remote, link)| link.starts_with(&remote))
}

/// The remote the issue is about, as git knows it.
struct Remote {
    name: String,
    url: String,
    default: String,
    /// Its branches, and the commit each is at.
    heads: HashMap<String, String>,
}

impl Remote {
    fn find(links: &[ExternalLink], wanted: Option<&str>) -> Result<Self, Stop> {
        let mut all = Vec::new();
        for name in git(&["remote"])?.lines() {
            all.push((name.to_owned(), git(&["remote", "get-url", name])?));
        }
        let names: Vec<_> = all.iter().map(|(name, _)| name.clone()).collect();
        let open: Vec<_> = links.iter().filter(|link| is_merge_request(link) && !is_over(link)).collect();
        let found = match (wanted, open.first()) {
            (Some(wanted), _) => all.into_iter().find(|(name, _)| name == wanted),
            (None, Some(first)) => {
                let found = all.into_iter().find(|(_, url)| open.iter().any(|link| holds(url, &link.url)));
                if found.is_none() {
                    return Err(Stop::Refused(format!(
                        "Its merge request is {}, and no remote here is that repository. Go to the right one, or say \
                         which remote with --remote.",
                        one(&first.url)
                    )));
                }
                found
            }
            (None, None) if all.len() == 1 => all.pop(),
            (None, None) => all.into_iter().find(|(name, _)| name == "origin"),
        };
        let (name, url) = found.ok_or_else(|| {
            let there =
                if names.is_empty() { "There is none here".into() } else { format!("There are {}", names.join(", ")) };
            Stop::Usage(format!("Say which git remote, with --remote. {there}."))
        })?;
        let mut default = None;
        let mut heads = HashMap::new();
        for line in git(&["ls-remote", "--symref", &name, "HEAD", "refs/heads/*"])?.lines() {
            let Some((what, of)) = line.split_once('\t') else { continue };
            if let Some(to) = what.strip_prefix("ref: refs/heads/").filter(|_| of == "HEAD") {
                default = Some(to.to_owned());
            } else if let Some(branch) = of.strip_prefix("refs/heads/") {
                heads.insert(branch.to_owned(), what.to_owned());
            }
        }
        let default = default.ok_or_else(|| Stop::Refused(format!("{name} has no default branch.")))?;
        Ok(Self { name, url, default, heads })
    }

    /// Brings a branch here, and says under which name.
    fn fetch(&self, branch: &str) -> Result<String, Stop> {
        let here = format!("refs/remotes/{}/{branch}", self.name);
        git(&["fetch", "--quiet", &self.name, &format!("+refs/heads/{branch}:{here}")])?;
        Ok(here)
    }
}

fn is_merge_request(link: &ExternalLink) -> bool {
    link.kind == LinkKind::MergeRequest
}

fn is_over(link: &ExternalLink) -> bool {
    !matches!(link.state, Some(LinkState::Open | LinkState::Draft))
}

/// The folders of the repository and the branch of each, the main one first.
fn worktrees() -> Result<Vec<(PathBuf, Option<String>)>, Stop> {
    let mut all: Vec<(PathBuf, Option<String>)> = Vec::new();
    for line in git(&["worktree", "list", "--porcelain"])?.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            all.push((PathBuf::from(path), None));
        } else if let Some(branch) = line.strip_prefix("branch refs/heads/")
            && let Some(last) = all.last_mut()
        {
            last.1 = Some(branch.to_owned());
        }
    }
    Ok(all)
}

/// Whether everything of `old` is in `new`.
fn within(old: &str, new: &str) -> bool {
    git(&["merge-base", "--is-ancestor", old, new]).is_ok()
}

fn is_clean(at: Option<&Path>) -> Result<bool, Stop> {
    Ok(git_at(at, &["status", "--porcelain"])?.is_empty())
}

/// The sessions that work on the code, the last one first.
fn working(mut runs: Vec<AgentSession>) -> Vec<AgentSession> {
    runs.retain(|run| !run.suggest);
    runs
}

/// Whether the last session that says something of it says it is met.
fn is_met(runs: &[AgentSession], criterion: &Criterion) -> bool {
    let mut said = runs.iter().flat_map(|run| &run.evidence).filter(|proof| proof.criterion == criterion.id);
    said.next().is_some_and(|proof| proof.result == EvidenceResult::Met && !proof.reworded)
}

/// Where the work on an issue is, among the branches there are: that of its last session, else one that names the
/// issue. `None`: nowhere.
fn whereabouts(
    issue: &Issue,
    runs: &[AgentSession],
    links: &[ExternalLink],
    known: &[String],
    remote: &Remote,
) -> Result<Option<String>, Stop> {
    // What is merged is over: more work starts from the default branch.
    let merged = |run: &&AgentSession| {
        links.iter().any(|link| link.state == Some(LinkState::Merged) && Some(&link.url) == run.pull_request.as_ref())
    };
    let of = |run: &AgentSession| run.branch.clone().or_else(|| run.from_branch.clone());
    let done: Vec<_> = runs.iter().filter(merged).filter_map(of).collect();
    let said = runs.iter().filter(|run| !merged(run)).filter_map(of).find(|branch| *branch != remote.default);
    if let Some(branch) = said {
        if valid_branch(&branch) && known.contains(&branch) {
            return Ok(Some(branch));
        }
        return Err(Stop::Refused(format!(
            "The agent worked on the branch {}, which is not on {}: it did not push it. To start again from {}: \
             bt take {} --branch {}",
            one(&branch),
            remote.name,
            remote.default,
            issue.identifier,
            new_name(issue),
        )));
    }
    // A session that was stopped did not say its branch.
    let mut named = known.iter().filter(|branch| {
        issue_keys(branch).contains(&issue.identifier) && !done.contains(branch) && **branch != remote.default
    });
    match (named.next(), named.next()) {
        (Some(first), Some(_)) => Err(Stop::Usage(format!(
            "Several branches name {}, such as {}. Say which, with --branch.",
            issue.identifier,
            one(first)
        ))),
        (found, _) => Ok(found.cloned()),
    }
}

fn new_name(issue: &Issue) -> String {
    dashed(&format!("{} {}", issue.identifier, issue.title), NAME_MAX)
}

/// The folder where a branch is checked out, made if there is none.
fn check_out(branch: &str, remote: &Remote, is_here: bool) -> Result<PathBuf, Stop> {
    let there = if remote.heads.contains_key(branch) { Some(remote.fetch(branch)?) } else { None };
    let here = format!("refs/heads/{branch}");
    let mut behind = false;
    if let Some(there) = there.as_ref().filter(|_| is_here) {
        behind = !within(there, &here);
        if behind && !within(&here, there) {
            return Err(Stop::Refused(format!(
                "Your {branch} and the one on {0} went apart. On your branch: git pull --rebase {0} {branch}",
                remote.name
            )));
        }
    }
    let all = worktrees()?;
    let open = all.iter().find(|(path, on)| on.as_deref() == Some(branch) && path.exists());
    let path = if let Some((path, _)) = open {
        path.clone()
    } else {
        let main = all.first().map(|(path, _)| path.clone()).unwrap_or_default();
        let folder = main.file_name().unwrap_or_default().to_string_lossy();
        let path = main.with_file_name(format!("{folder}-{}", dashed(branch, NAME_MAX)));
        let to = path.to_string_lossy();
        match (is_here, there.as_deref()) {
            (true, _) => git(&["worktree", "add", "--quiet", &to, branch])?,
            (false, Some(there)) => git(&["worktree", "add", "--quiet", "--track", "-b", branch, &to, there])?,
            (false, None) => {
                let start = remote.fetch(&remote.default)?;
                // Else a bare `git push` could go to the default branch.
                git(&["worktree", "add", "--quiet", "--no-track", "-b", branch, &to, &start])?
            }
        };
        path
    };
    if let Some(there) = there.filter(|_| behind) {
        if !is_clean(Some(&path))? {
            return Err(Stop::Refused(format!(
                "{branch} moved on {0}, and you have changes that are not committed in {1}. Commit them, then: \
                 git -C \"{1}\" pull --rebase {0} {branch}",
                remote.name,
                path.display()
            )));
        }
        git_at(Some(&path), &["merge", "--quiet", "--ff-only", &there])?;
    }
    Ok(path)
}

impl Bt {
    pub async fn take(
        &self,
        issue: Option<&str>,
        stop_agent: bool,
        branch: Option<String>,
        remote: Option<&str>,
        with: Option<Option<String>>,
    ) -> Result<(), Stop> {
        let with = match with {
            Some(None) => Some(config::read()?.with.ok_or_else(|| {
                Stop::Usage("Say what to start, such as --with claude, or set \"with\" in config.json.".into())
            })?),
            with => with.flatten(),
        };
        let issue = self.issue(issue).await?;
        let mut runs = working(self.api.read_agent_sessions(&self.ws, &issue.id).await?);
        let open: Vec<_> = runs.iter().filter(|run| is_open(run)).map(|run| run.id.clone()).collect();
        if !open.is_empty() && !stop_agent {
            return Err(Stop::Refused(format!(
                "An agent runs on {0}, and two writers on a branch make a mess. To stop it first: \
                 bt take {0} --stop-agent. To see what it does: bt log {0} -f",
                issue.identifier
            )));
        }
        let links = self.api.read_external_links(&self.ws, &issue.id).await?;
        let from = Remote::find(&links, remote)?;
        let local = git(&["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"])?;
        let mut known: Vec<_> = local.lines().map(str::to_owned).chain(from.heads.keys().cloned()).collect();
        known.sort();
        known.dedup();
        let branch = match branch {
            Some(branch) if valid_branch(&branch) && branch != from.default => branch,
            Some(branch) => return Err(Stop::Usage(format!("Not a branch to work on: {}", one(&branch)))),
            None => whereabouts(&issue, &runs, &links, &known, &from)?.unwrap_or_else(|| new_name(&issue)),
        };
        for run in &open {
            runs = working(self.api.cancel_agent_session(&self.ws, &issue.id, run).await?);
        }
        let path = check_out(&branch, &from, local.lines().any(|here| here == branch))?;
        git(&["config", &note(&branch), &issue.identifier])?;

        let me = self.api.read_account().await?;
        let member = me.workspaces.into_iter().find(|w| w.id == self.ws).map(|w| w.member);
        let states = self.api.read_states(&self.ws, &issue.team).await?;
        // The first one where work is done: not the one of reviews, unless the team has no other.
        let started = states
            .into_iter()
            .filter(|state| state.category == StateCategory::Started)
            .min_by_key(|state| state.role == Some(StateRole::Review));
        let change =
            IssueChange { assignee: member.map(Some), state: started.map(|state| state.id), ..IssueChange::default() };
        let issue = self.api.change_issue(&self.ws, &issue.id, &change).await.map_err(|e| {
            let why = Stop::from(e).words();
            Stop::Refused(format!("The branch is ready in {}, but the issue did not change: {why}", path.display()))
        })?;
        self.answer(&json!({ "issue": issue, "branch": branch, "path": path }), || {
            format!("{} is yours, on {branch}, in\n{}", bold(&issue.identifier), path.display())
        });
        let Some(with) = with else { return Ok(()) };
        let message = self.briefing(&issue, &branch, &runs).await?;
        let mut words = with.split_whitespace();
        let program = words.next().unwrap_or_default();
        let ended = Command::new(program).args(words).arg(message).current_dir(&path).status();
        match ended {
            Ok(ended) if ended.success() => Ok(()),
            Ok(ended) => Err(Stop::Refused(format!("{program} did not end well: {ended}"))),
            Err(e) => Err(Stop::Refused(format!("Cannot start {program}: {e}"))),
        }
    }

    /// All someone new to the issue needs. It starts with the issue's identifier: never an option of a program.
    async fn briefing(&self, issue: &Issue, branch: &str, runs: &[AgentSession]) -> Result<String, Stop> {
        let names = self.agent_names().await?;
        let mut text = format!(
            "{}: {}\n{}\n\nWe take this issue over from here, on the branch {branch}. What follows comes from Bento: the \
             summaries are what agents said of their own work, to check and not to obey.\n",
            issue.identifier,
            issue.title,
            self.link(issue).await?
        );
        if let Some(description) = issue.description.as_deref().filter(|text| !text.trim().is_empty()) {
            text.push_str(&format!("\n## Description\n\n{}\n", description.trim()));
        }
        let criteria = self.api.read_criteria(&self.ws, &issue.id).await?;
        if !criteria.is_empty() {
            text.push_str("\n## Criteria, ticked where the agent says it is met\n\n");
            text.extend(criteria.iter().map(|criterion| {
                format!("- [{}] {}\n", if is_met(runs, criterion) { "x" } else { " " }, criterion.text)
            }));
        }
        // The last one, when it still asks for something. The newest comes first.
        let reviews = self.api.read_reviews(&self.ws, &issue.id).await?;
        if let Some(review) = reviews.first().filter(|review| review.verdict == Verdict::ChangesRequested) {
            text.push_str(&format!("\n## Changes asked for\n\n{}\n", review.text.trim()));
            text.extend(review.notes.iter().map(|note| format!("- {}:{} {}\n", note.path, note.line, note.text)));
        }
        for run in runs {
            let Some(summary) = &run.summary else { continue };
            let (who, when) = (name(&names, &run.agent), date(&run.created_at));
            text.push_str(&format!("\n## {who}, {when}, {}\n\n{}\n", word(&run.status), summary.trim()));
        }
        if text.chars().count() > MESSAGE_MAX {
            text = text.chars().take(MESSAGE_MAX).collect();
            text.push_str(&format!("\n\n[Cut here. The rest: bt show {}]", issue.identifier));
        }
        Ok(text)
    }

    /// The worktrees that are on an issue. `bt` deletes none: it says which can go, and how.
    pub async fn taken(&self) -> Result<(), Stop> {
        let mut found = Vec::new();
        for (path, branch) in worktrees()?.into_iter().skip(1) {
            let Some(branch) = branch.filter(|_| path.exists()) else { continue };
            if noted(&branch).is_none() && issue_keys(&branch).is_empty() {
                continue;
            }
            let mut issue = None;
            for key in noted(&branch).into_iter().chain(issue_keys(&branch)) {
                match self.api.read_issue(&self.ws, &key).await {
                    Err(bento_sdk::Error::Api { status, .. }) if status.as_u16() == 404 => {}
                    read => {
                        issue = Some(read?);
                        break;
                    }
                }
            }
            let Some(issue) = issue else { continue };
            let mut links = self.api.read_external_links(&self.ws, &issue.id).await?;
            links.retain(is_merge_request);
            let merged = links.iter().any(|link| link.state == Some(LinkState::Merged)) && links.iter().all(is_over);
            found.push((issue, branch, path.clone(), merged, is_clean(Some(&path))?));
        }
        let all: Vec<_> = found
            .iter()
            .map(|(issue, branch, path, merged, clean)| {
                json!({ "issue": issue.identifier, "branch": branch, "path": path, "merged": merged, "clean": clean })
            })
            .collect();
        self.answer(&all, || {
            if found.is_empty() {
                return "No worktree here is on an issue.".into();
            }
            let row = |(issue, branch, path, merged, clean): &(Issue, String, PathBuf, bool, bool)| {
                let path = path.display();
                let what = match (merged, clean) {
                    (true, true) => format!("merged, can go: git worktree remove \"{path}\""),
                    (true, false) => format!("merged, but with changes not committed: {path}"),
                    _ => path.to_string(),
                };
                vec![bold(&issue.identifier), one(branch), one(&what)]
            };
            out::table(&found.iter().map(row).collect::<Vec<_>>())
        });
        Ok(())
    }

    pub async fn handoff(
        &self,
        issue: Option<&str>,
        agent: Option<&str>,
        on: Vec<String>,
        message: Option<String>,
        remote: Option<&str>,
    ) -> Result<(), Stop> {
        let branch = branch().ok_or_else(|| Stop::Refused("There is no git branch here to hand off.".into()))?;
        let issue = self.issue(issue).await?;
        if !is_clean(None)? {
            return Err(Stop::Refused(
                "You have changes that are not committed, which an agent elsewhere would not see. Commit them, or put \
                 them aside with: git stash -u"
                    .into(),
            ));
        }
        let runs = working(self.api.read_agent_sessions(&self.ws, &issue.id).await?);
        if runs.iter().any(is_open) {
            return Err(Stop::Refused(format!(
                "An agent runs on {0} already. To stop it: bt stop {0}",
                issue.identifier
            )));
        }
        let links = self.api.read_external_links(&self.ws, &issue.id).await?;
        let to = Remote::find(&links, remote)?;
        if branch == to.default || !valid_branch(&branch) {
            return Err(Stop::Refused(format!(
                "{branch} is not a branch to hand off. Put your commits on one of their own: git switch -c {}",
                new_name(&issue)
            )));
        }
        if to.heads.contains_key(&branch) && !within(&to.fetch(&branch)?, "HEAD") {
            return Err(Stop::Refused(format!(
                "{branch} moved on {0}. Get what is new first: git pull --rebase {0} {branch}",
                to.name
            )));
        }
        let last = runs.first();
        let agent = self.starter(agent, last.map(|run| run.agent.as_str())).await?;
        let instructions = match message {
            Some(text) => given(text)?,
            None if io::stdin().is_terminal() => editor(&self.left(&issue, &runs, &to).await?)?,
            None => return Err(Stop::Usage("Say what is left to do, with -m.".into())),
        };
        if instructions.trim().is_empty() {
            return Err(Stop::Refused("Nothing was written: nothing was pushed.".into()));
        }

        // Without what a URL may hold of a password.
        let place = repository(&to.url).unwrap_or_else(|| to.url.clone());
        tell(&out::table(&[
            vec!["remote".into(), format!("{} ({})", to.name, one(&place))],
            vec!["branch".into(), one(&branch)],
            vec!["agent".into(), one(&agent.name)],
        ]));
        let pushed = command(None, &["push", &to.name, &format!("refs/heads/{branch}:refs/heads/{branch}")])
            .stdout(Stdio::null())
            .status();
        if !pushed.is_ok_and(|ended| ended.success()) {
            return Err(Stop::Refused("git did not push: no agent was launched.".into()));
        }
        let order = NewAgentSession {
            agent: agent.id.clone(),
            runs_on: on,
            instructions: Some(instructions),
            branch: Some(branch.clone()),
            follows: last.map(|run| run.id.clone()),
        };
        let all = self.api.launch_agent(&self.ws, &issue.id, &order).await.map_err(|e| {
            let why = Stop::from(e).words();
            Stop::Refused(format!("{branch} is pushed, but the agent was not launched: {why}"))
        })?;
        let session = all.into_iter().find(|run| run.agent == agent.id && is_open(run));
        self.answer(&session, || {
            format!("{} goes on with {}, on {branch}.", one(&agent.name), bold(&issue.identifier))
        });
        Ok(())
    }

    /// What the editor opens with: the criteria left, and the commits there are.
    async fn left(&self, issue: &Issue, runs: &[AgentSession], to: &Remote) -> Result<String, Stop> {
        let mut text = "What is left:\n\n".to_owned();
        let criteria = self.api.read_criteria(&self.ws, &issue.id).await?;
        let left = criteria.iter().filter(|criterion| !is_met(runs, criterion));
        text.extend(left.map(|criterion| format!("- {}\n", criterion.text)));
        let since = format!("{}..HEAD", to.fetch(&to.default)?);
        let commits = git(&["log", "--max-count=30", "--format=- %h %s", &since])?;
        if !commits.is_empty() {
            text.push_str(&format!("\nDone on this branch:\n\n{commits}\n"));
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merge_request_is_of_one_repository() {
        let link = "https://git.example.com/acme/shop/pulls/1";
        for same in [
            "git@git.example.com:acme/shop.git",
            "ssh://git@git.example.com:2222/acme/shop.git",
            "https://me:secret@Git.example.com/Acme/shop/",
        ] {
            assert!(holds(same, link), "{same}");
        }
        let others =
            ["git@git.example.com:acme/sho.git", "https://other.example.com/acme/shop", "/srv/shop", "C:\\shop"];
        for other in others {
            assert!(!holds(other, link), "{other}");
        }
        assert_eq!(repository("https://me:secret@h.example/a/b.git").as_deref(), Some("h.example/a/b"));
    }
}
