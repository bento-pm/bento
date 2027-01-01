//! What the client knows, and what happens when someone acts on it. The screens only read it.

use std::collections::HashMap;

use bento_api::{Account, CurrentWorkspace, Instance, Workspace};
use rune::{ColorScheme, Image, ImageCache, LiveRegion, Tx, Waker};
use rune_kit::{MenuState, SelectState};
use serde::de::DeserializeOwned;

use crate::client::{Body, Client, Failure, Request};
use crate::compose::Compose;
use crate::documents::Documents;
use crate::forms::{EmailForm, LoginForm, ProfileForm, StorageForm, WorkspaceForm};
use crate::issue::Detail;
use crate::issues::Issues;
use crate::labels::LabelBook;
use crate::list::LIST;
use crate::live::Live;
use crate::preference::{self, ThemeChoice};
use crate::route::Route;
use crate::teams::Teams;

pub enum Session {
    /// Until the first answer of the server.
    Unknown,
    Out,
    In(Account),
}

/// The line above a form: what was saved, or why it was not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Done(String),
    Error(String),
}

pub struct State {
    pub client: Client,
    pub prose: crate::prose::Prose,
    pub admin: crate::admin::Admin,
    pub session: Session,
    pub instance: Option<Instance>,
    pub route: Route,
    pub theme: ThemeChoice,
    /// The accent and the contrast they chose, on this device.
    pub look: crate::theme::Look,
    pub density: crate::theme::Density,
    /// The accent of the light theme, when it is not the one of the dark: `look.accent` is the dark's.
    pub light_accent: crate::theme::Accent,
    pub text_size: crate::theme::TextSize,
    pub home: crate::theme::Home,
    /// Addresses of the pages kept in the sidebar, on this device.
    pub favorites: Vec<String>,
    /// Nothing moves, whatever the system says.
    pub still: bool,
    /// Whether the keys of one letter, such as C or G, are shortcuts. ⌘K stays one.
    pub single_keys: bool,
    pub notice: Option<Notice>,
    /// What a screen reader is to say, given to `Tx::announce` by the next `poll`.
    pub said: Vec<(String, LiveRegion)>,
    /// A change is on its way to the server: its button waits.
    pub busy: bool,
    pub menu: MenuState,
    /// G was pressed: the next key says where to go, as in Linear.
    pub go_to: bool,
    /// The list of shortcuts is open.
    pub shortcuts: bool,
    /// On a phone, the sidebar is open over the page.
    pub drawer: bool,
    /// What is folded: the workspace's part of the sidebar, the teams', then the properties of an issue.
    pub folded: [bool; 3],
    pub palette: crate::palette::Palette,
    pub search: crate::search::Search,
    /// The lists of the settings, by the key of their field.
    pub selects: HashMap<String, SelectState>,
    pub login: LoginForm,
    pub profile: ProfileForm,
    pub workspace: WorkspaceForm,
    pub teams: Teams,
    pub members: crate::members::Members,
    /// The member whose page is open.
    pub person: crate::people::Person,
    pub live: Live,
    pub documents: Documents,
    pub issues: Issues,
    pub labels: LabelBook,
    pub views: crate::views::Views,
    /// The issue that is open.
    pub detail: Detail,
    pub compose: Compose,
    pub drafts: crate::drafts::Drafts,
    pub inbox: crate::inbox::Inbox,
    pub notify: crate::notify::Notify,
    pub attention: crate::attention::Attention,
    /// The reviews they began and left, by merge request.
    pub review_drafts: HashMap<String, crate::review::Draft>,
    pub projects: crate::projects::Projects,
    pub cycles: crate::cycles::Cycles,
    pub insights: crate::insights::Insights,
    pub storage: StorageForm,
    pub email: EmailForm,
    pub providers: crate::providers::Providers,
    pub keys: crate::api_keys::Keys,
    pub apps: crate::connected_apps::Apps,
    pub open_sessions: crate::open_sessions::OpenSessions,
    pub consent: crate::consent::Consent,
    pub security: crate::security::SecurityForm,
    pub hooks: crate::webhooks::Hooks,
    pub github: crate::github::Connection,
    pub exports: crate::exports::Exports,
    pub flow: crate::workflow::FlowForm,
    pub pull_requests: crate::pull_requests::PullRequestForm,
    pub initiatives: crate::initiatives::Initiatives,
    pub ai: crate::workflow::AiForm,
    /// What agents may spend, in the settings on screen.
    pub budget: crate::budgets::BudgetForm,
    pub agents: crate::agents::Agents,
    pub runners: crate::runners::Runners,
    pub steps: crate::first_steps::Steps,
    pub enroll: crate::enroll::Enroll,
    pub rules: crate::merge_rules::Rules,
    pub extensions: crate::extensions::Extensions,
    pub recurring: crate::recurring::Recurring,
    pub templates: crate::templates::Templates,
    pub images: Images,
    /// A newer desktop app, once GitHub said so.
    #[cfg(not(target_arch = "wasm32"))]
    pub update: Option<crate::update::Update>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            client: Client::default(),
            prose: crate::prose::Prose::default(),
            admin: crate::admin::Admin::default(),
            session: Session::Unknown,
            instance: None,
            route: preference::first_route(),
            theme: preference::theme(),
            look: crate::theme::Look { accent: preference::accent(), contrast: preference::on("contrast", false) },
            density: preference::density(),
            light_accent: preference::get("accent-light")
                .map_or_else(preference::accent, |id| crate::theme::Accent::parse(&id)),
            text_size: crate::theme::TextSize::parse(&preference::get("text-size").unwrap_or_default()),
            home: crate::theme::Home::parse(&preference::get("home").unwrap_or_default()),
            favorites: preference::favorites(),
            still: preference::on("reduce-motion", false),
            single_keys: preference::shortcuts(),
            notice: None,
            said: Vec::new(),
            busy: false,
            menu: MenuState::default(),
            go_to: false,
            folded: ["fold-workspace", "fold-teams", "fold-properties"].map(|part| preference::on(part, false)),
            shortcuts: false,
            drawer: false,
            palette: crate::palette::Palette::default(),
            search: crate::search::Search::default(),
            selects: HashMap::new(),
            login: LoginForm { error: preference::sign_in_problem(), next: preference::next(), ..LoginForm::default() },
            profile: ProfileForm::default(),
            workspace: WorkspaceForm::default(),
            teams: Teams::default(),
            members: crate::members::Members::default(),
            person: crate::people::Person::default(),
            live: Live::default(),
            documents: Documents::default(),
            issues: Issues::kept(),
            labels: LabelBook::default(),
            views: crate::views::Views::default(),
            detail: Detail::default(),
            compose: Compose::default(),
            inbox: crate::inbox::Inbox::default(),
            notify: crate::notify::Notify::default(),
            attention: crate::attention::Attention::default(),
            review_drafts: HashMap::new(),
            projects: crate::projects::Projects::default(),
            cycles: crate::cycles::Cycles::default(),
            insights: crate::insights::Insights::default(),
            drafts: crate::drafts::Drafts::default(),
            storage: StorageForm::default(),
            email: EmailForm::default(),
            providers: crate::providers::Providers::default(),
            keys: crate::api_keys::Keys::default(),
            apps: crate::connected_apps::Apps::default(),
            open_sessions: crate::open_sessions::OpenSessions::default(),
            consent: crate::consent::Consent::default(),
            security: crate::security::SecurityForm::default(),
            hooks: crate::webhooks::Hooks::default(),
            github: crate::github::Connection::default(),
            exports: crate::exports::Exports::default(),
            flow: crate::workflow::FlowForm::default(),
            pull_requests: crate::pull_requests::PullRequestForm::default(),
            initiatives: crate::initiatives::Initiatives::default(),
            ai: crate::workflow::AiForm::default(),
            budget: crate::budgets::BudgetForm::default(),
            agents: crate::agents::Agents::default(),
            runners: crate::runners::Runners::default(),
            steps: crate::first_steps::Steps::default(),
            enroll: crate::enroll::Enroll::default(),
            rules: crate::merge_rules::Rules::default(),
            extensions: crate::extensions::Extensions::default(),
            recurring: crate::recurring::Recurring::default(),
            templates: crate::templates::Templates::default(),
            images: Images::default(),
            #[cfg(not(target_arch = "wasm32"))]
            update: None,
        }
    }
}

