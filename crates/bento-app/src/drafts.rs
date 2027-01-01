//! What the workspace's model writes when one asks (ADR-0017): a text said better, a summary, sub-issues to choose from.
//! It shows beside what it is about, and changes nothing until they take it.

use std::collections::HashMap;

use bento_api::{AiMode, Draft, DraftIssue, DraftKind, Issue, NewDoc, NewDraft, NewIssue, TeamFlow, WorkspaceAi};
use rune::{El, TextEdit, Tx, col, row};
use rune_kit::Checkbox;

use crate::blocks::markdown;
use crate::client::{Body, Failure};
use crate::comments;
use crate::icons;
use crate::route::Route;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, SECTION, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, icon_button, label, small_button};

/// Comments from which a discussion is worth a summary.
const LONG: usize = 5;
const DISMISS: &str = "draft-dismiss";

/// What a draft is about, and where it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Compose,
    /// A block of a description, by its place and its text: once changed, the draft is of nothing.
    Block(usize, String),
    Comment(comments::Draft),
    /// What an agent is told to do.
    Order,
    Discussion,
    Split,
    Project,
    Cycle,
    Review,
    Insights,
}

impl Place {
    fn key(&self) -> String {
        let name = match self {
            Self::Compose => "compose",
            Self::Block(at, _) => return format!("draft-block-{at}"),
            Self::Comment(of) => return format!("draft-{}", comments::key(of)),
            Self::Order => "order",
            Self::Discussion => "discussion",
            Self::Split => "split",
            Self::Project => "project",
            Self::Cycle => "cycle",
            Self::Review => "review",
            Self::Insights => "insights",
        };
        format!("draft-{name}")
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Compose | Self::Block(..) | Self::Comment(_) => t!("drafts.improve"),
            Self::Order => t!("drafts.instructions"),
            Self::Discussion | Self::Insights => t!("drafts.summarize"),
            Self::Split => t!("drafts.split"),
            Self::Project | Self::Cycle => t!("drafts.update"),
            Self::Review => t!("drafts.review"),
        }
    }
}

enum Answer {
    Asked,
    Failed(String),
    /// With the sub-issues that are ticked.
    Ready(Draft, Vec<DraftIssue>),
}

struct Open {
    place: Place,
    route: Route,
    answer: Answer,
}

#[derive(Default)]
pub struct Drafts {
    /// How AI runs, by the path that says it: a workspace, or a team, which may have no choice of its own.
    modes: HashMap<String, Option<AiMode>>,
    /// Goes up each time: an answer to an older one is ignored.
    asked: u64,
    /// One at a time.
    open: Option<Open>,
}

impl State {
    fn mode_paths(&self, team: Option<&str>) -> Option<(String, Option<String>)> {
        let workspace = self.workspace_path()?;
        Some((format!("{workspace}/ai"), team.map(|team| format!("{workspace}/teams/{team}/flow"))))
    }

    /// Reads how AI runs in the workspace, and in the team.
    pub fn load_ai(&mut self, team: Option<&str>) {
        let Some((workspace, team)) = self.mode_paths(team) else { return };
        if let Some(path) = team {
            self.get(&path.clone(), move |s, flow: Result<TeamFlow, Failure>, _| {
                s.drafts.modes.insert(path, flow.ok().and_then(|flow| flow.ai));
            });
        }
        self.get(&workspace.clone(), move |s, ai: Result<WorkspaceAi, Failure>, _| {
            s.drafts.modes.insert(workspace, ai.ok().map(|ai| ai.mode));
        });
    }

    /// How AI runs there: the choice of the team, else the workspace's. Off until it is known.
    pub fn ai_mode(&self, team: Option<&str>) -> AiMode {
        let Some((workspace, team)) = self.mode_paths(team) else { return AiMode::Off };
        let own = match team.map(|path| self.drafts.modes.get(&path)) {
            Some(None) => return AiMode::Off,
            Some(Some(own)) => *own,
            None => None,
        };
        own.or_else(|| self.drafts.modes.get(&workspace).copied().flatten()).unwrap_or_default()
    }

