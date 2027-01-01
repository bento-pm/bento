//! What lands in the inboxes, by email (#244). The notification is written in the transaction of what happened
//! (ADR-0007); this job follows the inbox rows, so a slow or broken SMTP server never holds up a request.

use bento_domain::ports::{InboxStore, Mailer, Result};
use bento_domain::{EmailNotifications, Kind, Mailing, Notification, NotificationId};
use chrono::{DateTime, Utc};

use crate::api::mail::unsubscribe_link;
use crate::words;
use crate::workspace::public_url;

/// People taken at once.
const BATCH: u16 = 50;

/// Sends what is due at `now`. What could not be sent is put back for the next pass. Returns how many emails went.
pub async fn send_due(inbox: &dyn InboxStore, mailer: &dyn Mailer, now: DateTime<Utc>) -> Result<u64> {
    let mut sent = 0u64;
    loop {
        let due = inbox.take_mailings(now, BATCH).await?;
        let mut failed = false;
        for mailing in &due {
            let unsubscribe = unsubscribe_link(&mailing.unsubscribe_token);
            for (subject, text, ids) in emails(mailing) {
                match mailer.send(&mailing.email, &subject, &text, Some(&unsubscribe)).await {
                    Ok(()) => sent = sent.saturating_add(1),
                    Err(e) => {
                        failed = true;
                        tracing::warn!(error = ?e, "cannot send an email of notifications, next try in a minute");
                        inbox.untake_mailing(&ids).await?;
                    }
                }
            }
        }
        // After a failure, what was put back would be taken again at once.
        if failed || due.len() < usize::from(BATCH) {
            return Ok(sent);
        }
    }
}

/// The subject, text and notifications of each email: one per notification, or one digest.
fn emails(mailing: &Mailing) -> Vec<(String, String, Vec<NotificationId>)> {
    let language = mailing.language.as_deref();
    let footer = footer(language, mailing.choice);
    match (mailing.choice, mailing.notifications.as_slice()) {
        (EmailNotifications::All, list) | (_, list @ [_]) => list
            .iter()
            .map(|(workspace, n)| {
                let text = format!("{}\n\n{footer}", item(language, workspace, n));
                (subject(language, n), text, vec![n.id])
            })
            .collect(),
        (_, list) => {
            let items: Vec<String> = list.iter().map(|(workspace, n)| item(language, workspace, n)).collect();
            let subject = words::plural(language, "digest.subject", list.len());
            let hi = words::text(language, "hi", &[("name", &mailing.name)]);
            let text = format!("{hi}\n\n{}\n\n{footer}", items.join("\n\n"));
            vec![(subject, text, list.iter().map(|(_, n)| n.id).collect())]
        }
    }
}

fn subject(language: Option<&str>, n: &Notification) -> String {
    match &n.issue {
        Some(issue) => format!("{} {}", issue.identifier, issue.title),
        None => line(language, n),
    }
}

/// What happened, the issue, and the link that opens it.
fn item(language: Option<&str>, workspace: &str, n: &Notification) -> String {
    let base = public_url();
    let base = base.trim_end_matches('/');
    match &n.issue {
        Some(issue) => format!(
            "{}\n{} {}\n{base}/{workspace}/issue/{}",
            line(language, n),
            issue.identifier,
            issue.title,
            issue.identifier
        ),
        None => format!("{}\n{base}/inbox", line(language, n)),
    }
}

fn line(language: Option<&str>, n: &Notification) -> String {
    let who = n.actor.as_ref().map_or("Bento", |actor| actor.name.as_str());
    let an_issue = words::text(language, "an-issue", &[]);
    let what = n.issue.as_ref().map_or(an_issue.as_str(), |issue| issue.identifier.as_str());
    let payload = |key: &str| n.payload.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    let say = |key: &str| words::text(language, key, &[("who", &who), ("what", &what)]);
    let said = |key: &str| {
        let comment = n.comment.as_deref().unwrap_or_default();
        let first = comment.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
        words::text(language, key, &[("who", &who), ("what", &what), ("first", &first)])
    };
    match n.kind {
        Kind::Assigned => say("assigned"),
        Kind::Commented => said("commented"),
        Kind::Mentioned if n.comment.is_some() => said("mentioned-comment"),
        Kind::Mentioned => say("mentioned"),
        Kind::StateChanged => words::text(
            language,
            "state-changed",
            &[("who", &who), ("what", &what), ("from", &payload("from")), ("to", &payload("to"))],
        ),
        Kind::AutoClosed => say("auto-closed"),
        Kind::AnswerWanted => say("answer-wanted"),
        Kind::ReviewWanted => say("review-wanted"),
        Kind::MergeRefused => say("merge-refused"),
        Kind::SlaNear => say("sla-near"),
        Kind::BudgetNear => say("budget-near"),
        Kind::SlaMissed => say("sla-missed"),
        Kind::Reminder => say("reminder"),
    }
}

