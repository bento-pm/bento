//! The settings screens.

use bento_api::{Account, EmailNotifications, Workspace, rules};
use rune::{Autofill, El, HasPopup, ScrollSpec, Tx, col, el, icon, row, spacer, text_input};
use rune_kit::{ControlSize, Select, SelectAppearance, SelectOption, Switch};

use crate::forms::{EMAIL_FIELDS, ImageChange, ImageField, Picture, STORAGE_FIELDS};
use crate::icons;
use crate::preference::ThemeChoice;
use crate::route::Route;
use crate::state::State;
use crate::theme::{
    Accent, CODE, Density, HAIRLINE, Home, Look, MINI, NARROW, TITLE, TextSize, Theme, UI, UI_MEDIUM, radius, vivid,
};
use crate::ui::{
    LogoSize, Tone, button, button_box, card, chevron, field, frame, label, link, locked_field, logo, name_and_help,
    nav_icon, nav_item, nav_section, notice, photo, pill, secret_field, section, select_look, setting, setting_with,
    small_button, workspace_logo,
};

/// What a settings screen is drawn with.
pub struct Page<'a> {
    pub s: &'a State,
    pub t: &'a Theme,
    pub account: &'a Account,
    pub window: (f32, f32),
    pub layer: &'a mut Vec<El>,
}