/// The logos and photos, by the path the server gave. A new upload has a new path.
#[derive(Default)]
pub struct Images {
    pub cache: Option<ImageCache>,
    /// The Bento symbol: light tile for dark themes, dark tile for light ones.
    pub symbol: Option<Image>,
    pub symbol_dark: Option<Image>,
    loaded: HashMap<String, Option<Image>>,
}

impl Images {
    pub fn get(&self, path: &str) -> Option<&Image> {
        self.loaded.get(path)?.as_ref()
    }
}

impl State {
    pub fn setup(&mut self, wake: Waker) {
        let cache = ImageCache::new(wake.clone());
        self.images.symbol = Some(cache.load(&include_bytes!("../../../assets/img/bento-symbol-inverted-256.png")[..]));
        self.images.symbol_dark = Some(cache.load(&include_bytes!("../../../assets/img/bento-symbol-256.png")[..]));
        self.images.cache = Some(cache);
        self.prose.setup(wake.clone());
        self.admin.setup(wake.clone());
        self.client.set_waker(wake);
    }

    /// Finds the session of the last visit: in the browser's cookie, or the system's keychain.
    pub fn start(&mut self) {
        // A phone's client comes from its store, or an APK: no package to offer.
        #[cfg(not(any(test, target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        self.check_update();
        #[cfg(target_arch = "wasm32")]
        self.load();
        #[cfg(not(target_arch = "wasm32"))]
        self.client.run(crate::client::Session::stored, |s, stored, tx| {
            s.client.session = stored.unwrap_or_default();
            s.login.server = rune::TextEdit::new(s.client.session.server.clone());
            if s.client.session.token.is_some() {
                s.load();
            } else {
                s.sign_out(tx);
            }
        });
    }

