//! What lands in the inboxes, by email (#244). The notification is written in the transaction of what happened
//! (ADR-0007); this job follows the inbox rows, so a slow or broken SMTP server never holds up a request.

use bento_domain::ports::{InboxStore, Mailer, Result};
use bento_domain::{EmailNotifications, Kind, Mailing, Notification, NotificationId};
use chrono::{DateTime, Utc};

use crate::api::mail::unsubscribe_link;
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
    let footer = footer(mailing.choice);
    match (mailing.choice, mailing.notifications.as_slice()) {
        (EmailNotifications::All, list) | (_, list @ [_]) => list
            .iter()
            .map(|(workspace, n)| {
                let text = format!("{}\n\n{footer}", item(workspace, n));
                (subject(n), text, vec![n.id])
            })
            .collect(),
        (_, list) => {
            let items: Vec<String> = list.iter().map(|(workspace, n)| item(workspace, n)).collect();
            let subject = format!("{} new notifications in Bento", list.len());
            let text = format!("Hi {},\n\n{}\n\n{footer}", mailing.name, items.join("\n\n"));
            vec![(subject, text, list.iter().map(|(_, n)| n.id).collect())]
        }
    }
}

fn subject(n: &Notification) -> String {
    match &n.issue {
        Some(issue) => format!("{} {}", issue.identifier, issue.title),
        None => line(n),
    }
}

/// What happened, the issue, and the link that opens it.
fn item(workspace: &str, n: &Notification) -> String {
    let base = public_url();
    let base = base.trim_end_matches('/');
    match &n.issue {
        Some(issue) => {
            format!("{}\n{} {}\n{base}/{workspace}/issue/{}", line(n), issue.identifier, issue.title, issue.identifier)
        }
        None => format!("{}\n{base}/inbox", line(n)),
    }
}

fn line(n: &Notification) -> String {
    let who = n.actor.as_ref().map_or("Bento", |actor| actor.name.as_str());
    let what = n.issue.as_ref().map_or("an issue", |issue| issue.identifier.as_str());
    let payload = |key: &str| n.payload.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    match n.kind {
        Kind::Assigned => format!("{who} assigned {what} to you"),
        Kind::Commented => {
            let comment = n.comment.as_deref().unwrap_or_default();
            let first = comment.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
            format!("{who} commented on {what}: {first}")
        }
        Kind::StateChanged => format!("{who} moved {what} from {} to {}", payload("from"), payload("to")),
        Kind::AutoClosed => format!("{what} was closed by itself: its run had nothing to do"),
        Kind::AnswerWanted => format!("{who} waits for your answer on {what}"),
        Kind::SlaNear => format!("The deadline of {what} is near"),
        Kind::SlaMissed => format!("The deadline of {what} was missed"),
    }
}

fn footer(choice: EmailNotifications) -> String {
    let how = match choice {
        EmailNotifications::All => "an email for each notification",
        EmailNotifications::Hourly => "an email an hour at most",
        EmailNotifications::Daily | EmailNotifications::None => "an email a day at most",
    };
    let base = public_url();
    format!(
        "--\nYou get {how} of what you have not read in Bento. To change it, open {}/settings/preferences",
        base.trim_end_matches('/')
    )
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
        }
    }

    fn mailing(choice: EmailNotifications, kinds: &[Kind]) -> Mailing {
        Mailing {
            email: "bob@b.c".into(),
            name: "Bob".into(),
            choice,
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
