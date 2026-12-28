//! What may merge without a person (#319, ADR-0040): the page where admins write the rules, and what the rules say
//! beside a review.

use std::collections::BTreeSet;

use bento_api::{
    Agent, ExternalLink, Label, Labels, Member, MergeDoubt, MergeRule, MergeRuleDetails, MergeRuleSaid, MergeRules,
    MergeRuling, SwitchMergeRule, rules,
};
use rune::{Autofill, El, TextEdit, Tx, col, row};
use rune_kit::{SelectOption, Switch};

use crate::client::{Body, Failure};
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, field, label, section, setting, small_button};

#[derive(Default)]
pub struct Rules {
    /// `None` until the server answers.
    read: Option<MergeRules>,
    /// Those to pick from.
    agents: Vec<Agent>,
    labels: Vec<Label>,
    people: Vec<Member>,
    person_paths: TextEdit,
    /// The rule the form changes. `None`: it writes a new one.
    editing: Option<String>,
    form: Form,
}

#[derive(Default)]
struct Form {
    name: TextEdit,
    paths: TextEdit,
    lines: TextEdit,
    agents: BTreeSet<String>,
    labels: BTreeSet<String>,
    lock_files: bool,
}

impl Rules {
    /// Who wrote a rule: this page loads no issue, nor their people.
    pub fn name_of(&self, member: &str) -> &str {
        let person = self.people.iter().find(|person| person.id == member);
        person.map_or_else(|| t!("agents.someone"), |person| person.name.as_str())
    }
}

/// The paths typed, between commas or on lines of their own: one may hold spaces.
fn paths_of(text: &str) -> Vec<String> {
    text.split([',', '\n']).map(str::trim).filter(|path| !path.is_empty()).map(str::to_owned).collect()
}

/// Why a person decides, in words.
fn why(doubt: MergeDoubt, about: &str) -> String {
    match doubt {
        MergeDoubt::NotReady => t!("rules.not-ready").to_owned(),
        MergeDoubt::Ci => t!("rules.ci").to_owned(),
        MergeDoubt::OtherIssues => t!("rules.other-issues").to_owned(),
        MergeDoubt::Label => t!("rules.label").to_owned(),
        MergeDoubt::Criteria => t!("rules.criteria").to_owned(),
        MergeDoubt::Unproved => t!("rules.unproved", what = about),
        MergeDoubt::NoDiff => t!("rules.no-diff").to_owned(),
        MergeDoubt::Cut => t!("rules.cut").to_owned(),
        MergeDoubt::Unreadable => t!("rules.unreadable", what = about),
        MergeDoubt::PersonPath => t!("rules.person-path", what = about),
        MergeDoubt::LockFile => t!("rules.lock-file", what = about),
        MergeDoubt::Path => t!("rules.path", what = about),
        MergeDoubt::Lines => t!("rules.lines", what = about),
    }
}

/// What the rules say of a merge request at the commit it is at, a line each.
pub fn beside(s: &State, t: &Theme, link: &ExternalLink) -> Vec<El> {
    let here = |said: &&MergeRuleSaid| said.url == link.url && Some(&said.head) == link.head.as_ref();
    let line = |said: &MergeRuleSaid| {
        let words = match said.doubt {
            None => t!("rules.would-approve", name = said.name),
            Some(doubt) => {
                let why = why(doubt, said.about.as_deref().unwrap_or_default());
                t!("rules.would-ask", name = said.name, why = why)
            }
        };
        label(words, MINI, t.text_secondary).wrap().key(format!("rule-says-{}", said.rule))
    };
    s.detail.review.rules.iter().filter(here).map(line).collect()
}

#[cfg(test)]
impl State {
    /// Fills the form, which is under the fold of the test's window, and saves it.
    pub fn write_test_rule(&mut self, tx: &mut Tx) {
        self.rules.form = Form {
            name: TextEdit::new("Docs"),
            paths: TextEdit::new("docs/**"),
            lines: TextEdit::new("50"),
            agents: BTreeSet::from(["a1".to_owned()]),
            labels: BTreeSet::from(["l1".to_owned()]),
            lock_files: false,
        };
        self.save_rule(tx);
    }
}

impl State {
    fn rules_path(&self) -> Option<String> {
        Some(format!("{}/merge-rules", self.workspace_path()?))
    }