    /// Asks who is signed in, then opens the screen the URL names.
    pub fn load(&mut self) {
        self.get("/api/v1/me", |s, account: Result<Account, Failure>, tx| match account {
            Ok(account) => s.sign_in(account, tx),
            Err(failure) if failure.status == 401 => s.sign_out(tx),
            // The session may still be good: it stays in the keychain for the next launch.
            Err(failure) => {
                s.close(tx);
                s.login.error = Some(failure.message);
            }
        });
    }

    pub fn account(&self) -> Option<&Account> {
        match &self.session {
            Session::In(account) => Some(account),
            Session::Unknown | Session::Out => None,
        }
    }

    /// The workspace whose settings are open.
    pub fn edited_workspace(&self) -> Option<&Workspace> {
        let Route::Workspace(id) = &self.route else { return None };
        self.account()?.workspaces.iter().find(|w| w.id == *id)
    }

    /// Opens a screen from a link: a new entry in the browser's history.
    pub fn go(&mut self, route: Route, tx: &mut Tx) {
        self.menu.close();
        let route = self.allowed(route);
        if route != self.route {
            preference::follow(tx.push_url(&route.url()));
        }
        self.enter(route, tx);
    }

    /// Opens a screen in place of the one in the URL: a redirect, or a step back in the history.
    pub fn show(&mut self, route: Route, tx: &mut Tx) {
        let allowed = self.allowed(route.clone());
        if allowed != route || allowed != self.route {
            preference::follow(tx.replace_url(&allowed.url()));
        }
        self.enter(allowed, tx);
    }

    /// Where this person may go, and where they land otherwise.
    fn allowed(&self, route: Route) -> Route {
        if matches!(route, Route::Invite(_) | Route::ResetPassword(_) | Route::ConfirmSignUp(_) | Route::LinkAccount) {
            return route;
        }
        let Some(account) = self.account() else {
            return if matches!(route, Route::ForgotPassword | Route::SignUp) { route } else { Route::Login };
        };
        let administers = |id: &str| account.workspaces.iter().any(|w| w.id == id && w.is_admin());
        match &route {
            Route::Login | Route::ForgotPassword | Route::SignUp => self.allowed(Route::Issues),
            _ if route.workspace().is_some_and(|key| !account.workspaces.iter().any(|w| w.url_key == key)) => {
                Route::NotFound
            }
            _ if route.in_shell() && account.current().is_none() => Route::Workspaces,
            Route::Workspace(id) if !administers(id) => Route::Workspaces,
            Route::Teams
            | Route::NewTeam
            | Route::Team(_)
            | Route::RecurringTasks(_)
            | Route::Labels
            | Route::Templates
            | Route::ApiKeys
            | Route::ConnectedApps
                if account.current().is_none() =>
            {
                Route::Workspaces
            }
            Route::Members if account.current().is_none_or(Workspace::is_guest) => Route::Workspaces,
            Route::Webhooks | Route::GitHub | Route::Ai | Route::Runners | Route::MergeRules | Route::Extensions
                if !account.current().is_some_and(Workspace::is_admin) =>
            {
                Route::Workspaces
            }
            Route::Agents if !account.current().is_some_and(Workspace::makes_agents) => Route::Workspaces,
            Route::FirstSteps if !account.current().is_some_and(|w| w.first_steps) => Route::Issues,
            Route::Storage | Route::Email | Route::SignIn if !account.is_admin => Route::NotFound,
            _ => route,
        }
    }

