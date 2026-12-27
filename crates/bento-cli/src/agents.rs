//! Launching agents, following them, answering them.

use std::collections::HashMap;
use std::io::{self, BufRead, IsTerminal};
use std::time::Duration;

use bento_sdk::types::{
    Agent, AgentSession, NewAgentSession, SessionAnswer, SessionLogEntry, SessionStatus, SessionWithIssue,
};
use serde_json::json;

use crate::out::{self, bold, dim, one, say, tell};
use crate::{Bt, Stop, date, given, names, same, word};

/// Between two looks at a session that goes on.
const TURN: Duration = Duration::from_secs(2);

pub fn dollars(micros: i64) -> String {
    let cents = micros.max(0).checked_div(10_000).unwrap_or_default();
    format!("${}.{:02}", cents.checked_div(100).unwrap_or_default(), cents.checked_rem(100).unwrap_or_default())
}

pub fn is_open(session: &AgentSession) -> bool {
    matches!(session.status, SessionStatus::Pending | SessionStatus::Running | SessionStatus::Waiting)
}

/// Ids of the agents, and their names.
pub type Names = HashMap<String, String>;

pub fn name(names: &Names, agent: &str) -> String {
    names.get(agent).map_or_else(|| "an agent".into(), |name| one(name))
}

/// A session on one row, and its issue.
pub fn session_row(run: &SessionWithIssue, names: &Names) -> Vec<String> {
    let session = &run.session;
    let said = session.waiting_for.as_ref().filter(|_| session.status == SessionStatus::Waiting);
    vec![
        bold(&run.issue.identifier),
        word(&session.status),
        name(names, &session.agent),
        dollars(session.cost_micros),
        said.map_or_else(|| one(&run.issue.title), |asks| format!("asks: {}", one(asks))),
    ]
}

/// A step, its text under it.
fn step(entry: &SessionLogEntry) -> String {
    let tool = entry.tool.as_deref().map(|tool| format!(" {}", one(tool))).unwrap_or_default();
    let text = entry.text.as_deref().unwrap_or_default().trim_end().replace('\n', "\n  ");
    format!("{} {}{tool} {text}\n", dim(&date(&entry.at)), bold(&one(&entry.kind)))
}

/// The answer someone means: one of the choices, by its number or its text, or their own words when there are none.
fn chosen(choices: &[String], typed: &str) -> Option<String> {
    let typed = typed.trim();
    if choices.is_empty() {
        return Some(typed.to_owned()).filter(|typed| !typed.is_empty());
    }
    let by_text = choices.iter().find(|choice| same(choice, typed));
    let by_number = || choices.get(typed.parse::<usize>().ok()?.checked_sub(1)?);
    by_text.or_else(by_number).cloned()
}

impl Bt {
    pub async fn agent_names(&self) -> Result<Names, Stop> {
        Ok(self.api.read_agents(&self.ws).await?.into_iter().map(|agent| (agent.id, agent.name)).collect())
    }

    pub async fn agents(&self) -> Result<(), Stop> {
        let all = self.api.read_agents(&self.ws).await?;
        let runners = self.api.read_runners(&self.ws, Some(true)).await?;
        let names: Names = all.iter().map(|agent| (agent.id.clone(), agent.name.clone())).collect();
        let mine: Vec<Agent> = all.into_iter().filter(|agent| agent.may_start).collect();
        self.answer(&json!({ "agents": mine, "runners": runners }), || {
            let mut text = format!("{}\n", bold("Agents you may start"));
            text.push_str(if mine.is_empty() { "None.\n" } else { "" });
            text.push_str(&out::table(
                &mine.iter().map(|agent| vec![one(&agent.name), word(&agent.mode)]).collect::<Vec<_>>(),
            ));
            text.push_str(&format!("\n{}\n", bold("Machines online")));
            text.push_str(if runners.is_empty() { "None.\n" } else { "" });
            let rows = runners.iter().map(|runner| {
                let labels = runner.labels.iter().map(|label| one(label)).collect::<Vec<_>>().join(", ");
                let runs = format!("runs {}", runner.running);
                vec![one(&runner.name), runs, format!("for {}", name(&names, &runner.agent)), labels]
            });
            text + &out::table(&rows.collect::<Vec<_>>())
        });
        Ok(())
    }