    pub fn open_merge_rules(&mut self) {
        self.rules = Rules::default();
        let (Some(path), Some(workspace)) = (self.rules_path(), self.workspace_path()) else { return };
        self.get(&path, |s, read: Result<MergeRules, Failure>, _| {
            s.got_rules(read);
        });
        self.get(&format!("{workspace}/agents"), |s, agents: Result<Vec<Agent>, Failure>, _| match agents {
            Ok(agents) => s.rules.agents = agents,
            Err(failure) => s.fail(failure.message),
        });
        self.get(&format!("{workspace}/labels"), |s, labels: Result<Labels, Failure>, _| match labels {
            Ok(labels) => s.rules.labels = labels.labels,
            Err(failure) => s.fail(failure.message),
        });
        self.get(&format!("{workspace}/members"), |s, people: Result<Vec<Member>, Failure>, _| {
            // Without them, who wrote a rule goes by "Someone".
            if let Ok(people) = people {
                s.rules.people = people;
            }
        });
    }

    /// Whether it was read.
    fn got_rules(&mut self, read: Result<MergeRules, Failure>) -> bool {
        match read {
            Ok(read) if self.route == Route::MergeRules => {
                self.rules.person_paths = TextEdit::new(read.ruling.person_paths.join(", "));
                self.rules.read = Some(read);
                true
            }
            Ok(_) => false,
            Err(failure) => {
                self.fail(failure.message);
                false
            }
        }
    }

    /// Changes what holds for all the rules.
    fn rule_all(&mut self, change: impl FnOnce(&mut MergeRuling)) {
        let (Some(path), Some(read)) = (self.rules_path(), &self.rules.read) else { return };
        let mut ruling = read.ruling.clone();
        change(&mut ruling);
        self.change(request("PUT", &path, Body::json(&ruling)), |s, saved, _| {
            if s.got_rules(saved) {
                s.done(t!("rules.saved"));
            }
        });
    }

    fn save_person_paths(&mut self, _: &mut Tx) {
        let paths = paths_of(&self.rules.person_paths.text);
        self.rule_all(|ruling| ruling.person_paths = paths);
    }

    fn edit_rule(&mut self, rule: &MergeRule) {
        let details = &rule.details;
        self.rules.editing = Some(rule.id.clone());
        self.rules.form = Form {
            name: TextEdit::new(details.name.clone()),
            paths: TextEdit::new(details.paths.join(", ")),
            lines: TextEdit::new(details.max_lines.to_string()),
            agents: details.agents.iter().cloned().collect(),
            labels: details.labels.iter().cloned().collect(),
            lock_files: details.lock_files,
        };
    }

    fn stop_editing_rule(&mut self) {
        (self.rules.editing, self.rules.form) = (None, Form::default());
    }

    fn save_rule(&mut self, _: &mut Tx) {
        let Some(path) = self.rules_path() else { return };
        let form = &self.rules.form;
        let details = MergeRuleDetails {
            name: form.name.text.trim().to_owned(),
            agents: form.agents.iter().cloned().collect(),
            labels: form.labels.iter().cloned().collect(),
            paths: paths_of(&form.paths.text),
            max_lines: form.lines.text.trim().parse().unwrap_or_default(),
            lock_files: form.lock_files,
        };
        let all = !details.agents.is_empty() && !details.labels.is_empty() && !details.paths.is_empty();
        if details.name.is_empty() || !all || !(1..=rules::MERGE_LINES_MAX).contains(&details.max_lines) {
            return self.fail(t!("rules.invalid"));
        }
        let (method, path) = match &self.rules.editing {
            Some(id) => ("PUT", format!("{path}/{id}")),
            None => ("POST", path),
        };
        self.change(request(method, &path, Body::json(&details)), |s, saved, _| {
            if s.got_rules(saved) {
                s.stop_editing_rule();
                s.done(t!("rules.saved-dry"));
            }
        });
    }

    fn switch_rule(&mut self, id: &str, on: bool) {
        let Some(path) = self.rules_path() else { return };
        self.change(
            request("PATCH", &format!("{path}/{id}"), Body::json(&SwitchMergeRule { on })),
            move |s, saved, _| {
                if s.got_rules(saved) {
                    s.done(if on { t!("rules.turned-on") } else { t!("rules.turned-off") });
                }
            },
        );
    }

    fn delete_rule(&mut self, id: &str) {
        let Some(path) = self.rules_path() else { return };
        let gone = id.to_owned();
        let then = move |s: &mut State, deleted: Result<(), Failure>, _: &mut Tx| match deleted {
            Ok(()) => {
                if let Some(read) = &mut s.rules.read {
                    read.rules.retain(|rule| rule.id != gone);
                }
                if s.rules.editing.as_ref() == Some(&gone) {
                    s.stop_editing_rule();
                }
                s.done(t!("rules.deleted"));
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("DELETE", &format!("{path}/{id}"), Body::None), then);
    }
}

impl Page<'_> {
    pub fn merge_rules(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let page = col().child(label(t!("rules.intro"), UI, t.text_secondary).wrap().mb(24.0));
        let Some(read) = &s.rules.read else {
            return page.child(label(t!("rules.loading"), UI, t.text_secondary).role("status"));
        };
        let mut page = page.child(self.ruling(&read.ruling));
        if !read.rules.is_empty() {
            page = page
                .child(section(t, t!("rules.rules"), false))
                .child(card(t, read.rules.iter().map(|rule| self.rule_row(rule, read.trials))));
        }
        page.child(self.rule_form())
    }