    /// What to ask for, or `None` when there is nothing to ask there.
    fn new_draft(&self, place: &Place) -> Option<NewDraft> {
        let issue = self.detail.issue();
        let of_issue = |kind| Some(NewDraft { kind, about: Some(issue?.id.clone()), ..NewDraft::default() });
        let team = || issue.map(|issue| issue.team.clone());
        let written = |text: &str, team| {
            let some = !text.trim().is_empty();
            some.then(|| NewDraft { kind: DraftKind::Text, text: text.to_owned(), team, ..NewDraft::default() })
        };
        let mut ask = match place {
            Place::Compose => {
                let (team, title, text) = self.compose.written()?;
                NewDraft { kind: DraftKind::Issue, team: Some(team), title, text, ..NewDraft::default() }
            }
            Place::Block(_, text) => written(text, team().filter(|_| self.route.is_issue()))?,
            Place::Comment(of) => written(&self.detail.thread.draft(of)?.text, team())?,
            Place::Order => {
                let text = self.detail.sessions.order.as_ref()?.text.text.clone();
                NewDraft { text, ..of_issue(DraftKind::Instructions)? }
            }
            Place::Discussion => {
                let live = self.detail.thread.list.iter().filter(|comment| comment.deleted_at.is_none());
                of_issue(DraftKind::Discussion).filter(|_| live.count() >= LONG)?
            }
            Place::Split => of_issue(DraftKind::Split)?,
            Place::Project => {
                let about = Some(self.projects.open.as_ref()?.id.clone());
                NewDraft { kind: DraftKind::Project, about, ..NewDraft::default() }
            }
            Place::Cycle => {
                let about = Some(self.open_cycle()?.id.clone());
                NewDraft { kind: DraftKind::Cycle, about, ..NewDraft::default() }
            }
            Place::Review => NewDraft { url: Some(self.readable_review()?.to_owned()), ..of_issue(DraftKind::Review)? },
            Place::Insights => NewDraft {
                kind: DraftKind::Insights,
                team: Some(self.listed_team()?.id.clone()),
                text: self.insights.numbers()?,
                ..NewDraft::default()
            },
        };
        ask.language = Some(crate::i18n::current().to_owned());
        Some(ask)
    }

    /// Whether a model writes there, for them: members ask of what is of their team.
    fn may_ask(&self, place: &Place) -> bool {
        let issue = || self.detail.issue().map(|issue| issue.team.as_str());
        let team = match place {
            Place::Block(..) if !self.route.is_issue() => None,
            // shortcut: a project asks by the workspace's choice; a team that turned AI on alone has no button there.
            Place::Project => None,
            Place::Compose => self.compose.written().and_then(|(id, ..)| self.own_teams().find(|team| team.id == id)),
            Place::Cycle => self.cycles_team(),
            Place::Insights => self.listed_team(),
            _ => self.own_teams().find(|team| Some(team.id.as_str()) == issue()),
        };
        match (team, place) {
            (Some(team), _) => team.joined && self.ai_mode(Some(&team.id)) == AiMode::Llm,
            (None, Place::Block(..)) if self.route.is_issue() => false,
            (None, Place::Block(..) | Place::Project) => {
                self.may_change_projects() && self.ai_mode(None) == AiMode::Llm
            }
            (None, _) => false,
        }
    }

    fn ask_draft(&mut self, place: Place, tx: &mut Tx) {
        let (Some(workspace), Some(ask)) = (self.workspace_path(), self.new_draft(&place)) else { return };
        self.drafts.asked = self.drafts.asked.wrapping_add(1);
        let asked = self.drafts.asked;
        self.drafts.open = Some(Open { place, route: self.route.clone(), answer: Answer::Asked });
        // The button that was pressed is gone.
        tx.focus_when_shown(DISMISS, true);
        let sent = request("POST", &format!("{workspace}/ai/drafts"), Body::json(&ask));
        // Not a change: it may take a minute, and the forms stay usable meanwhile.
        self.client.call(sent, move |s, wrote: Result<Draft, Failure>, _| {
            let Some(open) = s.drafts.open.as_mut().filter(|_| s.drafts.asked == asked) else { return };
            open.answer = match wrote {
                Ok(draft) => {
                    let ticked = draft.issues.clone();
                    Answer::Ready(draft, ticked)
                }
                Err(failure) => Answer::Failed(failure.message),
            };
            if matches!(open.answer, Answer::Ready(..)) {
                s.say(t!("drafts.ready").to_owned(), rune::LiveRegion::Polite);
            }
        });
    }

    /// Its text was sent, or thrown away.
    pub fn drop_draft(&mut self, of: &Place) {
        self.drafts.open.take_if(|open| open.place == *of);
    }

    fn dismiss_draft(&mut self, tx: &mut Tx) {
        if let Some(open) = self.drafts.open.take() {
            tx.focus_when_shown(open.place.key(), true);
        }
    }

