//! The OpenID Connect providers people sign in with, which an instance admin sets up.

use bento_api::{
    IdentityProvider, IdentityProviderDetails, IdentityProviders, Role, SignUpMode, SignUpSettings, rules,
};
use rune::{Autofill, El, SecretInput, TextEdit, Tx, col, row};
use rune_kit::SelectOption;

use crate::client::{Body, Failure};
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{CODE, MINI, Theme, UI, UI_MEDIUM};
use crate::ui::{
    Tone, button, card, field, label, name_and_help, secret_field, section, select_look, setting, setting_with,
    small_button, tick,
};

const PATH: &str = "/api/v1/admin/identity-providers";
const SIGN_UP: &str = "/api/v1/admin/sign-up";
const MODES: [(&str, &str, SignUpMode); 3] = [
    ("closed", "Closed", SignUpMode::Closed),
    ("open", "Open to anyone", SignUpMode::Open),
    ("domains", "Some email domains", SignUpMode::Domains),
];
/// What the workspace select names no workspace by.
const NOWHERE: &str = "none";
const ROLES: [(&str, Role); 3] = [("member", Role::Member), ("guest", Role::Guest), ("admin", Role::Admin)];

#[derive(Default)]
pub struct Providers {
    loaded: Option<IdentityProviders>,
    form: Form,
    pub(crate) sign_up: SignUpSettings,
    /// The domains of `sign_up`, as typed.
    domains: TextEdit,
}

#[derive(Default)]
struct Form {
    /// The provider being changed; `None`: a new one.
    editing: Option<String>,
    /// Name, issuer and client ID, as `FIELDS` has them.
    fields: [TextEdit; 3],
    secret: SecretInput,
    /// As `OPTIONS` has them.
    options: [bool; 3],
    workspace: Option<String>,
    role: Option<Role>,
}

const FIELDS: [(&str, &str, &str); 3] = [
    ("provider-name", "Name", "Shown on the button: Continue with…"),
    ("provider-issuer", "Issuer", "The https:// address of the provider. The rest is read from it."),
    ("provider-client-id", "Client ID", "What the provider calls this Bento."),
];

const OPTIONS: [(&str, &str, &str); 3] = [
    (
        "provider-link",
        "Link accounts by email",
        "At the first sign-in, take the account with the same email, if the provider verified it. Only turn it on for \
         a provider you trust with every account here, admins included.",
    ),
    (
        "provider-create",
        "Create accounts",
        "Give an account to those who have none. When off, people join with an invitation.",
    ),
    (
        "provider-password-off",
        "Turn off passwords",
        "Its accounts can no longer log in with a password. Instance admins keep theirs.",
    ),
];

impl Form {
    fn new(provider: &IdentityProvider) -> Self {
        Self {
            editing: Some(provider.id.clone()),
            fields: [&provider.name, &provider.issuer, &provider.client_id].map(|text| TextEdit::new(text.clone())),
            secret: SecretInput::default(),
            options: [provider.link_by_email, provider.create_accounts, provider.password_off],
            workspace: provider.workspace.clone(),
            role: Some(provider.role),
        }
    }

    fn details(&self) -> Result<IdentityProviderDetails, &'static str> {
        let [name, issuer, client_id] = self.fields.each_ref().map(|field| field.text.trim().to_owned());
        if !rules::valid_name(&name) {
            return Err(rules::NAME_INVALID);
        }
        if !rules::valid_issuer(&issuer) {
            return Err(rules::ISSUER_INVALID);
        }
        if client_id.is_empty() {
            return Err(rules::CLIENT_ID_INVALID);
        }
        if self.editing.is_none() && self.secret.is_empty() {
            return Err(rules::CLIENT_SECRET_INVALID);
        }
        let [link_by_email, create_accounts, password_off] = self.options;
        Ok(IdentityProviderDetails {
            name,
            issuer,
            client_id,
            client_secret: self.secret.expose_secret(str::to_owned),
            link_by_email,
            create_accounts,
            workspace: self.workspace.clone(),
            role: self.role.unwrap_or(Role::Member),
            password_off,
        })
    }
}

impl State {
    pub fn open_providers(&mut self) {
        self.providers = Providers::default();
        self.get(PATH, |s, loaded: Result<IdentityProviders, Failure>, _| match loaded {
            Ok(loaded) => s.providers.loaded = Some(loaded),
            Err(failure) => s.fail(failure.message),
        });
        self.get(SIGN_UP, |s, loaded: Result<SignUpSettings, Failure>, _| match loaded {
            Ok(loaded) => s.got_sign_up(loaded),
            Err(failure) => s.fail(failure.message),
        });
    }

    fn got_sign_up(&mut self, settings: SignUpSettings) {
        self.providers.domains = TextEdit::new(settings.domains.join(", "));
        self.providers.sign_up = settings;
    }

