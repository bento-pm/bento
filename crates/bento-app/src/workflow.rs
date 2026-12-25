//! How a team handles its flow of issues, under its settings (#166): triage, deadlines by priority, and AI; and how
//! the workspace runs AI, for its admins.

use bento_api::{Agent, AiMode, Slas, TeamFlow, WorkspaceAi, WorkspaceAiChange};
use rune::{Autofill, El, SecretInput, TextEdit, Tx, col};
use rune_kit::{Menu, MenuItem, MenuState, Switch};

use crate::client::{Body, Failure};
use crate::route::Route;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::UI;
use crate::ui::{Tone, card, field, label, secret_field, section, setting, small_button};

const PRIORITIES: [(&str, &str); 4] = [("urgent", "Urgent"), ("high", "High"), ("medium", "Medium"), ("low", "Low")];
const HOURS_INVALID: &str = "A deadline is a whole number of hours, 1 to 8760, or empty for none.";

/// The flow of the team whose settings are open. `None` until the server answers.
#[derive(Default)]
pub struct FlowForm {
    team: Option<String>,
    triage: bool,
    /// Hours, by priority as `PRIORITIES` orders them.
    hours: [TextEdit; 4],
    ai: Option<AiMode>,
    ai_agent: Option<String>,
    ai_menu: MenuState,
    /// Edited when an hour field is out of `hours`, which cannot happen.
    spare: TextEdit,
}

impl FlowForm {
    fn new(team: String, flow: &TeamFlow) -> Self {
        let Slas { urgent, high, medium, low } = flow.slas;
        let hours = [urgent, high, medium, low]
            .map(|minutes| TextEdit::new(minutes.map(|m| m.div_ceil(60).to_string()).unwrap_or_default()));
        Self {
            team: Some(team),
            triage: flow.triage,
            hours,
            ai: flow.ai,
            ai_agent: flow.ai_agent.clone(),
            ..Self::default()
        }
    }

    fn flow(&self) -> Result<TeamFlow, &'static str> {
        let minutes = |edit: &TextEdit| -> Result<Option<u32>, &'static str> {
            let text = edit.text.trim();
            if text.is_empty() {
                return Ok(None);
            }
            let hours: u32 = text.parse().map_err(|_| HOURS_INVALID)?;
            if !(1..=8760).contains(&hours) {
                return Err(HOURS_INVALID);
            }
            Ok(Some(hours.saturating_mul(60)))
        };
        let [urgent, high, medium, low] = &self.hours;
        let (urgent, high, medium, low) = (minutes(urgent)?, minutes(high)?, minutes(medium)?, minutes(low)?);
        Ok(TeamFlow {
            triage: self.triage,
            slas: Slas { urgent, high, medium, low },
            ai: self.ai,
            ai_agent: self.ai_agent.clone(),
        })
    }
}

/// How the workspace runs AI, for its admins. `None` until the server answers.
#[derive(Default)]
pub struct AiForm {
    loaded: bool,
    mode: AiMode,
    agent: Option<String>,
    url: TextEdit,
    model: TextEdit,
    /// Typed to replace the kept one; empty keeps it.
    key: SecretInput,
    key_set: bool,
    /// The agents of the workspace, to pick from.
    agents: Vec<Agent>,
    mode_menu: MenuState,
    agent_menu: MenuState,
}

fn mode_name(mode: Option<AiMode>) -> &'static str {
    match mode {
        None => "As the workspace",
        Some(AiMode::Off) => "Off",
        Some(AiMode::Agent) => "An agent",
        Some(AiMode::Llm) => "A model",
    }
}

impl State {
    fn flow_path(&self) -> Option<String> {
        let Route::Team(id) = &self.route else { return None };
        Some(format!("{}/teams/{id}/flow", self.workspace_path()?))
    }