fn footer(language: Option<&str>, choice: EmailNotifications) -> String {
    let key = match choice {
        EmailNotifications::All => "footer.all",
        EmailNotifications::Hourly => "footer.hourly",
        EmailNotifications::Daily | EmailNotifications::None => "footer.daily",
    };
    let link = format!("{}/settings/preferences", public_url().trim_end_matches('/'));
    format!("--\n{}", words::text(language, key, &[("link", &link)]))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use bento_domain::ports::StoreError;
    use bento_domain::{Actor, IssueId, IssueSummary, MemberId, StateCategory, WorkspaceId};
    use serde_json::json;

    use super::*;

    fn notification(kind: Kind, title: &str) -> Notification {
        Notification {
            id: NotificationId::new(),
            kind,
            actor: Some(Actor { member: MemberId::new(), user: None, name: "Ann".into(), avatar_key: None }),
            issue: Some(IssueSummary {
                id: IssueId::new(),
                identifier: "ENG-1".into(),
                title: title.into(),
                state: "Todo".into(),
                category: StateCategory::Unstarted,
                color: "gray".into(),
            }),
            comment: Some("\nOn it\nmore".into()),
            payload: json!({ "from": "Todo", "to": "Done" }),
            created_at: Utc::now(),
            read_at: None,
            snoozed_until: None,
            returned_at: None,
        }
    }

    fn mailing(choice: EmailNotifications, kinds: &[Kind]) -> Mailing {
        Mailing {
            email: "bob@b.c".into(),
            name: "Bob".into(),
            choice,
            language: None,
            unsubscribe_token: "t0k3n".into(),
            notifications: kinds.iter().map(|kind| ("acme".to_owned(), notification(*kind, "Fix it"))).collect(),
        }
    }

    #[test]
    fn each_one_or_a_digest_with_its_links() {
        let all = emails(&mailing(EmailNotifications::All, &[Kind::Assigned, Kind::Commented]));
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0, "ENG-1 Fix it");
        assert!(
            all[0].1.starts_with("Ann assigned ENG-1 to you\nENG-1 Fix it\nhttp://localhost:8080/acme/issue/ENG-1")
        );
        assert!(all[1].1.starts_with("Ann commented on ENG-1: On it\n"), "{}", all[1].1);
        assert!(all[1].1.contains("an email for each notification"));

        let digest = emails(&mailing(EmailNotifications::Daily, &[Kind::StateChanged, Kind::SlaMissed]));
        let [(subject, text, ids)] = digest.as_slice() else { panic!("{digest:?}") };
        assert_eq!((subject.as_str(), ids.len()), ("2 new notifications in Bento", 2));
        assert!(text.starts_with("Hi Bob,\n\nAnn moved ENG-1 from Todo to Done\n"), "{text}");
        assert!(text.contains("The deadline of ENG-1 was missed") && text.contains("a day at most"));

        let one = emails(&mailing(EmailNotifications::Hourly, &[Kind::AnswerWanted]));
        assert_eq!(one[0].0, "ENG-1 Fix it", "a digest of one is the email of one");

        let mut mention = mailing(EmailNotifications::All, &[Kind::Mentioned, Kind::Mentioned]);
        mention.notifications[1].1.comment = None;
        for (language, comment, description) in [
            (None, "Ann mentioned you in a comment on ENG-1: On it\n", "Ann mentioned you in ENG-1\n"),
            (
                Some("fr".to_owned()),
                "Ann vous a mentionné dans un commentaire sur ENG-1 : On it\n",
                "Ann vous a mentionné dans ENG-1\n",
            ),
        ] {
            let sent = emails(&Mailing { language, ..mention.clone() });
            assert!(sent[0].1.starts_with(comment) && sent[1].1.starts_with(description), "{sent:?}");
        }

        let french = Mailing {
            language: Some("fr".into()),
            ..mailing(EmailNotifications::Daily, &[Kind::Assigned, Kind::SlaNear])
        };
        let [(subject, text, _)] = emails(&french).try_into().unwrap();
        assert_eq!(subject, "2 nouvelles notifications dans Bento");
        assert!(text.starts_with("Bonjour Bob,\n\nAnn vous a assigné ENG-1\n"), "{text}");
        assert!(text.contains("L’échéance de ENG-1 approche") && text.contains("au plus un e-mail par jour"));
    }

    /// Hands out its mailings once, and records what is put back.
    #[derive(Default)]
    struct Inbox {
        due: Mutex<Vec<Mailing>>,
        untaken: Mutex<Vec<NotificationId>>,
    }

    #[async_trait]
    impl InboxStore for Inbox {
        async fn notifications(&self, _: WorkspaceId, _: MemberId, _: u16) -> Result<Vec<Notification>> {
            Err(StoreError::NotFound)
        }
        async fn set_read(&self, _: WorkspaceId, _: MemberId, _: NotificationId, _: bool) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn archive(&self, _: WorkspaceId, _: MemberId, _: NotificationId) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn read_all(&self, _: WorkspaceId, _: MemberId) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn attention(&self, _: WorkspaceId, _: MemberId) -> Result<Vec<bento_domain::AttentionItem>> {
            Err(StoreError::NotFound)
        }
        async fn dismiss(&self, _: WorkspaceId, _: MemberId, _: bento_domain::AgentSessionId) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn snoozed(&self, _: WorkspaceId, _: MemberId, _: u16) -> Result<Vec<Notification>> {
            Err(StoreError::NotFound)
        }
        async fn snooze(&self, _: WorkspaceId, _: MemberId, _: NotificationId, _: Option<DateTime<Utc>>) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn remind(&self, _: WorkspaceId, _: MemberId, _: IssueId, _: DateTime<Utc>) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn wake(&self, _: DateTime<Utc>) -> Result<u64> {
            Err(StoreError::NotFound)
        }
        async fn subscribed(&self, _: WorkspaceId, _: MemberId, _: IssueId) -> Result<bool> {
            Err(StoreError::NotFound)
        }
        async fn subscribe(&self, _: WorkspaceId, _: MemberId, _: IssueId, _: bool) -> Result<()> {
            Err(StoreError::NotFound)
        }
        async fn purge_archived(&self, _: DateTime<Utc>) -> Result<u64> {
            Err(StoreError::NotFound)
        }
        async fn take_mailings(&self, _: DateTime<Utc>, limit: u16) -> Result<Vec<Mailing>> {
            assert_eq!(limit, BATCH);
            Ok(std::mem::take(&mut *self.due.lock().unwrap()))
        }
        async fn untake_mailing(&self, ids: &[NotificationId]) -> Result<()> {
            self.untaken.lock().unwrap().extend_from_slice(ids);
            Ok(())
        }
    }

    /// Refuses the address `refused`, and keeps what it sent.
    struct Outbox {
        refused: &'static str,
        sent: Mutex<Vec<(String, Option<String>)>>,
    }

    #[async_trait]
    impl Mailer for Outbox {
        async fn check(&self) -> Result<()> {
            Ok(())
        }
        async fn send(&self, to: &str, _: &str, _: &str, unsubscribe: Option<&str>) -> Result<()> {
            if to == self.refused {
                return Err(StoreError::Invalid("refused".into()));
            }
            self.sent.lock().unwrap().push((to.into(), unsubscribe.map(Into::into)));
            Ok(())
        }
    }

    #[tokio::test]
    async fn what_cannot_be_sent_is_put_back_and_the_rest_goes() {
        let refused = Mailing { email: "gone@b.c".into(), ..mailing(EmailNotifications::Hourly, &[Kind::Assigned]) };
        let back = refused.notifications[0].1.id;
        let fine = mailing(EmailNotifications::Hourly, &[Kind::Assigned, Kind::Commented]);
        let inbox = Inbox { due: Mutex::new(vec![refused, fine]), ..Inbox::default() };
        let outbox = Outbox { refused: "gone@b.c", sent: Mutex::default() };
        assert_eq!(send_due(&inbox, &outbox, Utc::now()).await.unwrap(), 1);
        assert_eq!(inbox.untaken.into_inner().unwrap(), [back]);
        let link = Some("http://localhost:8080/api/v1/unsubscribe/t0k3n".to_owned());
        assert_eq!(outbox.sent.into_inner().unwrap(), [("bob@b.c".to_owned(), link)]);
    }
}
