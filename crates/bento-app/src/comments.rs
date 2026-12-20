//! What people say about the open issue: threads one reply deep, written by the members of its team.

use bento_api::{Comment, CommentChange, NewComment, rules};
use rune::{El, TextEdit, Tx, col, el, row};

use crate::blocks::markdown;
use crate::client::{Body, Failure};
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, SECTION, Theme, UI_MEDIUM};
use crate::ui::{Tone, label, long_field, small_button, small_photo};

/// Where a comment is being written: a new one, an answer to one, or a change of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Draft {
    New,
    Reply(String),
    Change(String),
}

#[derive(Default)]
pub struct Thread {
    pub list: Vec<Comment>,
    pub error: Option<String>,
    /// The one under the thread, kept while they answer or change another.
    new: TextEdit,
    /// What is being answered or changed, and its text.
    open: Option<(Draft, TextEdit)>,
    /// Sent and not answered yet: pressing again sends nothing.
    sending: Option<Draft>,
}

impl Thread {
    /// Comments as the server now has them. One deleted that nobody answered leaves the thread.
    pub fn put(&mut self, comments: impl IntoIterator<Item = Comment>) {
        for comment in comments {
            self.list.retain(|known| known.id != comment.id);
            self.list.push(comment);
        }
        // Only once all are in: a parent comes before its replies. As the server, who answered counts if still there.
        let live = self.list.iter().filter(|known| known.deleted_at.is_none());
        let kept: Vec<String> = live.filter_map(|known| known.parent.clone()).collect();
        self.list.retain(|known| known.deleted_at.is_none() || kept.contains(&known.id));
        self.list.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    }

    fn draft(&self, draft: &Draft) -> Option<&TextEdit> {
        match (draft, &self.open) {
            (Draft::New, _) => Some(&self.new),
            (draft, Some((open, text))) if open == draft => Some(text),
            _ => None,
        }
    }
}

fn draft_mut<'a>(s: &'a mut State, draft: &Draft) -> Option<&'a mut TextEdit> {
    let thread = &mut s.detail.thread;
    match (draft, &mut thread.open) {
        (Draft::New, _) => Some(&mut thread.new),
        (draft, Some((open, text))) if open == draft => Some(text),
        _ => None,
    }
}

impl State {
    pub fn load_comments(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (path, id) = (format!("{workspace}/issues/{}/comments", issue.id), issue.id.clone());
        self.detail.thread.error = None;
        self.get(&path, move |s, list: Result<Vec<Comment>, Failure>, _| {
            if s.detail.issue().is_none_or(|issue| issue.id != id) {
                return;
            }
            match list {
                // What came live meanwhile is in the list too.
                Ok(list) => s.detail.thread.put(list),
                Err(failure) => s.detail.thread.error = Some(failure.message),
            }
        });
    }

    /// A comment that came live, on whatever issue.
    pub fn hear_comment(&mut self, comment: Comment) {
        if self.detail.issue().is_some_and(|issue| issue.id == comment.issue) {
            self.detail.thread.put([comment]);
        }
    }

    fn open_draft(&mut self, draft: Draft, text: &str, tx: &mut Tx) {
        tx.focus_when_shown(key(&draft), true);
        self.detail.thread.open = Some((draft, TextEdit::new(text.to_owned())));
    }