impl Page<'_> {
    pub fn narrow(&self) -> bool {
        self.window.0 <= NARROW
    }

    /// The width between the gutters, which shrink with the window.
    fn content_width(&self) -> f32 {
        let panel = crate::ui::main_width(self.window);
        (panel - 2.0 * (self.window.0 * 0.04).clamp(16.0, 48.0)).min(960.0)
    }

    pub fn control_width(&self) -> f32 {
        let row = self.content_width() - 32.0;
        if self.narrow() { row } else { (row * 0.4).clamp(200.0, 360.0) }
    }

    pub fn view(mut self) -> El {
        let body = match &self.s.route {
            Route::Profile => self.profile(),
            Route::Workspaces => self.workspaces(),
            Route::NewWorkspace | Route::Workspace(_) => self.workspace_form(),
            Route::Teams => self.teams(),
            Route::NewTeam | Route::Team(_) => self.team_form(),
            Route::Labels => self.labels_page(),
            Route::Members => self.members(),
            Route::ApiKeys => self.api_keys(),
            Route::ConnectedApps => self.connected_apps(),
            Route::OpenSessions => self.open_sessions(),
            route if crate::admin::is_admin(route) => self.admin(),
            Route::NotFound => col().child(label(t!("settings.nothing-here"), UI, self.t.text_secondary)),
            _ => self.preferences(),
        };
        let (t, route) = (self.t, &self.s.route);
        let heading = label(route.title(), TITLE, t.title).role("heading").level(1);
        let mut head = row().center_y().gap(16.0).mb(32.0).child(heading).child(spacer());
        let create = match route {
            Route::Workspaces => Some((t!("settings.create-workspace"), Route::NewWorkspace)),
            Route::Teams => Some((t!("settings.create-team"), Route::NewTeam)),
            _ => None,
        };
        if *route == Route::Members && self.account.current().is_some_and(Workspace::is_admin) {
            head = head.child(self.invite_button());
        }
        if let Some((name, to)) = create {
            let create = button_box(t, Tone::Primary, true)
                .h(28.0)
                .px(12.0)
                .radius(radius::CONTROL)
                .child(icon(&icons::PLUS, 16.0).color(t.primary_text))
                .child(label(name, UI_MEDIUM, t.primary_text))
                .label(name);
            head = head.child(link(create, to));
        }
        let mut content = col().w(self.content_width()).child(head);
        if let Some(message) = &self.s.notice {
            content = content.child(notice(t, message));
        }
        let top = (self.window.1 * 0.07).clamp(48.0, 64.0);
        let scroll = col()
            .key("settings")
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .items_center()
            .pt(top)
            .pb(48.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .child(content.child(body));
        let mut main = col().child(scroll);
        let up = match route {
            Route::NewWorkspace | Route::Workspace(_) => Some((t!("settings.workspaces"), Route::Workspaces)),
            Route::NewTeam | Route::Team(_) => Some((t!("settings.teams"), Route::Teams)),
            Route::RecurringTasks(id) => Some((t!("common.team"), Route::Team(id.clone()))),
            _ => None,
        };
        if let Some((name, to)) = up {
            let crumb = row()
                .absolute(16.0, 12.0)
                .h(24.0)
                .gap(4.0)
                .center_y()
                .hover_group()
                .label(name)
                .child(icon(&icons::CRUMB, 12.0).color(t.text_secondary).group_color(t.text))
                .child(label(name, UI, t.text_secondary).group_color(t.text));
            main = main.child(link(crumb, to));
        }
        let sidebar = self.sidebar();
        frame(self.s, self.t, self.window, sidebar, main, self.layer)
    }

    fn sidebar(&self) -> El {
        let (t, route) = (self.t, &self.s.route);
        let item = |glyph, name, to: Route, active: bool| link(nav_item(t, nav_icon(glyph), name, active), to);
        let back = row()
            .h(28.0)
            .mb(8.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(radius::CONTROL)
            .hover_group()
            .hover_fill(t.translucent)
            .label(t!("settings.back-to-app"))
            .child(icon(&icons::BACK, 16.0).color(t.text_secondary).group_color(t.text))
            .child(label(t!("settings.back-to-app"), UI, t.text_secondary).group_color(t.text));
        let in_workspaces = matches!(route, Route::Workspaces | Route::NewWorkspace);
        let mut sidebar = col()
            .child(link(back, Route::Issues))
            .child(nav_section(t, t!("settings.account")))
            .child(item(&icons::PROFILE, t!("settings.profile"), Route::Profile, *route == Route::Profile))
            .child(item(
                &icons::PREFERENCES,
                t!("settings.preferences"),
                Route::Preferences,
                *route == Route::Preferences,
            ))
            .child(item(
                &icons::DEVICES,
                t!("settings.open-sessions"),
                Route::OpenSessions,
                *route == Route::OpenSessions,
            ))
            .child(item(&icons::WORKSPACES, t!("settings.workspaces"), Route::Workspaces, in_workspaces));
        if let Some(current) = self.account.current().filter(|w| w.is_admin()) {
            let to = Route::Workspace(current.id.clone());
            let active = matches!(route, Route::Workspace(_));
            sidebar = sidebar.child(nav_section(t, t!("settings.administration"))).child(item(
                &icons::WORKSPACE,
                t!("settings.workspace"),
                to,
                active,
            ));
        }
        if self.account.current().is_some() {
            let active = matches!(route, Route::Teams | Route::NewTeam | Route::Team(_) | Route::RecurringTasks(_));
            let labels = item(&icons::LABEL, t!("common.labels"), Route::Labels, *route == Route::Labels);
            sidebar = sidebar
                .child(nav_section(t, t!("settings.workspace")))
                .child(item(&icons::TEAMS, t!("settings.teams"), Route::Teams, active))
                .child(labels)
                .child(item(&icons::COMPOSE, t!("templates.templates"), Route::Templates, *route == Route::Templates));
        }
        if self.account.current().is_some_and(|w| !w.is_guest()) {
            let active = *route == Route::Members;
            sidebar = sidebar.child(item(&icons::MEMBERS, t!("common.members"), Route::Members, active));
        }
        if self.account.current().is_some() {
            sidebar =
                sidebar.child(item(&icons::API, t!("settings.api-keys"), Route::ApiKeys, *route == Route::ApiKeys));
            let active = *route == Route::ConnectedApps;
            sidebar = sidebar.child(item(&icons::LINK, t!("settings.connected-apps"), Route::ConnectedApps, active));
        }
        if self.account.current().is_some_and(Workspace::is_admin) {
            sidebar = sidebar.child(item(&icons::GIT, "GitHub", Route::GitHub, *route == Route::GitHub));
            sidebar = sidebar.child(item(
                &icons::WEBHOOK,
                t!("settings.webhooks"),
                Route::Webhooks,
                *route == Route::Webhooks,
            ));
            let active = *route == Route::Extensions;
            sidebar = sidebar.child(item(&icons::EXTENSIONS, t!("settings.extensions"), Route::Extensions, active));
        }
        // An admin makes agents too: the section never shows empty.
        if self.account.current().is_some_and(Workspace::makes_agents) {
            sidebar = sidebar.child(nav_section(t, t!("settings.automation"))).child(item(
                &icons::AGENT,
                t!("settings.agents"),
                Route::Agents,
                *route == Route::Agents,
            ));
        }
        if self.account.current().is_some_and(Workspace::is_admin) {
            let active = *route == Route::Runners;
            sidebar = sidebar.child(item(&icons::RUNNERS, t!("settings.runners"), Route::Runners, active));
            let active = *route == Route::MergeRules;
            sidebar = sidebar.child(item(&icons::MERGE, t!("settings.merge-rules"), Route::MergeRules, active));
            sidebar = sidebar.child(item(&icons::AI, t!("settings.ai"), Route::Ai, *route == Route::Ai));
        }
        if self.account.is_admin {
            let active = *route == Route::Storage;
            sidebar = sidebar.child(nav_section(t, t!("settings.instance"))).child(item(
                &icons::STORAGE,
                t!("settings.storage"),
                Route::Storage,
                active,
            ));
            sidebar = sidebar.child(item(&icons::EMAIL, t!("common.email"), Route::Email, *route == Route::Email));
            sidebar =
                sidebar.child(item(&icons::SIGN_IN, t!("settings.sign-in"), Route::SignIn, *route == Route::SignIn));
        }
        sidebar
    }

    fn preferences(&mut self) -> El {
        let options = ThemeChoice::ALL.map(|theme| SelectOption::new(theme.id(), theme.label()));
        let select = self
            .select("theme", t!("settings.interface-theme"), &options, self.s.theme.id(), false)
            .on_choose(|s: &mut State, id, tx| s.set_theme(ThemeChoice::parse(id), tx))
            .build(&self.t.kit, self.layer);
        let select = select_look(self.t, select);
        let help = t!("settings.theme-help");
        let row = setting(self.t, t!("settings.interface-theme"), help, select, self.narrow());
        let help = t!("settings.shortcuts-help");
        let keys = Switch::new(self.s.single_keys)
            .key("single-keys")
            .label(t!("settings.keyboard-shortcuts"))
            .hide_label()
            .on_toggle(|s: &mut State| s.set_single_keys(!s.single_keys))
            .build(&self.t.kit)
            .min_h(24.0)
            .description(help);
        let keys = setting(self.t, t!("settings.keyboard-shortcuts"), help, keys, self.narrow());
        let email = self.email_notifications();
        let device = crate::notify::line(self.s, self.t, self.narrow());
        let language = self.language();
        let name = t!("settings.home");
        let options = Home::ALL.map(|home| SelectOption::new(home.id(), home.label()));
        let select = self
            .select("home", name, &options, self.s.home.id(), false)
            .on_choose(|s: &mut State, id, _| s.set_home(Home::parse(id)))
            .build(&self.t.kit, self.layer);
        let home = setting(self.t, name, t!("settings.home-help"), select_look(self.t, select), self.narrow());
        let appearance = self.appearance(row);
        col()
            .child(section(self.t, t!("settings.interface"), true))
            .child(card(self.t, [language, home, keys]))
            .child(section(self.t, t!("settings.appearance"), false))
            .child(appearance)
            .child(section(self.t, t!("settings.notifications"), false))
            .child(card(self.t, crate::notify::HERE.then_some(device).into_iter().chain([email])))
    }

    /// The theme, then what is Bento's own to choose: the accent, the contrast and the room lines take.
    fn appearance(&mut self, theme: El) -> El {
        let t = self.t;
        let dark = t.dark;
        let swatch = |accent: Accent| {
            let on = self.s.look_in(t.dark).accent == accent;
            let color = Theme::with(t.dark, Look { accent, contrast: false }).accent;
            let dot = el().size(20.0, 20.0).radius(10.0).fill(color);
            // The one chosen has a ring of its own color around it.
            el().size(28.0, 28.0)
                .center()
                .radius(14.0)
                .border(if on { 2.0 } else { 0.0 }, color)
                .key(format!("accent-{}", accent.id()))
                .role("radio")
                .checked(on)
                .label(accent.label())
                .help(accent.label())
                .focus_ring(2.0, 2.0, t.accent)
                .child(dot)
                .on_press(move |s: &mut State| s.set_accent(accent, dark))
        };
        let name = t!("settings.accent");
        let swatches = row().gap(4.0).role("radiogroup").label(name).children(Accent::ALL.map(swatch));
        let accent = setting(t, name, t!("settings.accent-help"), swatches, self.narrow());
        let name = t!("settings.contrast");
        let help = t!("settings.contrast-help");
        let contrast = Switch::new(self.s.look.contrast)
            .key("contrast")
            .label(name)
            .hide_label()
            .on_toggle(|s: &mut State| s.set_contrast(!s.look.contrast))
            .build(&t.kit)
            .min_h(24.0)
            .description(help);
        let contrast = setting(t, name, help, contrast, self.narrow());
        let name = t!("settings.density");
        let options = Density::ALL.map(|density| SelectOption::new(density.id(), density.label()));
        let select = self
            .select("density", name, &options, self.s.density.id(), false)
            .on_choose(|s: &mut State, id, _| s.set_density(Density::parse(id)))
            .build(&t.kit, self.layer);
        let density = setting(t, name, t!("settings.density-help"), select_look(t, select), self.narrow());
        let name = t!("settings.reduce-motion");
        let help = t!("settings.reduce-motion-help");
        let still = Switch::new(self.s.still)
            .key("reduce-motion")
            .label(name)
            .hide_label()
            .on_toggle(|s: &mut State| s.set_still(!s.still))
            .build(&t.kit)
            .min_h(24.0)
            .description(help);
        let still = setting(t, name, help, still, self.narrow());
        let name = t!("settings.text-size");
        let options = TextSize::ALL.map(|size| SelectOption::new(size.id(), size.label()));
        let select = self
            .select("text-size", name, &options, self.s.text_size.id(), false)
            .on_choose(|s: &mut State, id, _| s.set_text_size(TextSize::parse(id)))
            .build(&t.kit, self.layer);
        let size = setting(t, name, t!("settings.text-size-help"), select_look(t, select), self.narrow());
        card(t, [theme, accent, contrast, density, size, still])
    }

    fn email_notifications(&mut self) -> El {
        let name = t!("settings.email-notifications");
        let options = EmailNotifications::ALL.map(|choice| SelectOption::new(choice_id(choice), choice_label(choice)));
        let current = choice_id(self.account.email_notifications);
        let select = self
            .select("email-notifications", name, &options, current, false)
            .on_choose(|s: &mut State, id, _| {
                if let Some(choice) = EmailNotifications::ALL.into_iter().find(|c| choice_id(*c) == id) {
                    s.set_email_notifications(choice);
                }
            })
            .build(&self.t.kit, self.layer);
        let help = t!("settings.email-notifications-help");
        setting(self.t, name, help, select_look(self.t, select), self.narrow())
    }

    fn language(&mut self) -> El {
        let name = t!("settings.language");
        let mut options = vec![SelectOption::new("system", t!("settings.language-system"))];
        options.extend(crate::i18n::languages().map(|(id, label)| SelectOption::new(id, label)));
        let current = self.account.language.as_deref().unwrap_or("system");
        let select = self
            .select("language", name, &options, current, false)
            .on_choose(|s: &mut State, id, _| s.set_language(if id == "system" { "" } else { id }))
            .build(&self.t.kit, self.layer);
        setting(self.t, name, t!("settings.language-help"), select_look(self.t, select), self.narrow())
    }

    pub fn select(&self, key: &str, name: &str, options: &[SelectOption], current: &str, locked: bool) -> Select {
        let (state, id) = (self.s.selects.get(key).cloned().unwrap_or_default(), key.to_owned());
        Select::options(key, options.iter().cloned())
            .label(name)
            .current(Some(current))
            .appearance(SelectAppearance::Field)
            .control_size(ControlSize::Large)
            // With `Cx::web_focus` the list would keep the focus to itself, where the arrows do nothing.
            .popup_autofocus(true)
            .width(self.control_width())
            .open_state(&state, move |s: &mut State| s.selects.entry(id.clone()).or_default())
            .disabled(locked)
    }

    fn profile(&self) -> El {
        let (t, form) = (self.t, &self.s.profile);
        let preview = photo(&form.name.text, self.image(&form.photo));
        let name = field(t, "name", t!("settings.full-name"), &form.name)
            .w(self.control_width())
            .max_len(64)
            .required(true)
            .autofill(Autofill::Name)
            .description(t!("settings.full-name-help"))
            .on_edit(|s: &mut State| &mut s.profile.name)
            .on_submit(State::save_profile);
        let email = locked_field(t, "email", t!("common.email"), &self.account.email).w(self.control_width());
        let help = t!("settings.photo-help");
        let image = image_field(t, &form.photo, preview, Picture::Photo, t!("settings.upload-photo"));
        let narrow = self.narrow();
        let rows = [
            setting(t, t!("settings.profile-photo"), help, image, narrow),
            setting(t, t!("common.email"), t!("settings.email-help"), email, narrow),
            setting(t, t!("settings.full-name"), t!("settings.full-name-help"), name, narrow),
        ];
        col()
            .child(section(t, t!("settings.account"), true))
            .child(card(t, rows))
            .child(actions().child(self.submit(t!("settings.save-changes"), State::save_profile)))
    }

    fn image<'b>(&'b self, field: &'b ImageField) -> Option<&'b rune::Image> {
        match &field.change {
            ImageChange::Keep => field.stored.as_deref().and_then(|path| self.s.images.get(path)),
            ImageChange::Remove => None,
            ImageChange::Upload(_, image) => Some(image),
        }
    }

    /// The button that saves a form; it waits while the server answers.
    pub fn submit(&self, name: &str, save: fn(&mut State, &mut Tx)) -> El {
        let button = button(self.t, name, Tone::Primary, !self.s.busy).key("save");
        if self.s.busy { button } else { button.on_press(save) }
    }

    fn host(&self) -> &str {
        self.s.instance.as_ref().map_or("", |instance| instance.host.as_str())
    }

    fn workspaces(&self) -> El {
        let t = self.t;
        if self.account.workspaces.is_empty() {
            let create = button(t, t!("settings.create-workspace"), Tone::Primary, true).mt(12.0);
            return col()
                .items_center()
                .gap(4.0)
                .py(48.0)
                .px(24.0)
                .radius(10.0)
                .border(HAIRLINE, t.border_solid)
                .border_dash(3.0, 3.0)
                .child(label(t!("settings.no-workspace"), UI_MEDIUM, t.text))
                .child(label(t!("settings.no-workspace-help"), UI, t.text_secondary))
                .child(link(create, Route::NewWorkspace));
        }
        card(t, self.account.workspaces.iter().map(|workspace| self.workspace_row(workspace)))
    }

    /// Admins open the settings of the workspace from its row; members only read it.
    fn workspace_row(&self, workspace: &Workspace) -> El {
        let t = self.t;
        let is_current = self.account.current_workspace.as_ref() == Some(&workspace.id);
        let mut name = row().center_y().gap(6.0);
        if is_current {
            name = name.child(el().size(6.0, 6.0).radius(3.0).fill(t.accent).help(t!("settings.current-workspace")));
        }
        let address = format!("{}{}", self.host(), workspace.url_key);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(name.child(label(workspace.name.clone(), UI_MEDIUM, t.text).truncate()))
            .child(label(address, UI, t.text_secondary).truncate());
        let members = tn!("settings.members-count", usize::try_from(workspace.members).unwrap_or(usize::MAX));
        let role = crate::members::role_name(workspace.role);
        let mut line = row()
            .key(format!("workspace-{}", workspace.id))
            .w_full()
            .min_h(60.0)
            .py(12.0)
            .px(16.0)
            .gap(12.0)
            .center_y()
            .child(workspace_logo(&self.s.images, workspace, LogoSize::Settings))
            .child(words);
        if !self.narrow() {
            line = line.child(label(members.clone(), MINI, t.text_secondary));
        }
        line = line.child(pill(t, role));
        if !workspace.is_admin() {
            return line;
        }
        let spoken = if is_current {
            t!("settings.workspace-row-current", name = workspace.name, members = members, role = role)
        } else {
            t!("settings.workspace-row", name = workspace.name, members = members, role = role)
        };
        let line = line.child(chevron(t)).hover_fill(t.sub.alpha(0.6)).focus_ring(1.0, -1.0, t.accent).label(spoken);
        link(line, Route::Workspace(workspace.id.clone()))
    }

    fn workspace_form(&mut self) -> El {
        let (t, form, narrow) = (self.t, &self.s.workspace, self.narrow());
        let width = self.control_width();
        let editing = self.s.edited_workspace();
        let preview = logo(&form.name.text, &form.color, self.image(&form.logo), LogoSize::Settings);
        let name = field(t, "workspace-name", t!("common.name"), &form.name)
            .w(width)
            .max_len(64)
            .required(true)
            .autofill(Autofill::Organization)
            .description(t!("settings.workspace-name-help"))
            .on_edit(|s: &mut State| &mut s.workspace.name)
            .on_input_change(|s: &mut State, _: &mut Tx| s.workspace.name_changed())
            .on_submit(State::save_workspace);
        let url = text_input(&form.url_key, UI)
            .single_line()
            .key("workspace-url")
            .label(t!("settings.url"))
            .grow(1.0)
            .min_w(0.0)
            .h(32.0)
            .pr(10.0)
            .align_y(rune::Align::Center)
            .color(t.text)
            .caret_color(t.text)
            .no_focus_ring()
            .max_len(32)
            .autofill(Autofill::Off)
            .description(t!("settings.url-help"))
            .on_edit(|s: &mut State| &mut s.workspace.url_key)
            .on_input_change(|s: &mut State, _: &mut Tx| s.workspace.url_changed())
            .on_submit(State::save_workspace);
        let url = row()
            .w(width)
            .h(32.0)
            .center_y()
            .radius(radius::CONTROL)
            .fill(t.base)
            .border(HAIRLINE, t.border_solid)
            .hover_border(t.border_solid_hover)
            .focus_within_ring(1.0, -1.0, t.accent)
            .child(label(self.host(), UI, t.text_tertiary).pl(12.0).pr(2.0))
            .child(url);
        let domains_help = t!("settings.domains-help");
        let domains = field(t, "workspace-domains", t!("settings.email-domains"), &form.domains)
            .w(width)
            .autofill(Autofill::Off)
            .placeholder("example.com", t.text_tertiary)
            .description(domains_help)
            .on_edit(|s: &mut State| &mut s.workspace.domains)
            .on_submit(State::save_workspace);
        let logo_help = t!("settings.logo-help");
        let image = image_field(t, &form.logo, preview, Picture::Logo, t!("settings.upload-logo"));
        let rows = [
            setting(t, t!("settings.logo"), logo_help, image, narrow),
            setting(t, t!("common.name"), t!("settings.workspace-name-help"), name, narrow),
            setting(t, t!("settings.url"), t!("settings.url-help"), url, narrow),
            setting(t, t!("settings.color"), t!("settings.color-help"), swatches(t, &form.color), narrow),
            setting(t, t!("settings.email-domains"), domains_help, domains, narrow),
        ];
        let cancel = link(button(t, t!("common.cancel"), Tone::Ghost, true), Route::Workspaces);
        let save = if editing.is_some() { t!("settings.save-changes") } else { t!("settings.create-workspace") };
        let page = col()
            .child(section(t, t!("settings.general"), true))
            .child(card(t, rows))
            .child(actions().child(cancel).child(self.submit(save, State::save_workspace)))
            .children(self.exports());
        // Only an owner deletes it.
        let Some(workspace) = editing.filter(|w| w.is_owner()) else { return page };
        let mut words = name_and_help(t, t!("settings.delete-workspace"), t!("settings.delete-workspace-help"));
        if let Some(message) = &form.not_deleted {
            words = words.child(label(message.clone(), UI, t.danger_text).wrap().role("alert"));
        }
        let delete = button(t, t!("settings.delete-workspace-ellipsis"), Tone::Danger, !self.s.busy)
            .key("delete")
            .has_popup(HasPopup::Dialog);
        let delete = if self.s.busy { delete } else { delete.on_press(State::ask_to_delete) };
        if form.deleting {
            let dialog = self.delete_dialog(workspace);
            self.layer.push(dialog);
        }
        page.child(section(t, t!("settings.danger-zone"), false)).child(card(t, [setting_with(words, delete, narrow)]))
    }

    /// Deleting asks for the name of the workspace.
    fn delete_dialog(&self, workspace: &Workspace) -> El {
        let (t, name) = (self.t, &workspace.name);
        let confirm = field(t, "confirm", t!("settings.workspace-name"), &self.s.workspace.confirm)
            .w_full()
            .required(true)
            .autofill(Autofill::Off)
            .autofocus()
            .on_edit(|s: &mut State| &mut s.workspace.confirm)
            .on_submit(State::delete_workspace);
        let cancel =
            button(t, t!("common.cancel"), Tone::Ghost, true).on_press(|s: &mut State| s.workspace.deleting = false);
        let delete = button(t, t!("settings.delete-workspace"), Tone::Danger, true)
            .key("confirm-delete")
            .on_press(State::delete_workspace);
        let panel = col()
            .w(440.0_f32.min(self.window.0 - 32.0))
            .padding(20.0)
            .radius(radius::DIALOG)
            .fill(t.raised)
            .border(HAIRLINE, t.border_solid)
            .role("dialog")
            .label(t!("settings.delete-name", name = name))
            .modal(true, |s: &mut State| s.workspace.deleting = false)
            .focus_return("delete")
            .child(
                label(t!("settings.delete-name", name = name), crate::theme::SECTION, t.title)
                    .role("heading")
                    .level(2)
                    .mb(8.0),
            )
            .child(label(t!("settings.type-to-confirm", name = name), UI, t.text_secondary).wrap().mb(16.0))
            .child(confirm)
            .child(actions().mt(16.0).child(cancel).child(delete));
        el().key("delete-dialog")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .size(self.window.0, self.window.1)
            .center()
            .fill(t.overlay)
            .child(t.raise_high(panel))
    }

    pub fn storage(&mut self) -> El {
        let (t, form, narrow) = (self.t, &self.s.storage, self.narrow());
        let Some(storage) = &form.loaded else {
            return col().child(label(t!("settings.testing-storage"), UI, t.text_secondary).role("status"));
        };
        let (dot, status, detail) = match &storage.error {
            None => (t.success, t!("settings.connected"), storage.description.clone()),
            Some(error) => (t.danger, t!("settings.not-reachable"), format!("{} · {error}", storage.description)),
        };
        let status = col()
            .gap(2.0)
            .child(
                row()
                    .center_y()
                    .gap(8.0)
                    .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
                    .child(label(status, UI_MEDIUM, t.text)),
            )
            .child(label(detail, UI, t.text_secondary).wrap());
        let files = tn!("settings.files-count", usize::try_from(storage.files).unwrap_or(usize::MAX));
        let files = label(if narrow { String::new() } else { files }, MINI, t.text_secondary);

        let options =
            [SelectOption::new("fs", t!("settings.local-disk")), SelectOption::new("s3", t!("settings.s3-compatible"))];
        let locked = form.set_by("backend");
        let select = self
            .select("backend", t!("settings.backend-name"), &options, &form.backend, locked.is_some())
            .on_choose(|s: &mut State, id, _: &mut Tx| id.clone_into(&mut s.storage.backend))
            .build(&t.kit, self.layer);
        let select = select_look(t, select);
        let mut words = name_and_help(t, t!("settings.backend-name"), t!("settings.backend-help"));
        if let Some(variable) = locked {
            words = words.child(set_by(t, variable));
        }
        let (heading, rows) = if form.backend == "s3" {
            let mut rows: Vec<El> = (1..=4).filter_map(|at| self.storage_field(at)).collect();
            rows.push(self.storage_secret());
            rows.push(self.storage_downloads());
            (t!("settings.s3-bucket"), rows)
        } else {
            (t!("settings.local-disk"), self.storage_field(0).into_iter().collect())
        };
        col()
            .child(card(t, [setting_with(status, files, false)]))
            .child(section(t, t!("settings.backend"), false))
            .child(card(t, [setting_with(words, select, narrow)]))
            .child(section(t, heading, false))
            .child(card(t, rows))
            .child(section(t, t!("settings.attachments"), false))
            .child(card(t, self.storage_field(5)))
            .child(actions().child(self.submit(t!("settings.test-and-save"), State::save_storage)))
    }

    fn storage_field(&self, at: usize) -> Option<El> {
        let (t, form) = (self.t, &self.s.storage);
        let key = STORAGE_FIELDS.get(at)?;
        let value = form.fields.get(at)?;
        let (name, help) = match *key {
            "fs_path" => (t!("settings.folder"), t!("settings.folder-help")),
            "s3_endpoint" => (t!("settings.endpoint"), t!("settings.endpoint-help")),
            "s3_region" => (t!("settings.region"), t!("settings.region-help")),
            "s3_bucket" => (t!("settings.bucket"), t!("settings.bucket-help")),
            "attachment_max_mb" => (t!("settings.size-limit"), t!("settings.size-limit-help")),
            _ => (t!("settings.access-key-id"), ""),
        };
        if let Some(variable) = form.set_by(key) {
            let field = locked_field(t, key, name, &value.text).w(self.control_width());
            return Some(setting_with(name_and_help(t, name, "").child(set_by(t, variable)), field, self.narrow()));
        }
        let field = field(t, key, name, value)
            .w(self.control_width())
            .autofill(Autofill::Off)
            .description(help)
            .on_edit_opt(move |s: &mut State| s.storage.fields.get_mut(at))
            .on_submit(State::save_storage);
        Some(setting(t, name, help, field, self.narrow()))
    }

    /// Through Bento, or straight from the bucket by a link signed for a few minutes.
    fn storage_downloads(&mut self) -> El {
        let (t, form) = (self.t, &self.s.storage);
        let key = "s3_direct_downloads";
        let (name, help) = (t!("settings.downloads"), t!("settings.downloads-help"));
        let options = [
            SelectOption::new("off", t!("settings.through-bento")),
            SelectOption::new("on", t!("settings.from-bucket")),
        ];
        let locked = form.set_by(key);
        let select = self
            .select(key, name, &options, &form.direct_downloads, locked.is_some())
            .on_choose(|s: &mut State, id, _: &mut Tx| id.clone_into(&mut s.storage.direct_downloads))
            .build(&t.kit, self.layer);
        let mut words = name_and_help(t, name, help);
        if let Some(variable) = locked {
            words = words.child(set_by(t, variable));
        }
        setting_with(words, select_look(t, select), self.narrow())
    }

    /// The secret never comes back from the server: dots say that there is one.
    fn storage_secret(&self) -> El {
        let (t, form) = (self.t, &self.s.storage);
        let (key, name) = ("s3_secret_access_key", t!("settings.secret-access-key"));
        let is_set = form.loaded.as_ref().and_then(|storage| storage.setting(key)).is_some_and(|s| s.is_set);
        let dots = if is_set { "••••••••••••" } else { "" };
        if let Some(variable) = form.set_by(key) {
            let field = locked_field(t, key, name, dots).w(self.control_width());
            return setting_with(name_and_help(t, name, "").child(set_by(t, variable)), field, self.narrow());
        }
        let help = t!("settings.secret-help");
        let field = secret_field(t, key, name, &form.secret)
            .w(self.control_width())
            .placeholder(dots, t.text_tertiary)
            .autofill(Autofill::Off)
            .description(help)
            .on_secret_edit(|s: &mut State| &mut s.storage.secret)
            .on_submit(State::save_storage);
        setting(t, name, help, field, self.narrow())
    }
}

impl Page<'_> {
    /// How the server sends email: the links to reset a password.
    pub fn email(&mut self) -> El {
        let (t, form, narrow) = (self.t, &self.s.email, self.narrow());
        let Some(email) = &form.loaded else {
            return col().child(label(t!("settings.testing-email"), UI, t.text_secondary).role("status"));
        };
        let (dot, status, detail) = match (&email.error, email.configured) {
            (Some(error), _) => (t.danger, t!("settings.not-reachable"), error.clone()),
            (None, true) => (t.success, t!("settings.connected"), t!("settings.email-connected-help").to_owned()),
            (None, false) => (t.text_tertiary, t!("settings.off"), t!("settings.email-off-help").to_owned()),
        };
        let status = col()
            .gap(2.0)
            .child(
                row()
                    .center_y()
                    .gap(8.0)
                    .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
                    .child(label(status, UI_MEDIUM, t.text)),
            )
            .child(label(detail, UI, t.text_secondary).wrap());

        let options = [
            SelectOption::new("starttls", "STARTTLS"),
            SelectOption::new("tls", "TLS"),
            SelectOption::new("none", t!("common.none")),
        ];
        let (key, name) = ("smtp_security", t!("settings.security"));
        let locked = form.set_by(key);
        let select = self
            .select(key, name, &options, &form.security, locked.is_some())
            .on_choose(|s: &mut State, id, _: &mut Tx| id.clone_into(&mut s.email.security))
            .build(&t.kit, self.layer);
        let mut words = name_and_help(t, name, t!("settings.security-help"));
        if let Some(variable) = locked {
            words = words.child(set_by(t, variable));
        }
        let security = setting_with(words, select_look(t, select), narrow);
        let server: Vec<El> = [0, 1].into_iter().filter_map(|at| self.email_field(at)).chain([security]).collect();
        let mut account: Vec<El> = self.email_field(2).into_iter().collect();
        account.push(self.email_password());
        col()
            .child(card(t, [setting_with(status, el(), false)]))
            .child(section(t, t!("settings.smtp-server"), false))
            .child(card(t, server))
            .child(section(t, t!("settings.account"), false))
            .child(card(t, account))
            .child(section(t, t!("settings.sender"), false))
            .child(card(t, self.email_field(3)))
            .child(actions().child(self.submit(t!("settings.test-and-save"), State::save_email)))
    }

    fn email_field(&self, at: usize) -> Option<El> {
        let (t, form) = (self.t, &self.s.email);
        let key = EMAIL_FIELDS.get(at)?;
        let value = form.fields.get(at)?;
        let (name, help) = match *key {
            "smtp_host" => (t!("settings.host"), t!("settings.host-help")),
            "smtp_port" => (t!("settings.port"), t!("settings.port-help")),
            "smtp_username" => (t!("settings.username"), t!("settings.username-help")),
            _ => (t!("settings.from"), t!("settings.from-help")),
        };
        if let Some(variable) = form.set_by(key) {
            let field = locked_field(t, key, name, &value.text).w(self.control_width());
            return Some(setting_with(name_and_help(t, name, "").child(set_by(t, variable)), field, self.narrow()));
        }
        let field = field(t, key, name, value)
            .w(self.control_width())
            .autofill(Autofill::Off)
            .description(help)
            .on_edit_opt(move |s: &mut State| s.email.fields.get_mut(at))
            .on_submit(State::save_email);
        Some(setting(t, name, help, field, self.narrow()))
    }

    /// The password never comes back from the server: dots say that there is one.
    fn email_password(&self) -> El {
        let (t, form) = (self.t, &self.s.email);
        let (key, name) = ("smtp_password", t!("common.password"));
        let is_set = form.loaded.as_ref().and_then(|email| email.setting(key)).is_some_and(|s| s.is_set);
        let dots = if is_set { "••••••••••••" } else { "" };
        if let Some(variable) = form.set_by(key) {
            let field = locked_field(t, key, name, dots).w(self.control_width());
            return setting_with(name_and_help(t, name, "").child(set_by(t, variable)), field, self.narrow());
        }
        let help = t!("settings.secret-help");
        let field = secret_field(t, key, name, &form.password)
            .w(self.control_width())
            .placeholder(dots, t.text_tertiary)
            .autofill(Autofill::Off)
            .description(help)
            .on_secret_edit(|s: &mut State| &mut s.email.password)
            .on_submit(State::save_email);
        setting(t, name, help, field, self.narrow())
    }
}