    /// Puts the draft where it is meant to go. In a field, what was there comes back with undo.
    fn take_draft(&mut self, tx: &mut Tx) {
        let Some(Open { place, answer: Answer::Ready(draft, _), .. }) = &self.drafts.open else { return };
        let (place, draft) = (place.clone(), draft.clone());
        match &place {
            Place::Compose => {
                if let Some(title) = &draft.title {
                    replace(&mut self.compose.title, title);
                }
                replace(&mut self.compose.description, &draft.text);
                tx.focus_when_shown("compose-description", true);
            }
            Place::Block(at, text) => {
                // Everyone sees a block as it is written: only now does the draft go in it, still open to be undone.
                self.edit_block(*at, text, tx);
                let Some(open) = &mut self.detail.editing else { return };
                replace(&mut open.draft, draft.text.trim_end());
                self.write_block(tx);
            }
            Place::Comment(of) => {
                let Some(field) = comments::draft_mut(self, of) else { return };
                replace(field, &draft.text);
                tx.focus_when_shown(comments::key(of), true);
            }
            Place::Order => {
                let Some(order) = &mut self.detail.sessions.order else { return };
                replace(&mut order.text, &draft.text);
                tx.focus_when_shown(crate::rounds::FIELD, true);
            }
            Place::Split => return self.create_split(),
            Place::Project | Place::Cycle => {
                let project = self.projects.open.as_ref().filter(|_| place == Place::Project);
                let name = project.map(|project| project.name.clone());
                let name = name.or_else(|| self.open_cycle().map(bento_api::Cycle::title)).unwrap_or_default();
                let (title, project) = (t!("drafts.update-of", name = name), project.map(|p| p.id.clone()));
                return self.write_doc(&NewDoc { title, project, initiative: None, content: draft.text });
            }
            Place::Discussion | Place::Review | Place::Insights => return,
        }
        self.drop_draft(&place);
    }

    /// Creates the sub-issues that are ticked. One that fails stays, to be tried again.
    fn create_split(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (path, parent) = (format!("{workspace}/teams/{}/issues", issue.team), issue.id.clone());
        let Some(Open { answer: Answer::Ready(draft, ticked), .. }) = &mut self.drafts.open else { return };
        let chosen = std::mem::take(ticked);
        // Off the list at once, so that a second press creates none twice.
        draft.issues.retain(|issue| !chosen.contains(issue));
        if draft.issues.is_empty() {
            self.drafts.open = None;
        }
        let asked = self.drafts.asked;
        for part in chosen {
            let new = NewIssue {
                title: part.title.clone(),
                description: part.description.clone(),
                parent: Some(parent.clone()),
                ..NewIssue::default()
            };
            let (parent, route) = (parent.clone(), self.route.clone());
            self.change(request("POST", &path, Body::json(&new)), move |s, made: Result<Issue, Failure>, _| {
                let here = s.detail.issue().is_some_and(|issue| issue.id == parent);
                match made {
                    Ok(made) => {
                        s.add_issue(made);
                        if here {
                            s.load_links();
                        }
                    }
                    Err(failure) => {
                        s.fail(failure.message);
                        if here && s.drafts.asked == asked {
                            let answer = Answer::Ready(Draft::default(), Vec::new());
                            let open = s.drafts.open.get_or_insert(Open { place: Place::Split, route, answer });
                            if let Answer::Ready(draft, _) = &mut open.answer {
                                draft.issues.push(part);
                            }
                        }
                    }
                }
            });
        }
    }

    fn tick(&mut self, part: &DraftIssue) {
        let Some(Open { answer: Answer::Ready(_, ticked), .. }) = &mut self.drafts.open else { return };
        match ticked.iter().position(|other| other == part) {
            Some(at) => drop(ticked.remove(at)),
            None => ticked.push(part.clone()),
        }
    }
}

/// What was there comes back with undo.
pub fn replace(field: &mut TextEdit, text: &str) {
    field.set_selection(0, field.text.len());
    field.insert(text);
}

fn shown<'a>(s: &'a State, place: &Place) -> Option<&'a Open> {
    s.drafts.open.as_ref().filter(|open| open.place == *place && open.route == s.route)
}

fn offered(s: &State, place: &Place) -> bool {
    shown(s, place).is_none() && s.may_ask(place) && s.new_draft(place).is_some()
}