    fn ruling(&mut self, ruling: &MergeRuling) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let help = t!("rules.stop-help");
        let stopped = ruling.stopped;
        let stop = Switch::new(stopped)
            .key("rules-stop")
            .label(t!("rules.stop"))
            .hide_label()
            .disabled(s.busy)
            .on_toggle(move |s: &mut State| s.rule_all(|ruling| ruling.stopped = !stopped))
            .build(&t.kit)
            .min_h(24.0)
            .description(help);
        let stop = setting(t, t!("rules.stop"), help, stop, false);

        let mut options = vec![SelectOption::new("", t!("rules.no-forge"))];
        let named = |agent: &&Agent| {
            !s.rules.read.iter().flat_map(|read| &read.rules).any(|rule| rule.details.agents.contains(&agent.id))
        };
        options.extend(s.rules.agents.iter().filter(named).map(|a| SelectOption::new(a.id.clone(), a.name.clone())));
        let current = ruling.forge.as_deref().unwrap_or_default();
        let forge = self
            .select("rules-forge", t!("rules.forge"), &options, current, s.busy)
            .on_choose(|s: &mut State, id, _| {
                let forge = Some(id.to_owned()).filter(|id| !id.is_empty());
                s.rule_all(|ruling| ruling.forge = forge);
            })
            .build(&t.kit, self.layer);
        let forge = setting(t, t!("rules.forge"), t!("rules.forge-help"), forge, narrow);