    /// Fills the screen from what the server last said.
    fn enter(&mut self, route: Route, tx: &mut Tx) {
        self.drawer = false;
        let from_issue = self.route.is_issue();
        if from_issue {
            self.leave_issue(tx);
        }
        let same_project = match (&self.route, &route) {
            (Route::Project { id, .. }, Route::Project { id: next, .. }) => id == next,
            _ => false,
        };
        if !same_project {
            self.leave_project(tx);
        }
        if !matches!((&self.route, &route), (Route::Initiative { id, .. }, Route::Initiative { id: next, .. }) if id == next)
        {
            self.leave_initiative();
        }
        if !matches!((&self.route, &route), (Route::Doc { id, .. }, Route::Doc { id: next, .. }) if id == next) {
            self.leave_doc();
        }
        // An issue opened from a milestone's list goes through that list with its arrows.
        let keeps_filter = same_project || matches!(route, Route::Issue { .. });
        if !keeps_filter {
            self.issues.only_milestone(None);
        }
        self.route = route;
        self.notice = None;
        self.busy = false;
        self.selects.clear();
        self.compose.open = false;
        self.projects.form.open = false;
        (self.views.form, self.views.deleting) = (None, false);
        tx.set_title(self.route.window_title());
        match &self.route {
            Route::Login => {
                self.login.password.clear();
                tx.focus_when_shown(self.login.first_field(), false);
                #[cfg(any(test, target_arch = "wasm32"))]
                self.load_instance();
                // Its server may not be known yet: then it is asked once typed.
                #[cfg(not(any(test, target_arch = "wasm32")))]
                self.find_server();
            }
            Route::ForgotPassword => {
                self.login.sent = None;
                self.login.error = None;
                tx.focus_when_shown("email", false);
                if self.instance.is_none() {
                    self.load_instance();
                }
            }
            Route::ResetPassword(_) => self.load_reset(),
            Route::SignUp => {
                self.login.sent = None;
                self.login.error = None;
                tx.focus_when_shown("name", false);
            }
            Route::ConfirmSignUp(_) => {
                self.login.error = None;
                self.login.invalid = None;
                self.login.forget_secrets();
                tx.focus_when_shown("new-password", false);
            }
            Route::LinkAccount => self.load_link(),
            Route::Email => {
                self.email = crate::forms::EmailForm::default();
                self.load_email();
            }
            Route::Profile => {
                self.fill_profile();
                self.load_security();
            }
            Route::ConfirmEmail(_) => self.login.error = None,
            Route::NewWorkspace | Route::Workspace(_) => self.fill_workspace(),
            Route::Storage => {
                self.storage = StorageForm::default();
                self.load_storage();
            }
            Route::SignIn => self.open_providers(),
            Route::ApiKeys => self.open_keys(),
            Route::ConnectedApps => self.open_apps(),
            Route::OpenSessions => self.load_open_sessions(),
            Route::Consent(_) => self.open_consent(),
            Route::Webhooks => self.open_webhooks(),
            Route::GitHub => self.open_github(),
            Route::Ai => self.open_ai(),
            Route::Agents => self.open_agents(),
            Route::Runners => self.open_runners(),
            Route::MergeRules => self.open_merge_rules(),
            Route::Extensions => self.open_extensions(),
            Route::RecurringTasks(_) => self.open_recurring(),
            Route::NewTeam | Route::Team(_) => self.open_team(tx),
            Route::Labels => self.open_labels(),
            Route::Templates => self.open_templates(),
            Route::Members => {
                self.members.dialog = None;
                self.load_members();
            }
            Route::Invite(_) => {
                self.login.forget_secrets();
                self.load_invitation();
            }
            Route::Issues
            | Route::CreatedIssues
            | Route::TeamIssues { .. }
            | Route::View { .. }
            | Route::Person { .. }
            | Route::Issue { .. }
            | Route::Review { .. }
            | Route::Cycles { .. }
            | Route::Cycle { .. }
            | Route::Insights { .. } => {
                self.cycles.settings = None;
                self.open_issues(tx);
                // Back to the line of the issue they were reading.
                if from_issue && !self.route.is_issue() && self.issues.selected_row().is_some() {
                    tx.focus_when_shown(LIST, false);
                }
            }
            Route::Projects => {
                self.load_projects();
                if self.issues.people().is_empty() {
                    self.load_people();
                }
                tx.focus_when_shown("projects-list", false);
            }
            Route::Initiatives | Route::Docs => self.open_workspace_pages(),
            Route::Search(words) => {
                let words = words.clone();
                self.open_search(&words, tx);
            }
            Route::Initiative { id, .. } => {
                let id = id.clone();
                self.open_initiative(&id);
            }
            Route::Doc { id, .. } => {
                let id = id.clone();
                self.open_doc(&id);
            }
            Route::Project { id, issues, .. } => {
                let (id, issues) = (id.clone(), *issues);
                self.open_project(&id, tx);
                if issues {
                    self.open_issues(tx);
                }
            }
            Route::Attention => self.enter_attention(tx),
            Route::Inbox => {
                // The workspace is followed and its inbox kept loaded: only the keyboard waits here.
                self.inbox.snoozes.shown = false;
                if self.inbox.selected.is_none() {
                    self.inbox.selected = self.inbox.list.iter().flatten().next().map(|n| n.id.clone());
                    if let Some(id) = self.inbox.selected.clone() {
                        self.select_notification(id);
                    }
                }
                tx.focus_when_shown(crate::inbox::LIST, false);
            }
            Route::Preferences => self.read_permission(),
            Route::Workspaces | Route::Teams | Route::FirstSteps | Route::NotFound => {}
        }
        if matches!(self.route, Route::Workspaces | Route::NewWorkspace | Route::Workspace(_))
            && self.instance.is_none()
        {
            self.load_instance();
        }
    }