/// Asks the model, where one writes and there is something to ask.
pub fn button(s: &State, t: &Theme, place: Place) -> Option<El> {
    offered(s, &place).then(|| {
        let ask = small_button(t, place.name(), Tone::Ghost).key(place.key());
        ask.on_press(move |s: &mut State, tx: &mut Tx| s.ask_draft(place.clone(), tx))
    })
}

/// The same, as an icon beside a block, shown on hover.
pub fn block_button(s: &State, t: &Theme, place: Place, start: &str) -> Option<El> {
    offered(s, &place).then(|| {
        icon_button(t, &icons::SPARK, &t!("drafts.improve-block", start = start))
            .key(place.key())
            .size(24.0, 24.0)
            .hover_fill(t.tertiary_hover)
            .group_opacity(0.0, 1.0)
            .on_press(move |s: &mut State, tx: &mut Tx| s.ask_draft(place.clone(), tx))
    })
}

/// What the model wrote, once asked there.
pub fn panel(s: &State, t: &Theme, place: &Place) -> Option<El> {
    let open = shown(s, place)?;
    let heading = label(t!("drafts.heading"), SECTION, t.title).role("heading").level(2);
    let part = crate::assist::panel(t, "draft").border(HAIRLINE, t.border_solid).child(heading);
    let dismiss = small_button(t, t!("assist.dismiss"), Tone::Ghost).key(DISMISS).on_press(State::dismiss_draft);
    // Keyed: the keyboard stays on the button when the answer comes.
    let mut actions = row().key("draft-actions").gap(8.0).flex_wrap();
    let part = match &open.answer {
        Answer::Asked => part.child(label(t!("drafts.writing"), UI, t.text_secondary).role("status")),
        Answer::Failed(why) => part.child(label(why.clone(), UI, t.danger_text).wrap().role("alert")),
        Answer::Ready(draft, ticked) if *place == Place::Split => {
            if !ticked.is_empty() {
                let create = tn!("drafts.create", ticked.len());
                actions = actions
                    .child(small_button(t, &create, Tone::Primary).key("draft-take").on_press(State::take_draft));
            }
            part.child(split(t, draft, ticked))
        }
        Answer::Ready(draft, _) => {
            let take = match place {
                Place::Discussion | Place::Review | Place::Insights => None,
                Place::Project => Some(t!("drafts.make-doc")),
                // A doc of no project is for the whole workspace, a private team is not.
                Place::Cycle => {
                    let open = s.cycles_team().is_some_and(|team| !team.private) && s.may_change_projects();
                    open.then(|| t!("drafts.make-doc"))
                }
                _ => Some(t!("drafts.use")),
            };
            actions = actions.children(
                take.map(|name| small_button(t, name, Tone::Primary).key("draft-take").on_press(State::take_draft)),
            );
            let text = draft.text.clone();
            let copy = small_button(t, t!("drafts.copy"), Tone::Secondary).key("draft-copy");
            actions = actions.child(copy.on_press(move |s: &mut State, tx: &mut Tx| {
                tx.copy(text.clone());
                s.say(t!("drafts.copied").to_owned(), rune::LiveRegion::Polite);
            }));
            let title = draft.title.as_ref().map(|title| label(title.clone(), UI_MEDIUM, t.text).wrap());
            part.children(title.map(|title| title.key("draft-title"))).child(markdown(s, t, "draft-text", &draft.text))
        }
    };
    let warning = matches!(open.answer, Answer::Ready(..))
        .then(|| label(t!("drafts.check"), MINI, t.text_secondary).wrap().key("draft-check"));
    Some(part.children(warning).child(actions.child(dismiss)))
}

/// The sub-issues it proposes, ticked to be created.
fn split(t: &Theme, draft: &Draft, ticked: &[DraftIssue]) -> El {
    if draft.issues.is_empty() {
        return label(t!("drafts.no-split"), UI, t.text_secondary).wrap();
    }
    let lines = draft.issues.iter().enumerate().map(|(at, part)| {
        let of = part.clone();
        let check = Checkbox::new(ticked.contains(part))
            .label(part.title.clone())
            .on_toggle(move |s: &mut State| s.tick(&of))
            .build(&t.kit)
            .min_h(24.0)
            .key(format!("draft-issue-{at}"));
        let more = (!part.description.is_empty())
            .then(|| label(part.description.clone(), MINI, t.text_secondary).wrap().pl(28.0));
        col().gap(2.0).role("listitem").child(check).children(more)
    });
    col().key("draft-issues").gap(8.0).role("list").label(t!("links.sub-issues")).children(lines)
}