    /// The agent they mean: the one named, else the one that ran `before`, else the only one they may start.
    pub async fn starter(&self, named: Option<&str>, before: Option<&str>) -> Result<Agent, Stop> {
        let mut mine = self.api.read_agents(&self.ws).await?;
        mine.retain(|agent| agent.may_start);
        let there = || names(mine.iter().map(|agent| &agent.name));
        if let Some(wanted) = named {
            return mine.iter().find(|agent| same(&agent.name, wanted)).cloned().ok_or_else(|| {
                Stop::Usage(format!("No agent {} that you may start. There are {}.", one(wanted), there()))
            });
        }
        if let Some(again) = mine.iter().find(|agent| Some(agent.id.as_str()) == before) {
            return Ok(again.clone());
        }
        match mine.as_slice() {
            [only] => Ok(only.clone()),
            [] => Err(Stop::Refused("You may start no agent.".into())),
            _ => Err(Stop::Usage(format!("Say which agent, with --agent: {}.", there()))),
        }
    }

    pub async fn launch(
        &mut self,
        issue: Option<&str>,
        agent: Option<&str>,
        on: Vec<String>,
        message: Option<String>,
        wait: bool,
    ) -> Result<(), Stop> {
        let issue = self.issue(issue).await?;
        let agent = self.starter(agent, None).await?;
        let order = NewAgentSession {
            agent: agent.id.clone(),
            runs_on: on,
            instructions: message.map(given).transpose()?,
            branch: None,
            follows: None,
        };
        // The last one opened comes first.
        let all = self.api.launch_agent(&self.ws, &issue.id, &order).await?;
        let session = all.into_iter().find(|run| run.agent == agent.id && is_open(run));
        let session = session.ok_or_else(|| Stop::Refused("The session is over already.".into()))?;
        if !wait {
            self.answer(&session, || {
                format!("{} runs {}: a machine takes it when one is free.", one(&agent.name), bold(&issue.identifier))
            });
            return Ok(());
        }
        let ended = self.wait_for(&session.id, &issue.identifier).await?;
        self.answer(&ended, || {
            let facts = format!("{} {} · {}", bold(&issue.identifier), word(&ended.status), dollars(ended.cost_micros));
            let said = ended.summary.iter().chain(&ended.pull_request).map(|said| format!("\n{}", one(said)));
            facts + &said.collect::<String>()
        });
        match ended.status {
            SessionStatus::Succeeded => Ok(()),
            _ => Err(Stop::Refused(format!("The session ended as {}.", word(&ended.status)))),
        }
    }

    async fn wait_for(&mut self, session: &str, issue: &str) -> Result<AgentSession, Stop> {
        let (mut asked, mut cut) = (None, false);
        loop {
            match self.look(session, &mut cut).await? {
                Some(run) if !is_open(&run) => return Ok(run),
                Some(run) => {
                    if run.waiting_for.is_some() && run.waiting_for != asked {
                        let asks = run.waiting_for.as_deref().unwrap_or_default();
                        tell(&format!("It asks: {}\nAnswer with: bt answer {issue}", one(asks)));
                    }
                    asked = run.waiting_for;
                }
                None => {}
            }
            tokio::time::sleep(TURN).await;
        }
    }

    /// The session as it is. `None`: the server does not answer, said once, and it is worth trying again.
    async fn look(&mut self, session: &str, cut: &mut bool) -> Result<Option<AgentSession>, Stop> {
        let found = async {
            self.renew().await?;
            Ok(self.api.read_agent_session(&self.ws, session).await?.session)
        };
        still(found.await, cut)
    }

    pub async fn sessions(&self, all: bool) -> Result<(), Stop> {
        let found = self.api.read_seen_sessions(&self.ws, None, None, None, Some(all)).await?;
        let names = self.agent_names().await?;
        self.answer(&found, || {
            if found.is_empty() {
                return if all { "No session.".into() } else { "No session is open.".into() };
            }
            out::table(&found.iter().map(|run| session_row(run, &names)).collect::<Vec<_>>())
        });
        Ok(())
    }

    pub async fn log(&mut self, issue: Option<&str>, follow: bool) -> Result<(), Stop> {
        let issue = self.issue(issue).await?;
        // The last one opened comes first.
        let runs = self.api.read_agent_sessions(&self.ws, &issue.id).await?;
        let run = runs.into_iter().next();
        let run = run.ok_or_else(|| Stop::Refused(format!("No agent ran {} yet.", issue.identifier)))?;

        let mut before: Option<String> = None;
        let mut entries: Vec<SessionLogEntry> = Vec::new();
        loop {
            let page = self.api.read_session_log(&self.ws, &issue.id, &run.id, None, before.as_deref()).await?;
            entries = page.entries.into_iter().chain(entries).collect();
            before = page.earlier;
            if before.is_none() {
                break;
            }
        }
        if !follow {
            self.answer(&entries, || entries.iter().map(step).collect());
            return Ok(());
        }
        // One object a line: a list would only end with the session.
        let json = self.json;
        let print = |entries: &[SessionLogEntry]| {
            for entry in entries {
                if json { say(&out::json(entry).replace('\n', "")) } else { say(&step(entry)) }
            }
        };
        print(&entries);
        let mut last = entries.last().map(|entry| entry.id.clone());
        let mut cut = false;
        loop {
            // First: what it did before it ended is in the pages read after.
            let Some(now) = self.look(&run.id, &mut cut).await? else {
                tokio::time::sleep(TURN).await;
                continue;
            };
            loop {
                let page = self.api.read_session_log(&self.ws, &issue.id, &run.id, last.as_deref(), None).await;
                // The next look says that the line is cut, and `last` is where to go on from.
                let Some(page) = still(page.map_err(Stop::from), &mut cut)? else { break };
                print(&page.entries);
                last = page.next.clone().or_else(|| page.entries.last().map(|entry| entry.id.clone())).or(last);
                if page.next.is_none() {
                    if !is_open(&now) {
                        return Ok(());
                    }
                    break;
                }
            }
            tokio::time::sleep(TURN).await;
        }
    }