    fn send_comment(&mut self, draft: Draft) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let thread = &self.detail.thread;
        let Some(text) = thread.draft(&draft).map(|text| text.text.trim().to_owned()) else { return };
        if thread.sending.as_ref() == Some(&draft) {
            return;
        }
        if !rules::valid_comment(&text) {
            return self.fail(rules::COMMENT_INVALID);
        }
        let path = format!("{workspace}/issues/{}/comments", issue.id);
        let request = match &draft {
            Draft::New => request("POST", &path, Body::json(&NewComment { body: text, parent: None })),
            Draft::Reply(parent) => {
                request("POST", &path, Body::json(&NewComment { body: text, parent: Some(parent.clone()) }))
            }
            Draft::Change(id) => request("PATCH", &format!("{path}/{id}"), Body::json(&CommentChange { body: text })),
        };
        self.detail.thread.sending = Some(draft.clone());
        self.change(request, move |s, saved: Result<Comment, Failure>, _| {
            let here = |s: &State, issue: &str| s.detail.issue().is_some_and(|open| open.id == issue);
            let thread = &mut s.detail.thread;
            if thread.sending.as_ref() == Some(&draft) {
                thread.sending = None;
            }
            match saved {
                Ok(comment) => {
                    // Written, so the field is emptied: unless they went to another issue meanwhile.
                    if here(s, &comment.issue) {
                        let thread = &mut s.detail.thread;
                        match draft {
                            Draft::New => thread.new = TextEdit::default(),
                            _ => thread.open = thread.open.take().filter(|(open, _)| *open != draft),
                        }
                    }
                    s.hear_comment(comment);
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn delete_comment(&mut self, id: String) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let path = format!("{workspace}/issues/{}/comments/{id}", issue.id);
        self.change(request("DELETE", &path, Body::None), |s, deleted: Result<Comment, Failure>, _| match deleted {
            Ok(comment) => s.hear_comment(comment),
            Err(failure) => s.fail(failure.message),
        });
    }
}

fn key(draft: &Draft) -> String {
    match draft {
        Draft::New => "comment-new".to_owned(),
        Draft::Reply(id) => format!("comment-reply-{id}"),
        Draft::Change(id) => format!("comment-change-{id}"),
    }
}

/// A field and its button. Control (or ⌘) and Return sends it too; Escape drops an answer or a change.
fn writer(s: &State, t: &Theme, draft: Draft) -> El {
    let Some(text) = s.detail.thread.draft(&draft) else { return el() };
    let (name, button) = match &draft {
        Draft::New => ("Comment, in Markdown", "Comment"),
        Draft::Reply(_) => ("Reply, in Markdown", "Reply"),
        Draft::Change(_) => ("Comment, in Markdown", "Save"),
    };
    let (edit, submit) = (draft.clone(), draft.clone());
    let field = long_field(t, &key(&draft), name, text)
        .w_full()
        .min_h(64.0)
        .max_len(40_000)
        .on_edit_opt(move |s: &mut State| draft_mut(s, &edit))
        .on_submit(move |s: &mut State, _: &mut Tx| s.send_comment(submit.clone()));
    let send = draft.clone();
    let mut buttons = row().gap(8.0).justify_end().child(
        small_button(t, button, Tone::Primary)
            .key(format!("{}-send", key(&draft)))
            .on_press(move |s: &mut State, _: &mut Tx| s.send_comment(send.clone())),
    );
    if draft != Draft::New {
        let cancel = small_button(t, "Cancel", Tone::Ghost).key(format!("{}-cancel", key(&draft)));
        buttons = buttons.child(cancel.on_press(|s: &mut State, _: &mut Tx| s.detail.thread.open = None));
    }
    let hint = label("Markdown · Control and Return sends it", MINI, t.text_secondary).a11y_hidden();
    let close = draft != Draft::New;
    col()
        .w_full()
        .gap(6.0)
        .on_key_preview(move |s: &mut State, key: &rune::KeyEvent, _: &mut Tx| {
            let escape = close && key.key == rune::Key::Escape;
            if escape {
                s.detail.thread.open = None;
            }
            escape
        })
        .child(field)
        .child(row().gap(8.0).center_y().child(hint.grow(1.0)).child(buttons))
}

fn comment(s: &State, t: &Theme, comment: &Comment, member: bool, mine: bool) -> El {
    let id = comment.id.clone();
    let person = s.issues.person(&comment.author);
    let who = s.issues.person_name(Some(&comment.author));
    let photo = person.and_then(|person| s.images.get(person.avatar.as_deref()?));
    let mut when = crate::issue::moment(&comment.created_at);
    if comment.edited_at.is_some() {
        when.push_str(" · edited");
    }
    let mut head =
        row().gap(8.0).center_y().child(small_photo(&who, photo)).child(label(who.clone(), UI_MEDIUM, t.text));
    head = head.child(label(when, MINI, t.text_secondary).grow(1.0).min_w(0.0).truncate());
    let changing = s.detail.thread.open.as_ref().is_some_and(|(open, _)| *open == Draft::Change(id.clone()));
    let mut item =
        col().key(format!("comment-{id}")).gap(6.0).role("listitem").label(format!("{who}, {}", comment.created_at));
    if comment.deleted_at.is_some() {
        return item
            .child(head)
            .child(label("This comment was deleted.", MINI, t.text_secondary).key(format!("comment-gone-{id}")));
    }
    if mine && !changing {
        let (edit, text, delete) = (id.clone(), comment.body.clone(), id.clone());
        head = head
            .child(
                small_button(t, "Edit", Tone::Ghost)
                    .key(format!("comment-edit-{id}"))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_draft(Draft::Change(edit.clone()), &text, tx)),
            )
            .child(
                small_button(t, "Delete", Tone::Ghost)
                    .key(format!("comment-delete-{id}"))
                    .on_press(move |s: &mut State, _: &mut Tx| s.delete_comment(delete.clone())),
            );
    }
    if member && comment.parent.is_none() && !changing {
        let parent = id.clone();
        head = head.child(
            small_button(t, "Reply", Tone::Ghost)
                .key(format!("comment-answer-{id}"))
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_draft(Draft::Reply(parent.clone()), "", tx)),
        );
    }
    item = item.child(head);
    if changing {
        return item.child(col().pl(28.0).child(writer(s, t, Draft::Change(id))));
    }
    item.child(col().pl(28.0).min_w(0.0).child(markdown(t, &format!("comment-{id}"), &comment.body)))
}

/// The thread under the description. `member`: of the issue's team, and the issue is out of the trash.
pub fn view(s: &State, t: &Theme, member: bool) -> El {
    let thread = &s.detail.thread;
    let me = s.account().and_then(|account| account.current()).map(|workspace| workspace.member.clone());
    let mine = |c: &Comment| member && me.as_ref() == Some(&c.author);
    let mut lines = col().key("comment-lines").gap(16.0).role("list").label("Comments");
    for top in thread.list.iter().filter(|c| c.parent.is_none()) {
        let mut item = col().gap(12.0).child(comment(s, t, top, member, mine(top)));
        let replies = thread.list.iter().filter(|c| c.parent.as_ref() == Some(&top.id));
        let mut answers = col().key(format!("replies-{}", top.id)).gap(12.0).pl(28.0).role("list").label("Replies");
        for reply in replies {
            answers = answers.child(comment(s, t, reply, member, mine(reply)));
        }
        let answering = thread.open.as_ref().is_some_and(|(open, _)| *open == Draft::Reply(top.id.clone()));
        if answering {
            answers = answers.child(writer(s, t, Draft::Reply(top.id.clone())));
        }
        item = item.child(answers);
        lines = lines.child(item);
    }
    let heading = label("Comments", SECTION, t.title).role("heading").level(2);
    let mut section = col().key("comments").mt(12.0).gap(12.0).child(el().h(HAIRLINE).fill(t.border)).child(heading);
    if thread.list.is_empty() {
        section = section.child(label("No comments yet.", MINI, t.text_secondary).key("no-comments"));
    } else {
        section = section.child(lines);
    }
    if let Some(error) = &thread.error {
        let words = label(error.clone(), MINI, t.danger_text).wrap().role("alert");
        let retry = small_button(t, "Try again", Tone::Secondary).key("comments-retry");
        section = section.child(
            col()
                .key("comments-error")
                .gap(8.0)
                .items_start()
                .child(words)
                .child(retry.on_press(|s: &mut State, _: &mut Tx| s.load_comments())),
        );
    }
    if member { section.child(writer(s, t, Draft::New)) } else { section }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(id: &str, parent: Option<&str>, deleted: bool) -> Comment {
        Comment {
            id: id.into(),
            issue: "i".into(),
            parent: parent.map(Into::into),
            author: "m".into(),
            body: if deleted { String::new() } else { id.to_uppercase() },
            created_at: format!("2026-12-20T10:00:0{id}.000Z"),
            edited_at: None,
            deleted_at: deleted.then(|| "2026-12-20T11:00:00.000Z".into()),
        }
    }

    #[test]
    fn a_deleted_comment_stays_while_answered() {
        let ids = |thread: &Thread| thread.list.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        let mut thread = Thread::default();
        thread.put([said("3", None, false), said("1", None, false), said("2", Some("1"), false)]);
        assert_eq!(ids(&thread), ["1", "2", "3"], "as they were written");
        thread.put([said("3", None, true)]);
        thread.put([said("1", None, true)]);
        assert_eq!(ids(&thread), ["1", "2"], "answered, so kept");
        thread.put([said("2", Some("1"), true)]);
        assert!(thread.list.is_empty(), "nothing left to keep it");

        // As the server reads it: the deleted parent first.
        let mut thread = Thread::default();
        thread.put([said("1", None, true), said("2", Some("1"), false)]);
        assert_eq!(ids(&thread), ["1", "2"]);
    }
}