    pub fn load_instance(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        let server = self.client.session.server.clone();
        self.get("/api/v1/instance", move |s, instance: Result<Instance, Failure>, _| {
            // Another server was typed in the meantime.
            #[cfg(not(target_arch = "wasm32"))]
            if s.client.session.server != server {
                return;
            }
            s.instance = instance.ok();
        });
    }

    pub fn fill_profile(&mut self) {
        self.profile = self.account().map(ProfileForm::new).unwrap_or_default();
    }

    pub fn fill_workspace(&mut self) {
        self.workspace = self.edited_workspace().map(WorkspaceForm::new).unwrap_or_default();
        self.open_exports();
    }

    pub fn sign_in(&mut self, account: Account, tx: &mut Tx) {
        let next = self.login.next.take().filter(|_| self.route == Route::Login).map(|next| Route::parse(&next));
        self.login = LoginForm { server: std::mem::take(&mut self.login.server), ..LoginForm::default() };
        self.set_account(account);
        self.show(next.unwrap_or_else(|| self.route.clone()), tx);
    }

    /// Forgets who was signed in, here only.
    pub fn sign_out(&mut self, tx: &mut Tx) {
        self.client.forget();
        self.close(tx);
    }

    fn close(&mut self, tx: &mut Tx) {
        self.session = Session::Out;
        self.menu.close();
        self.images.loaded.clear();
        self.teams = Teams::default();
        self.follow(None);
        self.forget_told();
        self.issues = Issues::kept();
        self.detail = Detail::default();
        self.compose = Compose::default();
        self.members = crate::members::Members::default();
        self.projects = crate::projects::Projects::default();
        self.search = crate::search::Search::default();
        self.views = crate::views::Views::default();
        self.security = crate::security::SecurityForm::default();
        // Signed in again, they come back to what the application asked, or to the link of their new email.
        if matches!(self.route, Route::Consent(_) | Route::ConfirmEmail(_)) {
            self.login.next = Some(self.route.url());
        }
        // These links are for those signed out too.
        let keep = matches!(
            self.route,
            Route::Invite(_)
                | Route::ResetPassword(_)
                | Route::ForgotPassword
                | Route::SignUp
                | Route::ConfirmSignUp(_)
                | Route::LinkAccount
        );
        let route = if keep { self.route.clone() } else { Route::Login };
        self.show(route, tx);
    }