    fn save_sign_up(&mut self, _: &mut Tx) {
        let Some(domains) = rules::domains(&self.providers.domains.text) else {
            return self.fail(rules::DOMAIN_INVALID);
        };
        let body = Body::json(&SignUpSettings { mode: self.providers.sign_up.mode, domains });
        self.change(request("PUT", SIGN_UP, body), |s, saved: Result<SignUpSettings, Failure>, _| match saved {
            Ok(saved) => {
                s.got_sign_up(saved);
                s.done("Sign-up saved.");
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn edit_provider(&mut self, id: &str, tx: &mut Tx) {
        let all = self.providers.loaded.iter().flat_map(|loaded| &loaded.providers);
        let Some(form) = all.into_iter().find(|p| p.id == id).map(Form::new) else { return };
        self.providers.form = form;
        tx.focus_when_shown("provider-name", true);
    }

    fn save_provider(&mut self, _: &mut Tx) {
        let details = match self.providers.form.details() {
            Ok(details) => details,
            Err(problem) => return self.fail(problem),
        };
        let (method, path) = match &self.providers.form.editing {
            Some(id) => ("PUT", format!("{PATH}/{id}")),
            None => ("POST", PATH.to_owned()),
        };
        self.send_provider(method, &path, Body::json(&details), "The provider answered, and is saved.");
    }

    fn remove_provider(&mut self, id: &str) {
        self.send_provider("DELETE", &format!("{PATH}/{id}"), Body::None, "Provider removed. Its accounts stay.");
    }

    /// Every write answers with the providers there are now.
    fn send_provider(&mut self, method: &'static str, path: &str, body: Body, done: &'static str) {
        self.change(request(method, path, body), move |s, saved: Result<IdentityProviders, Failure>, _| match saved {
            Ok(saved) => {
                s.providers.loaded = Some(saved);
                s.providers.form = Form::default();
                s.done(done);
            }
            Err(failure) => s.fail(failure.message),
        });
    }
}

impl Page<'_> {
    pub fn providers(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let Some(loaded) = &s.providers.loaded else {
            return col().child(label("Loading the providers…", UI, t.text_secondary).role("status"));
        };
        let intro = "Let people log in with an account they have elsewhere, over OpenID Connect: Keycloak, Authentik, \
                     Google and others.";
        let sign_up = self.sign_up();
        let mut page = col().child(sign_up).child(label(intro, UI, t.text_secondary).wrap().mt(48.0).mb(24.0));
        if !loaded.providers.is_empty() {
            page = page
                .child(section(t, "Providers", true))
                .child(card(t, loaded.providers.iter().map(|provider| self.provider_row(provider))));
        }
        page.child(self.provider_form(&loaded.redirect_uri, loaded.providers.is_empty()))
    }

    /// Who may make an account without an invitation.
    fn sign_up(&mut self) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let options = MODES.map(|(id, name, _)| SelectOption::new(id, name));
        let current = MODES.iter().find(|(_, _, mode)| *mode == s.providers.sign_up.mode).map_or("closed", |m| m.0);
        let select = self
            .select("sign-up-mode", "Sign-up", &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                if let Some((_, _, mode)) = MODES.iter().find(|(of, _, _)| *of == id) {
                    s.providers.sign_up.mode = *mode;
                }
            })
            .build(&t.kit, self.layer);
        let help = "Anyone may then ask for an account, which works once they open the link sent to their email. \
                    Needs email. A new account joins the workspaces that let in its email domain, and no other.";
        let mut rows = vec![setting(t, "Sign-up", help, select_look(t, select), narrow)];
        if s.providers.sign_up.mode == SignUpMode::Domains {
            let help = "Only emails at these domains may sign up. Split them by commas.";
            let domains = field(t, "sign-up-domains", "Email domains", &s.providers.domains)
                .w(self.control_width())
                .required(true)
                .autofill(Autofill::Off)
                .placeholder("example.com", t.text_tertiary)
                .description(help)
                .on_edit(|s: &mut State| &mut s.providers.domains)
                .on_submit(State::save_sign_up);
            rows.push(setting(t, "Email domains", help, domains, narrow));
        }
        let save = button(t, "Save", Tone::Primary, !s.busy).key("sign-up-save");
        let save = if s.busy { save } else { save.on_press(State::save_sign_up) };
        col().child(section(t, "Sign-up", true)).child(card(t, rows)).child(actions().child(save))
    }

    fn provider_row(&self, provider: &IdentityProvider) -> El {
        let t = self.t;
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(provider.name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(provider.issuer.clone(), MINI, t.text_secondary).truncate());
        let (edit, remove) = (provider.id.clone(), provider.id.clone());
        let button = |name: &str| {
            small_button(t, name, Tone::Ghost)
                .key(format!("provider-{}-{}", name.to_lowercase(), provider.id))
                .label(format!("{name} {}", provider.name))
        };
        let remove = button("Remove").on_press(move |s: &mut State| s.remove_provider(&remove));
        row()
            .w_full()
            .min_h(60.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words)
            .child(button("Edit").on_press(move |s: &mut State, tx: &mut Tx| s.edit_provider(&edit, tx)))
            .child(if self.s.busy { button("Remove").disabled(true) } else { remove })
    }

    fn provider_form(&mut self, redirect_uri: &str, first: bool) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let form = &s.providers.form;
        let address = col()
            .w_full()
            .py(12.0)
            .px(16.0)
            .gap(4.0)
            .child(name_and_help(t, "Redirect URI", "Register Bento at the provider with this address."))
            .child(label(redirect_uri.to_owned(), CODE, t.text).wrap_anywhere().selectable(true).key("redirect-uri"));
        let mut rows = vec![address];
        for (at, (key, name, help)) in FIELDS.into_iter().enumerate() {
            let Some(value) = form.fields.get(at) else { continue };
            let field = field(t, key, name, value)
                .w(self.control_width())
                .required(true)
                .autofill(Autofill::Off)
                .description(help)
                .on_edit_opt(move |s: &mut State| s.providers.form.fields.get_mut(at))
                .on_submit(State::save_provider);
            rows.push(setting(t, name, help, field, narrow));
        }
        let (help, dots) = match form.editing {
            Some(_) => ("Leave empty to keep the current one.", "••••••••••••"),
            None => ("Stored in the database, and never shown again.", ""),
        };
        let secret = secret_field(t, "provider-secret", "Client secret", &form.secret)
            .w(self.control_width())
            .placeholder(dots, t.text_tertiary)
            .autofill(Autofill::Off)
            .description(help)
            .on_secret_edit(|s: &mut State| &mut s.providers.form.secret)
            .on_submit(State::save_provider);
        rows.push(setting(t, "Client secret", help, secret, narrow));

        let mut options = Vec::new();
        for (at, (key, name, help)) in OPTIONS.into_iter().enumerate() {
            let on = form.options.get(at).copied().unwrap_or_default();
            options.push(option_row(t, key, name, help, on).on_press(move |s: &mut State| {
                if let Some(option) = s.providers.form.options.get_mut(at) {
                    *option = !*option;
                }
            }));
            if key == "provider-create" && on {
                options.push(self.provider_workspace());
                options.push(self.provider_role());
            }
        }

        let form = &s.providers.form;
        let (title, save) = match form.editing {
            Some(_) => ("Change provider", "Test and save"),
            None => ("Add a provider", "Test and add"),
        };
        let mut foot = actions();
        if form.editing.is_some() {
            let cancel = button(t, "Cancel", Tone::Ghost, true).key("provider-cancel");
            foot = foot.child(cancel.on_press(|s: &mut State| s.providers.form = Form::default()));
        }
        col()
            .child(section(t, title, first))
            .child(card(t, rows))
            .child(section(t, "Accounts", false))
            .child(card(t, options))
            .child(foot.child(self.submit(save, State::save_provider)))
    }