    pub async fn reply(&self, issue: Option<&str>, answer: Option<String>) -> Result<(), Stop> {
        let issue = self.issue(issue).await?;
        let runs = self.api.read_agent_sessions(&self.ws, &issue.id).await?;
        let run = runs.into_iter().find(|run| run.status == SessionStatus::Waiting);
        let run = run.ok_or_else(|| Stop::Refused(format!("No agent waits on {}.", issue.identifier)))?;
        let choices = || {
            let numbered = run.choices.iter().zip(1_u32..);
            numbered.map(|(choice, n)| format!("  {n}. {}\n", one(choice))).collect::<String>()
        };
        let typed = match answer {
            Some(typed) => typed,
            None => {
                let asks = run.waiting_for.as_deref().unwrap_or("It waits for you.");
                self.answer(&run, || format!("{} {asks}\n{}", bold(&issue.identifier), choices()));
                if self.json || !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
                    return Ok(());
                }
                tell("Your answer, or nothing to leave it:");
                let mut typed = String::new();
                io::stdin().lock().read_line(&mut typed).map_err(|e| Stop::Refused(e.to_string()))?;
                if typed.trim().is_empty() {
                    return Ok(());
                }
                typed
            }
        };
        let answer = chosen(&run.choices, &typed)
            .ok_or_else(|| Stop::Usage(format!("Not one of its choices: {}\n{}", one(&typed), choices())))?;
        let sent = SessionAnswer { answer: answer.clone() };
        let after = self.api.answer_agent_session(&self.ws, &issue.id, &run.id, &sent).await?;
        let after = after.into_iter().find(|other| other.id == run.id);
        self.answer(&after, || format!("Answered {}: {}", bold(&issue.identifier), one(&answer)));
        Ok(())
    }

    pub async fn halt(&self, issue: Option<&str>) -> Result<(), Stop> {
        let issue = self.issue(issue).await?;
        let open = self.api.read_agent_sessions(&self.ws, &issue.id).await?.into_iter().filter(is_open);
        let open: Vec<_> = open.collect();
        if open.is_empty() {
            return Err(Stop::Refused(format!("No session is open on {}.", issue.identifier)));
        }
        let mut after = Vec::new();
        for run in &open {
            after = self.api.cancel_agent_session(&self.ws, &issue.id, &run.id).await?;
        }
        after.retain(|run| open.iter().any(|stopped| stopped.id == run.id));
        self.answer(&after, || format!("Stopped {}.", bold(&issue.identifier)));
        Ok(())
    }
}

/// `None` when it is only that the server does not answer now, which is said once.
pub fn still<T>(found: Result<T, Stop>, cut: &mut bool) -> Result<Option<T>, Stop> {
    match found {
        Ok(found) => {
            *cut = false;
            Ok(Some(found))
        }
        Err(Stop::Offline(why)) => {
            if !*cut {
                tell(&dim(&format!("{why}. Trying again…")));
            }
            *cut = true;
            Ok(None)
        }
        Err(other) => Err(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_a_choice_by_its_text_or_its_number() {
        let choices = ["Yes".to_owned(), "No".to_owned(), "1".to_owned()];
        assert_eq!(chosen(&choices, " yes\n").as_deref(), Some("Yes"));
        assert_eq!(chosen(&choices, "2").as_deref(), Some("No"));
        assert_eq!(chosen(&choices, "1").as_deref(), Some("1"), "its text first");
        assert_eq!((chosen(&choices, "0"), chosen(&choices, "4"), chosen(&choices, "")), (None, None, None));
        assert_eq!(chosen(&[], " In a file \n").as_deref(), Some("In a file"));
        assert_eq!(chosen(&[], " \n"), None);
    }

    #[test]
    fn a_cost_is_in_dollars() {
        assert_eq!((dollars(0), dollars(1_234_567)), ("$0.00".into(), "$1.23".into()));
    }
}