        let help = t!("rules.person-paths-help");
        let paths = field(t, "rules-person-paths", t!("rules.person-paths"), &s.rules.person_paths)
            .w(self.control_width())
            .max_len(20_000)
            .autofill(Autofill::Off)
            .description(help)
            .on_edit(|s: &mut State| &mut s.rules.person_paths)
            .on_submit(State::save_person_paths);
        let paths = setting(t, t!("rules.person-paths"), help, paths, narrow);
        let save = button(t, t!("rules.save-paths"), Tone::Primary, !s.busy).key("rules-save-paths");
        let save = if s.busy { save } else { save.on_press(State::save_person_paths) };
        col().child(section(t, t!("rules.all"), true)).child(card(t, [stop, forge, paths])).child(actions().child(save))
    }

    /// A line for each of these to pick, with its switch.
    fn picks(
        &self,
        of: &str,
        items: Vec<(String, String)>,
        picked: fn(&mut State) -> &mut BTreeSet<String>,
        on: &BTreeSet<String>,
    ) -> Vec<El> {
        let t = self.t;
        let line = |(id, name): (String, String)| {
            let switch = Switch::new(on.contains(&id))
                .key(format!("rule-{of}-{id}"))
                .label(name.clone())
                .hide_label()
                .on_toggle(move |s: &mut State| {
                    let picked = picked(s);
                    if !picked.remove(&id) {
                        picked.insert(id.clone());
                    }
                })
                .build(&t.kit)
                .min_h(24.0);
            row()
                .w_full()
                .min_h(48.0)
                .py(8.0)
                .px(16.0)
                .gap(8.0)
                .center_y()
                .child(label(name, UI, t.text).grow(1.0).truncate())
                .child(switch)
        };
        if items.is_empty() {
            return vec![label(t!("rules.nothing-to-pick"), UI, t.text_secondary).wrap().py(12.0).px(16.0)];
        }
        items.into_iter().map(line).collect()
    }

    fn rule_form(&mut self) -> El {
        let (s, t, narrow, width) = (self.s, self.t, self.narrow(), self.control_width());
        let form = &s.rules.form;
        let input = |key: &str, name: &'static str, help: &'static str, edit: &TextEdit, most: usize| {
            field(t, key, name, edit)
                .w(width)
                .max_len(most)
                .required(true)
                .autofill(Autofill::Off)
                .description(help)
                .on_submit(State::save_rule)
        };
        let (name, paths, lines) = (t!("common.name"), t!("rules.paths"), t!("rules.max-lines"));
        let (name_help, paths_help, lines_help) =
            (t!("rules.name-help"), t!("rules.paths-help"), t!("rules.max-lines-help"));
        let lock_help = t!("rules.lock-files-help");
        let lock = Switch::new(form.lock_files)
            .key("rule-lock-files")
            .label(t!("rules.lock-files"))
            .hide_label()
            .on_toggle(|s: &mut State| s.rules.form.lock_files = !s.rules.form.lock_files)
            .build(&t.kit)
            .min_h(24.0)
            .description(lock_help);
        let rows = [
            setting(
                t,
                name,
                name_help,
                input("rule-name", name, name_help, &form.name, 100).on_edit(|s: &mut State| &mut s.rules.form.name),
                narrow,
            ),
            setting(
                t,
                paths,
                paths_help,
                input("rule-paths", paths, paths_help, &form.paths, 20_000)
                    .on_edit(|s: &mut State| &mut s.rules.form.paths),
                narrow,
            ),
            setting(
                t,
                lines,
                lines_help,
                input("rule-lines", lines, lines_help, &form.lines, 6).on_edit(|s: &mut State| &mut s.rules.form.lines),
                narrow,
            ),
            setting(t, t!("rules.lock-files"), lock_help, lock, false),
        ];
        let forge = s.rules.read.as_ref().and_then(|read| read.ruling.forge.as_ref());
        let agents = s.rules.agents.iter().filter(|agent| Some(&agent.id) != forge);
        let agents = agents.map(|agent| (agent.id.clone(), agent.name.clone())).collect();
        let labels = s.rules.labels.iter().map(|label| (label.id.clone(), label.name.clone())).collect();
        let editing = s.rules.editing.is_some();
        let mut buttons = actions();
        if editing {
            let cancel = button(t, t!("common.cancel"), Tone::Ghost, true)
                .key("rule-cancel")
                .on_press(|s: &mut State| s.stop_editing_rule());
            buttons = buttons.child(cancel);
        }
        col()
            .key("rule-form")
            .child(section(t, if editing { t!("rules.change") } else { t!("rules.new") }, false))
            .child(label(t!("rules.new-help"), UI, t.text_secondary).wrap().mb(8.0))
            .child(card(t, rows))
            .child(section(t, t!("rules.agents"), false))
            .child(label(t!("rules.agents-help"), UI, t.text_secondary).wrap().mb(8.0))
            .child(card(t, self.picks("agent", agents, |s| &mut s.rules.form.agents, &form.agents)))
            .child(section(t, t!("rules.labels"), false))
            .child(label(t!("rules.labels-help"), UI, t.text_secondary).wrap().mb(8.0))
            .child(card(t, self.picks("label", labels, |s| &mut s.rules.form.labels, &form.labels)))
            .child(buttons.child(self.submit(t!("rules.save"), State::save_rule)))
    }

    fn rule_row(&self, rule: &MergeRule, trials: i64) -> El {
        let (s, t) = (self.s, self.t);
        let (id, on) = (rule.id.clone(), rule.on);
        let ready = on || rule.tried >= trials;
        let state = if on { t!("rules.on").to_owned() } else { t!("rules.dry-run").to_owned() };
        let agreed = t!("rules.agreed", agreed = rule.agreed, tried = rule.tried, trials = trials);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(rule.details.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(format!("{state} · {agreed}"), MINI, t.text_secondary).wrap().key(format!("rule-tried-{id}")))
            .child(
                label(
                    t!(
                        "rules.summary",
                        paths = rule.details.paths.join(", "),
                        lines = rule.details.max_lines,
                        who = s.rules.name_of(&rule.author)
                    ),
                    MINI,
                    t.text_secondary,
                )
                .wrap(),
            );
        let switch = Switch::new(on)
            .key(format!("rule-on-{id}"))
            .label(t!("rules.turn-on", name = rule.details.name))
            .hide_label()
            .disabled(s.busy || !ready)
            .on_toggle({
                let id = id.clone();
                move |s: &mut State| s.switch_rule(&id, !on)
            })
            .build(&t.kit)
            .min_h(24.0);
        let button = |name: &str, key: &str, what: String| {
            small_button(t, name, Tone::Ghost).key(format!("{key}-{id}")).label(what).disabled(s.busy)
        };
        let shown = rule.clone();
        let edit = button(t!("common.edit"), "edit-rule", t!("rules.edit-of", name = rule.details.name))
            .on_press(move |s: &mut State| s.edit_rule(&shown));
        let gone = id.clone();
        let remove = button(t!("common.delete"), "delete-rule", t!("rules.delete-of", name = rule.details.name))
            .on_press(move |s: &mut State| s.delete_rule(&gone));
        row()
            .key(format!("rule-{id}"))
            .w_full()
            .min_h(60.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .flex_wrap()
            .center_y()
            .child(words.min_w(180.0))
            .child(edit)
            .child(remove)
            .child(switch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_typed_between_commas_and_keep_their_spaces() {
        assert_eq!(paths_of(" docs/**, my docs/a.md,,\n*.md "), ["docs/**", "my docs/a.md", "*.md"]);
    }
}