    pub fn log_out(&mut self, tx: &mut Tx) {
        self.client.send(request("DELETE", "/api/v1/session", Body::None), |_, _, _| {});
        self.sign_out(tx);
    }

    pub fn set_account(&mut self, account: Account) {
        let icons = account.workspaces.iter().filter_map(|w| w.icon.clone());
        let paths: Vec<String> = account.avatar.iter().cloned().chain(icons).collect();
        crate::i18n::follow(account.language.as_deref());
        self.session = Session::In(account);
        self.load_images(paths);
        self.follow_workspace();
    }

    pub fn load_images(&mut self, paths: Vec<String>) {
        for path in paths {
            if self.images.loaded.contains_key(&path) {
                continue;
            }
            self.images.loaded.insert(path.clone(), None);
            self.client.send(request("GET", &path, Body::None), move |s, reply, _| {
                let image = reply.ok().and_then(|data| Some(s.images.cache.as_ref()?.load(data)));
                s.images.loaded.insert(path, image);
            });
        }
    }

    pub fn switch_workspace(&mut self, id: String, tx: &mut Tx) {
        self.go(Route::Issues, tx);
        self.change(
            request("PUT", "/api/v1/me/current-workspace", Body::json(&CurrentWorkspace { id })),
            |s, saved: Result<Account, Failure>, _| {
                if let Ok(account) = saved {
                    s.set_account(account);
                }
            },
        );
    }

    pub fn set_single_keys(&mut self, on: bool) {
        self.single_keys = on;
        preference::set_shortcuts(on);
    }

    /// Folds a part of the sidebar, or unfolds it: 0 is the workspace's, 1 the teams'.
    pub fn fold(&mut self, part: usize) {
        if let Some(folded) = self.folded.get_mut(part) {
            *folded = !*folded;
            preference::set_on(
                ["fold-workspace", "fold-teams", "fold-properties"].get(part).copied().unwrap_or_default(),
                *folded,
            );
        }
    }

    /// Each theme has its accent: the one of the dark, or the one of the light.
    pub fn set_accent(&mut self, accent: crate::theme::Accent, dark: bool) {
        if dark {
            self.look.accent = accent;
            preference::set_accent(accent);
        } else {
            self.light_accent = accent;
            preference::set("accent-light", accent.id());
        }
    }

    /// The look of the theme on screen.
    pub fn look_in(&self, dark: bool) -> crate::theme::Look {
        crate::theme::Look { accent: if dark { self.look.accent } else { self.light_accent }, ..self.look }
    }

    pub fn set_text_size(&mut self, size: crate::theme::TextSize) {
        self.text_size = size;
        preference::set("text-size", size.id());
    }

    pub fn set_home(&mut self, home: crate::theme::Home) {
        self.home = home;
        preference::set("home", home.id());
    }

    /// Keeps the page on screen in the sidebar, or takes it out of it.
    pub fn toggle_favorite(&mut self) {
        let url = self.route.url();
        match self.favorites.iter().position(|kept| *kept == url) {
            Some(at) => drop(self.favorites.remove(at)),
            // ponytail: a cookie holds them, so twenty at most; a table on the server once they must follow the account.
            None if self.favorites.len() < 20 => self.favorites.push(url),
            None => {}
        }
        preference::set("favorites", &self.favorites.join("|"));
    }

    pub fn set_contrast(&mut self, on: bool) {
        self.look.contrast = on;
        preference::set_on("contrast", on);
    }

    pub fn set_still(&mut self, on: bool) {
        self.still = on;
        preference::set_on("reduce-motion", on);
    }

    pub fn set_density(&mut self, density: crate::theme::Density) {
        self.density = density;
        preference::set_density(density);
        // The heights of the lines changed.
        self.issues.revision = self.issues.revision.wrapping_add(1);
    }

    pub fn set_theme(&mut self, theme: ThemeChoice, tx: &mut Tx) {
        self.theme = theme;
        preference::set_theme(theme);
        tx.set_color_scheme(theme.scheme());
    }

    pub fn get<T: DeserializeOwned>(
        &mut self,
        path: &str,
        then: impl FnOnce(&mut Self, Result<T, Failure>, &mut Tx) + Send + 'static,
    ) {
        self.client.call(request("GET", path, Body::None), then);
    }

