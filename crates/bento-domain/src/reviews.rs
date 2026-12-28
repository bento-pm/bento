use std::fmt::Write;

use chrono::{DateTime, Utc};

use crate::links::named;
use crate::{AgentSessionId, AttachmentId, IssueId, MemberId, ReviewId, RuleSignature};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Approved,
    ChangesRequested,
}
named!(Verdict { Approved => "approved", ChangesRequested => "changes_requested" });

/// Which version of a file the line of a note is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Old,
    New,
}
named!(Side { Old => "old", New => "new" });

/// A remark on a line of the diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewNote {
    pub path: String,
    /// From 1.
    pub line: i32,
    pub side: Side,
    pub text: String,
}

/// What a person decided on a merge request (ADR-0035).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewReview {
    pub issue: IssueId,
    /// Of the link of the merge request.
    pub url: String,
    /// The commit they read.
    pub head: String,
    pub verdict: Verdict,
    /// Markdown, maybe empty.
    pub text: String,
    pub notes: Vec<ReviewNote>,
    /// The application they decided through. `None`: Bento itself.
    pub via: Option<String>,
}

impl NewReview {
    /// What an agent is told to change: the text, and every note with its file and line.
    pub fn instructions(&self) -> String {
        let mut said = self.text.clone();
        if !self.notes.is_empty() {
            if !said.is_empty() {
                said.push_str("\n\n");
            }
            _ = write!(said, "Notes on {} at {}:", self.url, self.head);
        }
        for note in &self.notes {
            let old = if note.side == Side::Old { ", before the change" } else { "" };
            _ = write!(said, "\n\n`{}` line {}{old}:\n\n{}", note.path, note.line, note.text);
        }
        said
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub id: ReviewId,
    /// `None`: a rule approved, and `rule` says which.
    pub author: Option<MemberId>,
    pub rule: Option<RuleSignature>,
    /// The session behind the merge request at the time.
    pub session: Option<AgentSessionId>,
    pub said: NewReview,
    /// The diff of the merge request at the time, until it is closed.
    pub diff: Option<AttachmentId>,
    pub created_at: DateTime<Utc>,
    /// The merge request is at another commit now, or is no longer linked.
    pub outdated: bool,
    /// A later one is of the same commit. The one that counts is neither outdated nor replaced.
    pub replaced: bool,
}

/// What a review did about the agent behind the merge request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SentBack {
    /// It approved, or no agent made it.
    No,
    /// The agent goes on from there, with the review as its instructions.
    To(AgentSessionId),
    /// The reviewer may not start this agent (ADR-0016).
    NotGranted,
    /// The agent has a session open on the issue already.
    Busy,
    /// The agent is deactivated, or no longer sees the issue.
    Gone,
    /// The budget of the month is spent, or the agent says no cost where one is wanted.
    OverBudget,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_is_told_every_note() {
        let note = |line, side, text: &str| ReviewNote { path: "src/a.rs".into(), line, side, text: text.into() };
        let mut review = NewReview {
            issue: IssueId::new(),
            url: "https://g.example/1".into(),
            head: "abc".into(),
            verdict: Verdict::ChangesRequested,
            text: "Almost.".into(),
            notes: vec![note(3, Side::New, "Why?"), note(9, Side::Old, "Keep it.")],
            via: None,
        };
        let notes = "Notes on https://g.example/1 at abc:\n\n`src/a.rs` line 3:\n\nWhy?\n\n\
                     `src/a.rs` line 9, before the change:\n\nKeep it.";
        assert_eq!(review.instructions(), format!("Almost.\n\n{notes}"));
        review.text.clear();
        assert_eq!(review.instructions(), notes);
        review.notes.clear();
        assert_eq!(review.instructions(), "");
    }
}
