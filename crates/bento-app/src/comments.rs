//! What people say about the open issue: threads one reply deep, written by the members of its team.

use bento_api::{Comment, CommentChange, NewComment, rules};
use rune::{El, TextEdit, Tx, col, el, row};

use crate::blocks::markdown;
use crate::client::{Body, Failure};
use crate::drafts::{self, Place};
use crate::icons;
use crate::refs::Field;
use crate::route::{PersonTab, Route};
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, Theme, UI_MEDIUM, radius};
use crate::ui::{Tone, bare_field, icon_button, label, link, small_button, small_photo};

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

    pub(crate) fn draft(&self, draft: &Draft) -> Option<&TextEdit> {
        match (draft, &self.open) {
            (Draft::New, _) => Some(&self.new),
            (draft, Some((open, text))) if open == draft => Some(text),
            _ => None,
        }
    }
}

pub(crate) fn draft_mut<'a>(s: &'a mut State, draft: &Draft) -> Option<&'a mut TextEdit> {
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
        self.drop_draft(&Place::Comment(draft.clone()));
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
                        s.drop_draft(&Place::Comment(draft.clone()));
                        let thread = &mut s.detail.thread;
                        match draft {
                            Draft::New => {
                                thread.new = TextEdit::default();
                                let held = std::mem::take(&mut s.detail.attachments.held);
                                s.attach(held, Some(comment.id.clone()));
                            }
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

pub(crate) fn key(draft: &Draft) -> String {
    match draft {
        Draft::New => "comment-new".to_owned(),
        Draft::Reply(id) => format!("comment-reply-{id}"),
        Draft::Change(id) => format!("comment-change-{id}"),
    }
}

/// A box to write in, with its button at the bottom right, as Linear's. Control (or ⌘) and Return sends it too;
/// Escape drops an answer or a change.
fn writer(s: &State, t: &Theme, draft: Draft) -> El {
    let Some(text) = s.detail.thread.draft(&draft) else { return el() };
    let (name, placeholder, button) = match &draft {
        Draft::New => (t!("comments.comment-markdown"), t!("comments.leave-comment"), t!("comments.comment")),
        Draft::Reply(_) => (t!("comments.reply-markdown"), t!("comments.leave-reply"), t!("comments.reply")),
        Draft::Change(_) => (t!("comments.comment-markdown"), t!("comments.comment"), t!("common.save")),
    };
    let (edit, submit, typed, keyed) = (draft.clone(), draft.clone(), draft.clone(), draft.clone());
    let field = bare_field(t, &key(&draft), name, text)
        .w_full()
        .min_h(if draft == Draft::New { 44.0 } else { 24.0 })
        .max_len(40_000)
        .placeholder(placeholder, t.text_tertiary)
        .on_edit_opt(move |s: &mut State| draft_mut(s, &edit))
        .on_input_change(move |s: &mut State, _: &mut Tx| s.suggest(Field::Comment(typed.clone())))
        .on_submit(move |s: &mut State, _: &mut Tx| s.send_comment(submit.clone()));
    let send = draft.clone();
    let mut buttons = row().gap(6.0).justify_end().center_y();
    if draft == Draft::New {
        let clip = icon_button(t, &icons::ATTACH, t!("comments.attach"))
            .size(28.0, 28.0)
            .key("comment-attach")
            .hover_fill(t.tertiary_hover)
            .on_press(State::pick_for_comment);
        buttons = buttons.child(crate::attachments::held(s, t).grow(1.0).min_w(0.0)).child(clip);
    }
    buttons = buttons.children(drafts::button(s, t, Place::Comment(draft.clone())));
    if draft != Draft::New {
        let cancel = small_button(t, t!("common.cancel"), Tone::Ghost).key(format!("{}-cancel", key(&draft)));
        buttons = buttons.child(cancel.on_press(|s: &mut State, _: &mut Tx| s.detail.thread.open = None));
    }
    let buttons = buttons.child(
        small_button(t, button, Tone::Secondary)
            .key(format!("{}-send", key(&draft)))
            .on_press(move |s: &mut State, _: &mut Tx| s.send_comment(send.clone())),
    );
    let close = draft != Draft::New;
    let frame = col().w_full().gap(4.0).px(12.0).pt(10.0).pb(8.0);
    let frame = if draft == Draft::New {
        // Dropped here, files wait for the comment; anywhere else on the page, they go to the issue.
        frame
            .radius(radius::FLOATING)
            .fill(t.card)
            .border(HAIRLINE, t.border_solid)
            .focus_within_ring(1.0, -1.0, t.accent)
            .on_drop_file_handles(|s: &mut State, files: &[rune::FileHandle], _: &mut Tx| {
                s.detail.attachments.dropping = false;
                s.detail.attachments.held.extend(files.iter().cloned());
            })
    } else {
        frame
    };
    frame
        .on_key_preview(move |s: &mut State, key: &rune::KeyEvent, tx: &mut Tx| {
            if s.suggest_key(&Field::Comment(keyed.clone()), key, tx) {
                return true;
            }
            let escape = close && key.key == rune::Key::Escape;
            if escape {
                s.detail.thread.open = None;
            }
            escape
        })
        .child(field)
        .children(crate::refs::list(s, t, &Field::Comment(draft.clone())))
        .children(drafts::panel(s, t, &Place::Comment(draft)))
        .child(buttons)
}

/// Their name, which opens their page while they are still in the workspace.
pub(crate) fn author(s: &State, name: El, key: String, member: &str, who: &str) -> El {
    let workspace = s.account().and_then(|account| account.current()).map(|w| w.url_key.clone());
    match workspace.filter(|_| s.issues.person(member).is_some()) {
        Some(workspace) => {
            let to = Route::Person { workspace, member: member.to_owned(), tab: PersonTab::Assigned };
            link(name.py(3.0).my(-3.0).key(key).role("link").label(t!("comments.their-page", who = who)), to)
        }
        None => name,
    }
}

/// Who said it and when, then what. Its actions show on hover, as in Linear.
fn comment(s: &State, t: &Theme, comment: &Comment, member: bool, mine: bool) -> El {
    let id = comment.id.clone();
    let person = s.issues.person(&comment.author);
    let who = s.issues.person_name(Some(&comment.author));
    let photo = person.and_then(|person| s.images.get(person.avatar.as_deref()?));
    let mut when = crate::issue::moment(&comment.created_at);
    if comment.edited_at.is_some() {
        when = t!("comments.edited", when = when);
    }
    let mut head = row()
        .h(24.0)
        .gap(8.0)
        .center_y()
        .child(small_photo(&who, photo))
        .child(author(
            s,
            label(who.clone(), UI_MEDIUM, t.text),
            format!("author-{}", comment.author),
            &comment.author,
            &who,
        ))
        .child(label(when, MINI, t.text_secondary).grow(1.0).min_w(0.0).truncate());
    let changing = s.detail.thread.open.as_ref().is_some_and(|(open, _)| *open == Draft::Change(id.clone()));
    let item = col()
        .key(format!("comment-{id}"))
        .gap(6.0)
        .px(12.0)
        .py(10.0)
        .hover_group()
        .role("listitem")
        .label(format!("{who}, {}", comment.created_at));
    if comment.deleted_at.is_some() {
        return item
            .child(head)
            .child(label(t!("comments.deleted"), MINI, t.text_secondary).key(format!("comment-gone-{id}")));
    }
    let action = |glyph, name: &str, key: String| {
        icon_button(t, glyph, name).size(24.0, 24.0).key(key).hover_fill(t.tertiary_hover).group_opacity(0.0, 1.0)
    };
    if member && comment.parent.is_none() && !changing {
        let parent = id.clone();
        head = head.child(
            action(&icons::REPLY, t!("comments.reply"), format!("comment-answer-{id}"))
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_draft(Draft::Reply(parent.clone()), "", tx)),
        );
    }
    if mine && !changing {
        let (edit, text, delete) = (id.clone(), comment.body.clone(), id.clone());
        head = head
            .child(
                action(&icons::EDIT, t!("common.edit"), format!("comment-edit-{id}"))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_draft(Draft::Change(edit.clone()), &text, tx)),
            )
            .child(
                action(&icons::TRASH, t!("common.delete"), format!("comment-delete-{id}"))
                    .on_press(move |s: &mut State, _: &mut Tx| s.delete_comment(delete.clone())),
            );
    }
    let item = item.child(head);
    if changing {
        return item.child(col().pl(18.0).child(writer(s, t, Draft::Change(id))));
    }
    let item = item.child(col().pl(26.0).min_w(0.0).child(markdown(s, t, &format!("comment-{id}"), &comment.body)));
    let own: Vec<_> = s.detail.attachments.list.iter().filter(|file| file.comment.as_ref() == Some(&id)).collect();
    if own.is_empty() {
        return item;
    }
    item.child(col().pl(18.0).child(crate::attachments::files(s, t, &format!("comment-files-{id}"), own, mine)))
}

