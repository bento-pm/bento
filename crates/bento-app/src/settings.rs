//! The settings screens.

use bento_api::{Account, EmailNotifications, Workspace, rules};
use rune::{Autofill, El, HasPopup, ScrollSpec, Tx, col, el, icon, row, spacer, text_input};
use rune_kit::{ControlSize, Select, SelectAppearance, SelectOption, Switch};

use crate::forms::{EMAIL_FIELDS, ImageChange, ImageField, Picture, STORAGE_FIELDS};
use crate::icons;
use crate::preference::ThemeChoice;
use crate::route::Route;
use crate::state::State;
use crate::theme::{CODE, HAIRLINE, MINI, NARROW, TITLE, Theme, UI, UI_MEDIUM, radius, vivid};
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
            Route::Storage => self.storage(),
            Route::Email => self.email(),
            Route::SignIn => self.providers(),
            Route::ApiKeys => self.api_keys(),
            Route::ConnectedApps => self.connected_apps(),
            Route::Webhooks => self.webhooks(),
            Route::Ai => self.ai_settings(),
            Route::Agents => self.agents(),
            Route::RecurringTasks(_) => self.recurring_tasks(),
            Route::NotFound => col().child(label("There is nothing at this address.", UI, self.t.text_secondary)),
            _ => self.preferences(),
        };
        let (t, route) = (self.t, &self.s.route);
        let heading = label(route.title(), TITLE, t.title).role("heading").level(1);
        let mut head = row().center_y().gap(16.0).mb(32.0).child(heading).child(spacer());
        let create = match route {
            Route::Workspaces => Some(("Create workspace", Route::NewWorkspace)),
            Route::Teams => Some(("Create team", Route::NewTeam)),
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
                .child(icon(&icons::PLUS, 16.0).color(t.accent_text))
                .child(label(name, UI_MEDIUM, t.accent_text))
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
            Route::NewWorkspace | Route::Workspace(_) => Some(("Workspaces", Route::Workspaces)),
            Route::NewTeam | Route::Team(_) => Some(("Teams", Route::Teams)),
            Route::RecurringTasks(id) => Some(("Team", Route::Team(id.clone()))),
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
            .label("Back to app")
            .child(icon(&icons::BACK, 16.0).color(t.text_secondary).group_color(t.text))
            .child(label("Back to app", UI, t.text_secondary).group_color(t.text));
        let in_workspaces = matches!(route, Route::Workspaces | Route::NewWorkspace);
        let mut sidebar = col()
            .child(link(back, Route::Issues))
            .child(nav_section(t, "Account"))
            .child(item(&icons::PROFILE, "Profile", Route::Profile, *route == Route::Profile))
            .child(item(&icons::PREFERENCES, "Preferences", Route::Preferences, *route == Route::Preferences))
            .child(item(&icons::WORKSPACES, "Workspaces", Route::Workspaces, in_workspaces));
        if let Some(current) = self.account.current().filter(|w| w.is_admin()) {
            let to = Route::Workspace(current.id.clone());
            let active = matches!(route, Route::Workspace(_));
            sidebar =
                sidebar.child(nav_section(t, "Administration")).child(item(&icons::WORKSPACE, "Workspace", to, active));
        }
        if self.account.current().is_some() {
            let active = matches!(route, Route::Teams | Route::NewTeam | Route::Team(_) | Route::RecurringTasks(_));
            let labels = item(&icons::LABEL, "Labels", Route::Labels, *route == Route::Labels);
            sidebar = sidebar
                .child(nav_section(t, "Workspace"))
                .child(item(&icons::TEAMS, "Teams", Route::Teams, active))
                .child(labels);
        }
        if self.account.current().is_some_and(|w| !w.is_guest()) {
            let active = *route == Route::Members;
            sidebar = sidebar.child(item(&icons::PROFILE, "Members", Route::Members, active));
        }
        if self.account.current().is_some() {
            sidebar = sidebar.child(item(&icons::API, "API keys", Route::ApiKeys, *route == Route::ApiKeys));
            let active = *route == Route::ConnectedApps;
            sidebar = sidebar.child(item(&icons::LINK, "Connected apps", Route::ConnectedApps, active));
        }
        if self.account.current().is_some_and(Workspace::is_admin) {
            sidebar = sidebar.child(item(&icons::WEBHOOK, "Webhooks", Route::Webhooks, *route == Route::Webhooks));
            sidebar = sidebar.child(item(&icons::AGENT, "AI", Route::Ai, *route == Route::Ai));
        }
        if self.account.current().is_some_and(Workspace::makes_agents) {
            sidebar = sidebar.child(item(&icons::AGENT, "Agents", Route::Agents, *route == Route::Agents));
        }
        if self.account.is_admin {
            let active = *route == Route::Storage;
            sidebar = sidebar.child(nav_section(t, "Instance")).child(item(
                &icons::STORAGE,
                "Storage",
                Route::Storage,
                active,
            ));
            sidebar = sidebar.child(item(&icons::EMAIL, "Email", Route::Email, *route == Route::Email));
            sidebar = sidebar.child(item(&icons::SIGN_IN, "Sign-in", Route::SignIn, *route == Route::SignIn));
        }
        sidebar
    }

    fn preferences(&mut self) -> El {
        let options = ThemeChoice::ALL.map(|theme| SelectOption::new(theme.id(), theme.label()));
        let select = self
            .select("theme", "Interface theme", &options, self.s.theme.id(), false)
            .on_choose(|s: &mut State, id, tx| s.set_theme(ThemeChoice::parse(id), tx))
            .build(&self.t.kit, self.layer);
        let select = select_look(self.t, select);
        let help = "System follows your operating system.";
        let row = setting(self.t, "Interface theme", help, select, self.narrow());
        let help = "Single keys such as C, G or ? act anywhere. ⌘K or Ctrl+K opens the command palette either way.";
        let keys = Switch::new(self.s.single_keys)
            .key("single-keys")
            .label("Keyboard shortcuts")
            .hide_label()
            .on_toggle(|s: &mut State| s.set_single_keys(!s.single_keys))
            .build(&self.t.kit)
            .min_h(24.0)
            .description(help);
        let keys = setting(self.t, "Keyboard shortcuts", help, keys, self.narrow());
        let email = self.email_notifications();
        col()
            .child(section(self.t, "Interface", true))
            .child(card(self.t, [row, keys]))
            .child(section(self.t, "Notifications", false))
            .child(card(self.t, [email]))
    }

    fn email_notifications(&mut self) -> El {
        let name = "Email notifications";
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
        let help = "What lands in your inbox and stays unread, when this server sends email. Each email can stop them.";
        setting(self.t, name, help, select_look(self.t, select), self.narrow())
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
        let name = field(t, "name", "Full name", &form.name)
            .w(self.control_width())
            .max_len(64)
            .required(true)
            .autofill(Autofill::Name)
            .description("Shown on issues, comments and mentions.")
            .on_edit(|s: &mut State| &mut s.profile.name)
            .on_submit(State::save_profile);
        let email = locked_field(t, "email", "Email", &self.account.email).w(self.control_width());
        let help = "PNG, JPEG, WebP or GIF, 512 KB max.";
        let image = image_field(t, &form.photo, preview, Picture::Photo, "Upload a profile photo");
        let narrow = self.narrow();
        let rows = [
            setting(t, "Profile photo", help, image, narrow),
            setting(t, "Email", "Used to log in. Ask an admin to change it.", email, narrow),
            setting(t, "Full name", "Shown on issues, comments and mentions.", name, narrow),
        ];
        col()
            .child(section(t, "Account", true))
            .child(card(t, rows))
            .child(actions().child(self.submit("Save changes", State::save_profile)))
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
            let create = button(t, "Create workspace", Tone::Primary, true).mt(12.0);
            return col()
                .items_center()
                .gap(4.0)
                .py(48.0)
                .px(24.0)
                .radius(10.0)
                .border(HAIRLINE, t.border_solid)
                .border_dash(3.0, 3.0)
                .child(label("You are not in any workspace yet", UI_MEDIUM, t.text))
                .child(label("Create one to start tracking issues with your team.", UI, t.text_secondary))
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
            name = name.child(el().size(6.0, 6.0).radius(3.0).fill(t.accent).help("Current workspace"));
        }
        let address = format!("{}{}", self.host(), workspace.url_key);
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(name.child(label(workspace.name.clone(), UI_MEDIUM, t.text).truncate()))
            .child(label(address, UI, t.text_secondary).truncate());
        let members = match workspace.members {
            1 => "1 member".to_owned(),
            n => format!("{n} members"),
        };
        let role = workspace.role.name();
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
        let current = if is_current { ", current workspace" } else { "" };
        let line = line
            .child(chevron(t))
            .hover_fill(t.sub.alpha(0.6))
            .focus_ring(1.0, -1.0, t.accent)
            .label(format!("{}{current}, {members}, {role}", workspace.name));
        link(line, Route::Workspace(workspace.id.clone()))
    }

    fn workspace_form(&mut self) -> El {
        let (t, form, narrow) = (self.t, &self.s.workspace, self.narrow());
        let width = self.control_width();
        let editing = self.s.edited_workspace();
        let preview = logo(&form.name.text, &form.color, self.image(&form.logo), LogoSize::Settings);
        let name = field(t, "workspace-name", "Name", &form.name)
            .w(width)
            .max_len(64)
            .required(true)
            .autofill(Autofill::Organization)
            .description("Shown in the sidebar and the workspace menu.")
            .on_edit(|s: &mut State| &mut s.workspace.name)
            .on_input_change(|s: &mut State, _: &mut Tx| s.workspace.name_changed())
            .on_submit(State::save_workspace);
        let url = text_input(&form.url_key, UI)
            .single_line()
            .key("workspace-url")
            .label("URL")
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
            .description("Lowercase letters, digits and dashes. Used in links.")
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
        let domains_help =
            "Who signs up with an email at one of these domains joins as a member. Split them by commas.";
        let domains = field(t, "workspace-domains", "Email domains", &form.domains)
            .w(width)
            .autofill(Autofill::Off)
            .placeholder("example.com", t.text_tertiary)
            .description(domains_help)
            .on_edit(|s: &mut State| &mut s.workspace.domains)
            .on_submit(State::save_workspace);
        let logo_help = "PNG, JPEG, WebP or GIF, 512 KB max. Without one, the initials show on the color below.";
        let image = image_field(t, &form.logo, preview, Picture::Logo, "Upload a logo");
        let rows = [
            setting(t, "Logo", logo_help, image, narrow),
            setting(t, "Name", "Shown in the sidebar and the workspace menu.", name, narrow),
            setting(t, "URL", "Lowercase letters, digits and dashes. Used in links.", url, narrow),
            setting(t, "Color", "Behind the initials when there is no logo.", swatches(t, &form.color), narrow),
            setting(t, "Email domains", domains_help, domains, narrow),
        ];
        let cancel = link(button(t, "Cancel", Tone::Ghost, true), Route::Workspaces);
        let save = if editing.is_some() { "Save changes" } else { "Create workspace" };
        let page = col()
            .child(section(t, "General", true))
            .child(card(t, rows))
            .child(actions().child(cancel).child(self.submit(save, State::save_workspace)))
            .children(self.exports());
        // Only an owner deletes it.
        let Some(workspace) = editing.filter(|w| w.is_owner()) else { return page };
        let mut words = name_and_help(
            t,
            "Delete workspace",
            "Removes the workspace and every membership in it. This cannot be undone.",
        );
        if let Some(message) = &form.not_deleted {
            words = words.child(label(message.clone(), UI, t.danger_text).wrap().role("alert"));
        }
        let delete =
            button(t, "Delete workspace…", Tone::Danger, !self.s.busy).key("delete").has_popup(HasPopup::Dialog);
        let delete = if self.s.busy { delete } else { delete.on_press(State::ask_to_delete) };
        if form.deleting {
            let dialog = self.delete_dialog(workspace);
            self.layer.push(dialog);
        }
        page.child(section(t, "Danger zone", false)).child(card(t, [setting_with(words, delete, narrow)]))
    }

    /// Deleting asks for the name of the workspace.
    fn delete_dialog(&self, workspace: &Workspace) -> El {
        let (t, name) = (self.t, &workspace.name);
        let confirm = field(t, "confirm", "Workspace name", &self.s.workspace.confirm)
            .w_full()
            .required(true)
            .autofill(Autofill::Off)
            .autofocus()
            .on_edit(|s: &mut State| &mut s.workspace.confirm)
            .on_submit(State::delete_workspace);
        let cancel = button(t, "Cancel", Tone::Ghost, true).on_press(|s: &mut State| s.workspace.deleting = false);
        let delete =
            button(t, "Delete workspace", Tone::Danger, true).key("confirm-delete").on_press(State::delete_workspace);
        let panel = col()
            .w(440.0_f32.min(self.window.0 - 32.0))
            .padding(20.0)
            .radius(radius::DIALOG)
            .fill(t.raised)
            .border(HAIRLINE, t.border_solid)
            .role("dialog")
            .label(format!("Delete {name}?"))
            .modal(true, |s: &mut State| s.workspace.deleting = false)
            .focus_return("delete")
            .child(label(format!("Delete {name}?"), crate::theme::SECTION, t.title).role("heading").level(2).mb(8.0))
            .child(
                label(format!("Type {name} to confirm. Everyone loses access to it."), UI, t.text_secondary)
                    .wrap()
                    .mb(16.0),
            )
            .child(confirm)
            .child(actions().mt(16.0).child(cancel).child(delete));
        el().key("delete-dialog")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .size(self.window.0, self.window.1)
            .center()
            .fill(t.overlay)
            .child(t.raise_high(panel))
    }

    fn storage(&mut self) -> El {
        let (t, form, narrow) = (self.t, &self.s.storage, self.narrow());
        let Some(storage) = &form.loaded else {
            return col().child(label("Testing the storage…", UI, t.text_secondary).role("status"));
        };
        let (dot, status, detail) = match &storage.error {
            None => (t.success, "Connected", storage.description.clone()),
            Some(error) => (t.danger, "Not reachable", format!("{} · {error}", storage.description)),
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
        let files = match storage.files {
            1 => "1 file".to_owned(),
            n => format!("{n} files"),
        };
        let files = label(if narrow { String::new() } else { files }, MINI, t.text_secondary);

        let options = [SelectOption::new("fs", "Local disk"), SelectOption::new("s3", "S3-compatible")];
        let locked = form.set_by("backend");
        let select = self
            .select("backend", "Where uploads are kept", &options, &form.backend, locked.is_some())
            .on_choose(|s: &mut State, id, _: &mut Tx| id.clone_into(&mut s.storage.backend))
            .build(&t.kit, self.layer);
        let select = select_look(t, select);
        let mut words = name_and_help(
            t,
            "Where uploads are kept",
            "Profile photos, workspace logos and attachments. Switching copies existing files.",
        );
        if let Some(variable) = locked {
            words = words.child(set_by(t, variable));
        }
        let (heading, rows) = if form.backend == "s3" {
            let mut rows: Vec<El> = (1..=4).filter_map(|at| self.storage_field(at)).collect();
            rows.push(self.storage_secret());
            rows.push(self.storage_downloads());
            ("S3-compatible bucket", rows)
        } else {
            ("Local disk", self.storage_field(0).into_iter().collect())
        };
        col()
            .child(card(t, [setting_with(status, files, false)]))
            .child(section(t, "Backend", false))
            .child(card(t, [setting_with(words, select, narrow)]))
            .child(section(t, heading, false))
            .child(card(t, rows))
            .child(section(t, "Attachments", false))
            .child(card(t, self.storage_field(5)))
            .child(actions().child(self.submit("Test and save", State::save_storage)))
    }

    fn storage_field(&self, at: usize) -> Option<El> {
        let (t, form) = (self.t, &self.s.storage);
        let key = STORAGE_FIELDS.get(at)?;
        let value = form.fields.get(at)?;
        let (name, help) = match *key {
            "fs_path" => ("Folder", "Relative to where Bento runs. In Docker, keep it on a volume."),
            "s3_endpoint" => ("Endpoint", "Leave empty for AWS. Silo, MinIO, Garage, R2: their URL."),
            "s3_region" => ("Region", "us-east-1 suits most S3-compatible services."),
            "s3_bucket" => ("Bucket", "Must exist already."),
            "attachment_max_mb" => ("Size limit, in MB", "The biggest file someone may attach, from 1 to 1024."),
            _ => ("Access key ID", ""),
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
        let (name, help) =
            ("Attachment downloads", "Straight from the bucket: people's browsers must reach its endpoint.");
        let options = [SelectOption::new("off", "Through Bento"), SelectOption::new("on", "Straight from the bucket")];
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
        let (key, name) = ("s3_secret_access_key", "Secret access key");
        let is_set = form.loaded.as_ref().and_then(|storage| storage.setting(key)).is_some_and(|s| s.is_set);
        let dots = if is_set { "••••••••••••" } else { "" };
        if let Some(variable) = form.set_by(key) {
            let field = locked_field(t, key, name, dots).w(self.control_width());
            return setting_with(name_and_help(t, name, "").child(set_by(t, variable)), field, self.narrow());
        }
        let help = "Stored in the database. Leave empty to keep the current one.";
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
    fn email(&mut self) -> El {
        let (t, form, narrow) = (self.t, &self.s.email, self.narrow());
        let Some(email) = &form.loaded else {
            return col().child(label("Testing the email server…", UI, t.text_secondary).role("status"));
        };
        let (dot, status, detail) = match (&email.error, email.configured) {
            (Some(error), _) => (t.danger, "Not reachable", error.clone()),
            (None, true) => {
                (t.success, "Connected", "People who forget their password get a link to reset it.".to_owned())
            }
            (None, false) => (
                t.text_tertiary,
                "Off",
                "Without email, an instance admin resets a password on the server: bento reset-password <email>."
                    .to_owned(),
            ),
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
            SelectOption::new("none", "None"),
        ];
        let (key, name) = ("smtp_security", "Security");
        let locked = form.set_by(key);
        let select = self
            .select(key, name, &options, &form.security, locked.is_some())
            .on_choose(|s: &mut State, id, _: &mut Tx| id.clone_into(&mut s.email.security))
            .build(&t.kit, self.layer);
        let mut words = name_and_help(t, name, "STARTTLS on port 587, TLS on 465. None only on a network you trust.");
        if let Some(variable) = locked {
            words = words.child(set_by(t, variable));
        }
        let security = setting_with(words, select_look(t, select), narrow);
        let server: Vec<El> = [0, 1].into_iter().filter_map(|at| self.email_field(at)).chain([security]).collect();
        let mut account: Vec<El> = self.email_field(2).into_iter().collect();
        account.push(self.email_password());
        col()
            .child(card(t, [setting_with(status, el(), false)]))
            .child(section(t, "SMTP server", false))
            .child(card(t, server))
            .child(section(t, "Account", false))
            .child(card(t, account))
            .child(section(t, "Sender", false))
            .child(card(t, self.email_field(3)))
            .child(actions().child(self.submit("Test and save", State::save_email)))
    }

    fn email_field(&self, at: usize) -> Option<El> {
        let (t, form) = (self.t, &self.s.email);
        let key = EMAIL_FIELDS.get(at)?;
        let value = form.fields.get(at)?;
        let (name, help) = match *key {
            "smtp_host" => ("Host", "Such as smtp.example.com. Leave empty to turn email off."),
            "smtp_port" => ("Port", "587 for STARTTLS, 465 for TLS."),
            "smtp_username" => ("Username", "Leave empty when the server asks for none."),
            _ => ("From", "Who the email is from, such as Bento <bento@example.com>."),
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
        let (key, name) = ("smtp_password", "Password");
        let is_set = form.loaded.as_ref().and_then(|email| email.setting(key)).is_some_and(|s| s.is_set);
        let dots = if is_set { "••••••••••••" } else { "" };
        if let Some(variable) = form.set_by(key) {
            let field = locked_field(t, key, name, dots).w(self.control_width());
            return setting_with(name_and_help(t, name, "").child(set_by(t, variable)), field, self.narrow());
        }
        let help = "Stored in the database. Leave empty to keep the current one.";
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
        .child(label("Set by ", UI, t.text_secondary))
        .child(label(variable, CODE, t.text_secondary))
        .child(label(": change it in the environment.", UI, t.text_secondary))
}

/// The image, the button that picks another one, and the one that takes it away.
fn image_field(t: &Theme, field: &ImageField, preview: El, picture: Picture, name: &str) -> El {
    let upload = small_button(t, "Upload", Tone::Secondary)
        .key("upload")
        .label(name)
        .on_press(move |s: &mut State, tx: &mut Tx| s.pick_image(picture, tx));
    let line = row().center_y().gap(8.0).child(preview).child(upload);
    if !field.has_image() {
        return line;
    }
    let remove = small_button(t, "Remove", Tone::Ghost).key("remove");
    line.child(remove.on_press(move |s: &mut State| s.remove_image(picture)))
}

fn swatches(t: &Theme, current: &str) -> El {
    let group = row().gap(2.0).role("radiogroup").label("Color").focus_group().focus_follows();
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
        EmailNotifications::All => "Each notification",
        EmailNotifications::Hourly => "Hourly digest",
        EmailNotifications::Daily => "Daily digest",
        EmailNotifications::None => "None",
    }
}