pub fn actions() -> El {
    row().justify_end().gap(8.0).mt(12.0)
}

fn set_by(t: &Theme, variable: &str) -> El {
    row()
        .flex_wrap()
        .child(label(t!("settings.set-by-start"), UI, t.text_secondary))
        .child(label(variable, CODE, t.text_secondary))
        .child(label(t!("settings.set-by-end"), UI, t.text_secondary))
}

/// The image, the button that picks another one, and the one that takes it away.
fn image_field(t: &Theme, field: &ImageField, preview: El, picture: Picture, name: &str) -> El {
    let upload = small_button(t, t!("settings.upload"), Tone::Secondary)
        .key("upload")
        .label(name)
        .on_press(move |s: &mut State, tx: &mut Tx| s.pick_image(picture, tx));
    let line = row().center_y().gap(8.0).child(preview).child(upload);
    if !field.has_image() {
        return line;
    }
    let remove = small_button(t, t!("common.remove"), Tone::Ghost).key("remove");
    line.child(remove.on_press(move |s: &mut State| s.remove_image(picture)))
}

fn swatches(t: &Theme, current: &str) -> El {
    let group = row().gap(2.0).role("radiogroup").label(t!("settings.color")).focus_group().focus_follows();
    rules::COLORS.iter().fold(group, |group, &name| {
        let chosen = name == current;
        let color = vivid(name);
        let dot = el().size(20.0, 20.0).radius(10.0).fill(color);
        let choice = el()
            .key(format!("color-{name}"))
            .size(24.0, 24.0)
            .center()
            .radius(12.0)
            .role("radio")
            .label(name)
            .help(name)
            .checked(chosen)
            .focus_ring(1.0, 3.0, t.accent)
            .on_press(move |s: &mut State| name.clone_into(&mut s.workspace.color));
        group.child(choice.child(if chosen { dot.outline(1.5, 2.0, color) } else { dot }))
    })
}

fn choice_id(choice: EmailNotifications) -> &'static str {
    match choice {
        EmailNotifications::All => "all",
        EmailNotifications::Hourly => "hourly",
        EmailNotifications::Daily => "daily",
        EmailNotifications::None => "none",
    }
}

fn choice_label(choice: EmailNotifications) -> &'static str {
    match choice {
        EmailNotifications::All => t!("settings.each-notification"),
        EmailNotifications::Hourly => t!("settings.hourly-digest"),
        EmailNotifications::Daily => t!("settings.daily-digest"),
        EmailNotifications::None => t!("common.none"),
    }
}