/// A comment and its replies, in one card. `member`: of the issue's team, and the issue is out of the trash.
pub fn card(s: &State, t: &Theme, top: &Comment, member: bool) -> El {
    let thread = &s.detail.thread;
    let me = s.account().and_then(|account| account.current()).map(|workspace| workspace.member.clone());
    let mine = |c: &Comment| member && me.as_ref() == Some(&c.author);
    let line = || el().h(HAIRLINE).fill(t.border);
    let mut card = col()
        .key(format!("thread-{}", top.id))
        .w_full()
        .radius(radius::FLOATING)
        .fill(t.card)
        .border(HAIRLINE, t.border_solid)
        .role("listitem")
        .child(comment(s, t, top, member, mine(top)));
    let replies: Vec<&Comment> = thread.list.iter().filter(|c| c.parent.as_ref() == Some(&top.id)).collect();
    if !replies.is_empty() {
        let mut answers = col().key(format!("replies-{}", top.id)).role("list").label(t!("comments.replies"));
        for reply in replies {
            answers = answers.child(line()).child(comment(s, t, reply, member, mine(reply)));
        }
        card = card.child(answers);
    }
    if thread.open.as_ref().is_some_and(|(open, _)| *open == Draft::Reply(top.id.clone())) {
        card = card.child(line()).child(writer(s, t, Draft::Reply(top.id.clone())));
    }
    card
}

/// The box to comment under the activity, and what went wrong reading the thread.
pub fn composer(s: &State, t: &Theme, member: bool) -> El {
    let mut box_ = col().key("comment-composer").w_full().gap(8.0);
    if let Some(error) = &s.detail.thread.error {
        let words = label(error.clone(), MINI, t.danger_text).wrap().role("alert");
        let retry = small_button(t, t!("comments.try-again"), Tone::Secondary).key("comments-retry");
        box_ = box_.child(
            col()
                .key("comments-error")
                .gap(8.0)
                .items_start()
                .child(words)
                .child(retry.on_press(|s: &mut State, _: &mut Tx| s.load_comments())),
        );
    }
    if member { box_.child(writer(s, t, Draft::New)) } else { box_ }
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