    /// The workspaces they are an admin of, and the one another admin chose.
    fn provider_workspace(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let form = &s.providers.form;
        let mut options = vec![SelectOption::new(NOWHERE, "None")];
        let mine = self.account.workspaces.iter().filter(|w| w.is_admin());
        options.extend(mine.map(|w| SelectOption::new(w.id.clone(), w.name.clone())));
        let all = s.providers.loaded.iter().flat_map(|loaded| &loaded.providers);
        let chosen = all.into_iter().find(|p| Some(&p.id) == form.editing.as_ref());
        if let Some(IdentityProvider { workspace: Some(id), workspace_name: Some(name), .. }) = chosen
            && !self.account.workspaces.iter().any(|w| w.id == *id && w.is_admin())
        {
            options.push(SelectOption::new(id.clone(), name.clone()));
        }
        let current = form.workspace.as_deref().unwrap_or(NOWHERE);
        let select = self
            .select("provider-workspace", "Workspace of new accounts", &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.providers.form.workspace = Some(id.to_owned()).filter(|id| id != NOWHERE);
            })
            .build(&t.kit, self.layer);
        let help = "What a new account joins, with its open teams.";
        setting(t, "Workspace of new accounts", help, select_look(t, select), self.narrow())
    }

    fn provider_role(&mut self) -> El {
        let t = self.t;
        let role = self.s.providers.form.role.unwrap_or(Role::Member);
        let options = ROLES.map(|(id, role)| SelectOption::new(id, role.name()));
        let current = ROLES.iter().find(|(_, of)| *of == role).map_or("member", |(id, _)| id);
        let select = self
            .select("provider-role", "Role of new accounts", &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.providers.form.role = ROLES.iter().find(|(of, _)| *of == id).map(|(_, role)| *role);
            })
            .build(&t.kit, self.layer);
        let help = "A guest sees nothing until someone adds them to a team.";
        setting(t, "Role of new accounts", help, select_look(t, select), self.narrow())
    }
}

/// A line that is a checkbox as a whole.
fn option_row(t: &Theme, key: &str, name: &str, help: &str, on: bool) -> El {
    setting_with(name_and_help(t, name, help).a11y_hidden(), tick(t, on), false)
        .key(key.to_owned())
        .role("checkbox")
        .checked(on)
        .label(name)
        .description(help.to_owned())
        .hover_fill(t.translucent)
}