    /// With the team's settings.
    pub fn load_flow(&mut self) {
        let Some(path) = self.flow_path() else { return };
        let Route::Team(team) = self.route.clone() else { return };
        self.flow = FlowForm::default();
        self.get(&path.clone(), move |s, flow: Result<TeamFlow, Failure>, _| {
            if s.flow_path() != Some(path) {
                return;
            }
            match flow {
                Ok(flow) => s.flow = FlowForm::new(team, &flow),
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn save_flow(&mut self, _: &mut Tx) {
        let Some(path) = self.flow_path() else { return };
        let flow = match self.flow.flow() {
            Ok(flow) => flow,
            Err(message) => return self.fail(message),
        };
        let team = self.flow.team.clone().unwrap_or_default();
        self.change(
            request("PUT", &path, Body::json(&flow)),
            move |s, saved: Result<TeamFlow, Failure>, _| match saved {
                Ok(saved) if s.flow.team.as_deref() == Some(team.as_str()) => {
                    s.flow = FlowForm::new(team, &saved);
                    s.done("Workflow saved.");
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            },
        );
    }

    fn ai_path(&self) -> Option<String> {
        Some(format!("{}/ai", self.workspace_path()?))
    }

    pub fn open_ai(&mut self) {
        self.ai = AiForm::default();
        let Some(path) = self.ai_path() else { return };
        self.get(&path, |s, ai: Result<WorkspaceAi, Failure>, _| match ai {
            Ok(ai) if s.route == Route::Ai => s.show_ai(&ai),
            Ok(_) => {}
            Err(failure) => s.fail(failure.message),
        });
        let Some(workspace) = self.workspace_path() else { return };
        self.get(&format!("{workspace}/agents"), |s, agents: Result<Vec<Agent>, Failure>, _| {
            if let Ok(agents) = agents {
                s.ai.agents = agents;
            }
        });
    }

    fn show_ai(&mut self, ai: &WorkspaceAi) {
        let agents = std::mem::take(&mut self.ai.agents);
        self.ai = AiForm {
            loaded: true,
            mode: ai.mode,
            agent: ai.agent.clone(),
            url: TextEdit::new(ai.llm_url.clone().unwrap_or_default()),
            model: TextEdit::new(ai.llm_model.clone().unwrap_or_default()),
            key: SecretInput::default(),
            key_set: ai.llm_key_set,
            agents,
            ..AiForm::default()
        };
    }

    fn save_ai(&mut self, _: &mut Tx) {
        let Some(path) = self.ai_path() else { return };
        let form = &self.ai;
        let typed = |edit: &TextEdit| Some(edit.text.trim().to_owned()).filter(|text| !text.is_empty());
        let change = WorkspaceAiChange {
            mode: form.mode,
            agent: form.agent.clone(),
            llm_url: typed(&form.url),
            llm_model: typed(&form.model),
            llm_key: form.key.expose_secret(|key| Some(key.trim().to_owned()).filter(|key| !key.is_empty())),
        };
        self.change(
            request("PUT", &path, Body::json(&change)),
            |s, saved: Result<WorkspaceAi, Failure>, _| match saved {
                Ok(saved) if s.route == Route::Ai => {
                    s.show_ai(&saved);
                    s.done("AI settings saved.");
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            },
        );
    }
}

impl Page<'_> {
    /// Under a team's settings, for its members and the admins.
    pub fn team_flow(&mut self, may_change: bool) -> Option<El> {
        let (s, t, narrow, width) = (self.s, self.t, self.narrow(), self.control_width());
        let form = &s.flow;
        form.team.as_ref()?;
        let triage_help = "People outside the team may file issues in it. They wait in its Triage tab until a member \
                           accepts or declines them.";
        let triage = Switch::new(form.triage)
            .key("team-triage")
            .label("Triage")
            .hide_label()
            .disabled(!may_change)
            .on_toggle(|s: &mut State| s.flow.triage = !s.flow.triage)
            .build(&t.kit)
            .min_h(24.0)
            .description(triage_help);
        let mut rows = vec![setting(t, "Triage", triage_help, triage, false)];
        for (at, ((key, name), hours)) in PRIORITIES.into_iter().zip(&form.hours).enumerate() {
            let help = format!(
                "Hours to finish an issue of {} priority, from when it is created or accepted.",
                name.to_lowercase()
            );
            let input = field(t, &format!("sla-{key}"), &format!("{name} deadline, in hours"), hours)
                .w(width.min(120.0))
                .max_len(4)
                .autofill(Autofill::Off)
                .disabled(!may_change)
                .description("Empty: no deadline.")
                .on_edit(move |s: &mut State| s.flow.hours.get_mut(at).unwrap_or(&mut s.flow.spare))
                .on_submit(State::save_flow);
            rows.push(setting(t, &format!("{name} deadline"), &help, input, narrow));
        }
        let ai_help =
            "Suggests duplicates, a summary and properties for new issues, and for those that come in triage.";
        let mut menu = Menu::new("team-ai-menu")
            .label("AI")
            .gutter(4.0)
            .min_width(200.0)
            .open_state(&form.ai_menu, |s: &mut State| &mut s.flow.ai_menu);
        for mode in [None, Some(AiMode::Off), Some(AiMode::Agent), Some(AiMode::Llm)] {
            let key = format!("team-ai-{}", mode_name(mode).to_lowercase().replace(' ', "-"));
            menu = menu.item(MenuItem::new(mode_name(mode)).key(key).on_select(move |s: &mut State| s.flow.ai = mode));
        }
        let trigger = small_button(t, mode_name(form.ai), Tone::Secondary).key("team-ai").disabled(!may_change);
        rows.push(setting(t, "AI assistance", ai_help, menu.trigger(trigger).build(&t.kit, self.layer), narrow));
        let mut part = col().key("team-flow").child(section(t, "Workflow", false)).child(card(t, rows));
        if may_change {
            part = part.child(crate::settings::actions().child(self.submit("Save workflow", State::save_flow)));
        }
        Some(part)
    }

    /// The workspace's AI, for its admins.
    pub fn ai_settings(&mut self) -> El {
        let (s, t, narrow, width) = (self.s, self.t, self.narrow(), self.control_width());
        let form = &s.ai;
        if !form.loaded {
            return col().child(label("Loading…", UI, t.text_secondary).role("status"));
        }
        let intro = "AI suggests duplicates, a summary, a priority, labels and an assignee for an issue. It changes \
                     nothing until a member applies it. Teams may choose otherwise in their settings.";
        let mut mode_menu = Menu::new("ai-mode-menu")
            .label("How it runs")
            .gutter(4.0)
            .min_width(200.0)
            .open_state(&form.mode_menu, |s: &mut State| &mut s.ai.mode_menu);
        for mode in [AiMode::Off, AiMode::Agent, AiMode::Llm] {
            let key = format!("ai-mode-{}", mode_name(Some(mode)).to_lowercase().replace(' ', "-"));
            let item = MenuItem::new(mode_name(Some(mode))).key(key);
            mode_menu = mode_menu.item(item.on_select(move |s: &mut State| s.ai.mode = mode));
        }
        let trigger = small_button(t, mode_name(Some(form.mode)), Tone::Secondary).key("ai-mode");
        let mode_help = "An agent: a session one of its runners takes. A model: Bento calls it, with the issue, the \
                         labels and people of its team, and the titles of its other open issues.";
        let mut rows =
            vec![setting(t, "How it runs", mode_help, mode_menu.trigger(trigger).build(&t.kit, self.layer), narrow)];
        if form.mode == AiMode::Agent {
            let agent_name = form
                .agent
                .as_ref()
                .map(|id| form.agents.iter().find(|a| a.id == *id).map_or("An agent", |a| a.name.as_str()))
                .unwrap_or("None");
            let mut agent_menu = Menu::new("ai-agent-menu")
                .label("Agent")
                .gutter(4.0)
                .min_width(200.0)
                .open_state(&form.agent_menu, |s: &mut State| &mut s.ai.agent_menu);
            for agent in &form.agents {
                let id = agent.id.clone();
                let item = MenuItem::new(agent.name.clone()).key(format!("ai-agent-{id}"));
                agent_menu = agent_menu.item(item.on_select(move |s: &mut State| s.ai.agent = Some(id.clone())));
            }
            let trigger = small_button(t, agent_name, Tone::Secondary).key("ai-agent");
            let agent_help = "Its runners answer with the suggestion. Any member may ask it, whoever it is granted to.";
            rows.push(setting(t, "Agent", agent_help, agent_menu.trigger(trigger).build(&t.kit, self.layer), narrow));
        }
        if form.mode == AiMode::Llm {
            let url = field(t, "ai-url", "Model URL", &form.url)
                .w(width)
                .autofill(Autofill::Off)
                .description("An OpenAI-compatible chat completions URL, of a public address.")
                .on_edit(|s: &mut State| &mut s.ai.url)
                .on_submit(State::save_ai);
            rows.push(setting(t, "Model URL", "Such as https://api.openai.com/v1/chat/completions.", url, narrow));
            let model = field(t, "ai-model", "Model", &form.model)
                .w(width)
                .max_len(200)
                .autofill(Autofill::Off)
                .on_edit(|s: &mut State| &mut s.ai.model)
                .on_submit(State::save_ai);
            rows.push(setting(t, "Model", "Its name at that address.", model, narrow));
            let key_help =
                if form.key_set { "A key is kept. Type another to replace it." } else { "Sent as a bearer token." };
            let dots = if form.key_set { "••••••••••••" } else { "" };
            let key = secret_field(t, "ai-key", "API key", &form.key)
                .w(width)
                .placeholder(dots, t.text_tertiary)
                .autofill(Autofill::Off)
                .on_secret_edit(|s: &mut State| &mut s.ai.key)
                .on_submit(State::save_ai);
            rows.push(setting(t, "API key", key_help, key, narrow));
        }
        col()
            .key("ai-settings")
            .child(label(intro, UI, t.text_secondary).wrap().mb(16.0))
            .child(section(t, "AI assistance", true))
            .child(card(t, rows))
            .child(crate::settings::actions().child(self.submit("Save", State::save_ai)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadlines_are_whole_hours_sent_as_minutes() {
        let flow = TeamFlow { slas: Slas { urgent: Some(90), ..Slas::default() }, ..TeamFlow::default() };
        let mut form = FlowForm::new("t1".into(), &flow);
        assert_eq!(form.hours[0].text, "2", "90 minutes show as 2 hours");
        form.hours[1] = TextEdit::new(" 24 ");
        assert_eq!(form.flow().unwrap().slas, Slas { urgent: Some(120), high: Some(1440), medium: None, low: None });
        for wrong in ["0", "8761", "1.5", "soon"] {
            form.hours[2] = TextEdit::new(wrong);
            assert_eq!(form.flow(), Err(HOURS_INVALID), "{wrong}");
        }
    }
}