    /// Sends what a form holds. `then` does not run when the session is over: they are back at the login.
    pub fn change<T: DeserializeOwned>(
        &mut self,
        request: Request,
        then: impl FnOnce(&mut Self, Result<T, Failure>, &mut Tx) + Send + 'static,
    ) {
        self.busy = true;
        let route = self.route.clone();
        self.client.call(request, move |s, saved, tx| {
            // They logged out before the answer came: it must not sign them in again.
            if s.account().is_none() {
                return;
            }
            if matches!(&saved, Err(failure) if failure.status == 401) {
                s.sign_out(tx);
                return;
            }
            if s.route == route {
                s.busy = false;
            }
            then(s, saved, tx);
        });
    }

    pub fn done(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.say(message.clone(), LiveRegion::Polite);
        self.notice = Some(Notice::Done(message));
    }

    pub fn fail(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.say(message.clone(), LiveRegion::Assertive);
        self.notice = Some(Notice::Error(message));
    }

    /// Has a screen reader say it, where there is no `Tx` at hand.
    pub fn say(&mut self, words: String, how: LiveRegion) {
        self.said.push((words, how));
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl State {
    /// Asks GitHub once per launch. Offline, or when GitHub says no, nothing is shown.
    #[cfg_attr(
        any(test, target_os = "android", target_os = "ios"),
        expect(dead_code, reason = "tests never ask GitHub, and phones do not update from it")
    )]
    fn check_update(&mut self) {
        self.client.run(crate::update::check, |s, found, _| match found {
            Ok(update) => s.update = update,
            Err(e) => eprintln!("update: {e}"),
        });
    }

    /// Downloads and checks the new version, then opens its installer; or its page, when it cannot be checked here.
    pub fn install_update(&mut self, tx: &mut Tx) {
        use crate::update::{Installed, Step};
        let Some(update) = &mut self.update else { return };
        if !update.installs_here() || matches!(update.step, Step::Failed(_)) {
            if let Err(e) = tx.open_url(&update.page) {
                update.step = Step::Failed(t!("state.cannot-open-release", e = e));
            }
            return;
        }
        update.step = Step::Downloading;
        let offered = update.clone();
        self.client.run(
            move || crate::update::download(&offered),
            |s, installed, tx| {
                let Some(update) = &mut s.update else { return };
                update.step = match installed {
                    Ok(Installed::Open(path)) => match tx.open_path(&path) {
                        Ok(()) => Step::Opened,
                        Err(e) => Step::Failed(t!("state.cannot-open-installer", e = e)),
                    },
                    Ok(Installed::Swapped) => Step::Restart,
                    Err(e) => Step::Failed(e),
                };
            },
        );
    }
}

pub fn request(method: &'static str, path: &str, body: Body) -> Request {
    Request { method, path: path.to_owned(), body }
}

/// Takes the answers of the server in the order they came.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    while let Some(answer) = s.client.next() {
        answer(s, tx);
        changed = true;
    }
    s.reconnect(now, tx);
    changed |= s.hear_documents(tx);
    s.send_edits(now, tx);
    s.tell_place(now, tx);
    s.check_exports(now, tx);
    s.check_github(now, tx);
    s.check_project_github(now, tx);
    changed |= s.prose.poll(tx);
    s.check_first_steps(now, tx);
    s.check_enroll(now, tx);
    let wanted = crate::admin::is_admin(&s.route) || s.shows_first_steps();
    changed |= s.admin.poll(wanted, tx);
    speak(s, tx);
    changed
}

/// Says what `State::say` kept.
pub fn speak(s: &mut State, tx: &mut Tx) {
    for (words, how) in std::mem::take(&mut s.said) {
        tx.announce(words, how);
    }
}

pub fn on_url_change(s: &mut State, url: &str, tx: &mut Tx) {
    s.menu.close();
    if matches!(s.session, Session::Unknown) {
        s.route = Route::parse(url);
        return;
    }
    let route = Route::parse(url);
    let allowed = s.allowed(route.clone());
    if allowed != route {
        preference::follow(tx.replace_url(&allowed.url()));
    }
    s.enter(allowed, tx);
}

impl ThemeChoice {
    pub fn scheme(self) -> ColorScheme {
        match self {
            Self::System => ColorScheme::System,
            Self::Light => ColorScheme::Light,
            Self::Dark => ColorScheme::Dark,
        }
    }
}
