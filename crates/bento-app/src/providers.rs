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
fn modes() -> [(&'static str, &'static str, SignUpMode); 3] {
    [
        ("closed", t!("providers.closed"), SignUpMode::Closed),
        ("open", t!("providers.open"), SignUpMode::Open),
        ("domains", t!("providers.some-domains"), SignUpMode::Domains),
    ]
}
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
    /// Name, issuer and client ID, as `fields()` has them.
    fields: [TextEdit; 3],
    secret: SecretInput,
    /// As `options()` has them.
    options: [bool; 3],
    workspace: Option<String>,
    role: Option<Role>,
}

fn fields() -> [(&'static str, &'static str, &'static str); 3] {
    [
        ("provider-name", t!("common.name"), t!("providers.name-help")),
        ("provider-issuer", t!("providers.issuer"), t!("providers.issuer-help")),
        ("provider-client-id", t!("providers.client-id"), t!("providers.client-id-help")),
    ]
}

fn options() -> [(&'static str, &'static str, &'static str); 3] {
    [
        ("provider-link", t!("providers.link-accounts"), t!("providers.link-accounts-help")),
        ("provider-create", t!("providers.create-accounts"), t!("providers.create-accounts-help")),
        ("provider-password-off", t!("providers.passwords-off"), t!("providers.passwords-off-help")),
    ]
}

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
                s.done(t!("providers.sign-up-saved"));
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
        self.send_provider(method, &path, Body::json(&details), t!("providers.saved"));
    }

    fn remove_provider(&mut self, id: &str) {
        self.send_provider("DELETE", &format!("{PATH}/{id}"), Body::None, t!("providers.removed"));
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
            return col().child(label(t!("providers.loading"), UI, t.text_secondary).role("status"));
        };
        let intro = t!("providers.intro");
        let sign_up = self.sign_up();
        let mut page = col().child(sign_up).child(label(intro, UI, t.text_secondary).wrap().mt(48.0).mb(24.0));
        if !loaded.providers.is_empty() {
            page = page
                .child(section(t, t!("providers.providers"), true))
                .child(card(t, loaded.providers.iter().map(|provider| self.provider_row(provider))));
        }
        page.child(self.provider_form(&loaded.redirect_uri, loaded.providers.is_empty()))
    }

    /// Who may make an account without an invitation.
    fn sign_up(&mut self) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let options = modes().map(|(id, name, _)| SelectOption::new(id, name));
        let current = modes().iter().find(|(_, _, mode)| *mode == s.providers.sign_up.mode).map_or("closed", |m| m.0);
        let select = self
            .select("sign-up-mode", t!("providers.sign-up"), &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                if let Some((_, _, mode)) = modes().iter().find(|(of, _, _)| *of == id) {
                    s.providers.sign_up.mode = *mode;
                }
            })
            .build(&t.kit, self.layer);
        let help = t!("providers.sign-up-help");
        let mut rows = vec![setting(t, t!("providers.sign-up"), help, select_look(t, select), narrow)];
        if s.providers.sign_up.mode == SignUpMode::Domains {
            let help = t!("providers.domains-help");
            let domains = field(t, "sign-up-domains", t!("providers.email-domains"), &s.providers.domains)
                .w(self.control_width())
                .required(true)
                .autofill(Autofill::Off)
                .placeholder("example.com", t.text_tertiary)
                .description(help)
                .on_edit(|s: &mut State| &mut s.providers.domains)
                .on_submit(State::save_sign_up);
            rows.push(setting(t, t!("providers.email-domains"), help, domains, narrow));
        }
        let save = button(t, t!("common.save"), Tone::Primary, !s.busy).key("sign-up-save");
        let save = if s.busy { save } else { save.on_press(State::save_sign_up) };
        col().child(section(t, t!("providers.sign-up"), true)).child(card(t, rows)).child(actions().child(save))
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
        let button = |id: &str, name: &str, spoken: String| {
            small_button(t, name, Tone::Ghost).key(format!("provider-{id}-{}", provider.id)).label(spoken)
        };
        let remove_button = || button("remove", t!("common.remove"), t!("providers.remove-name", name = provider.name));
        let remove = remove_button().on_press(move |s: &mut State| s.remove_provider(&remove));
        row()
            .w_full()
            .min_h(60.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words)
            .child(
                button("edit", t!("common.edit"), t!("providers.edit-name", name = provider.name))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.edit_provider(&edit, tx)),
            )
            .child(if self.s.busy { remove_button().disabled(true) } else { remove })
    }

    fn provider_form(&mut self, redirect_uri: &str, first: bool) -> El {
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let form = &s.providers.form;
        let address = col()
            .w_full()
            .py(12.0)
            .px(16.0)
            .gap(4.0)
            .child(name_and_help(t, t!("providers.redirect-uri"), t!("providers.redirect-uri-help")))
            .child(label(redirect_uri.to_owned(), CODE, t.text).wrap_anywhere().selectable(true).key("redirect-uri"));
        let mut rows = vec![address];
        for (at, (key, name, help)) in fields().into_iter().enumerate() {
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
            Some(_) => (t!("providers.secret-keep"), "••••••••••••"),
            None => (t!("providers.secret-stored"), ""),
        };
        let secret = secret_field(t, "provider-secret", t!("providers.client-secret"), &form.secret)
            .w(self.control_width())
            .placeholder(dots, t.text_tertiary)
            .autofill(Autofill::Off)
            .description(help)
            .on_secret_edit(|s: &mut State| &mut s.providers.form.secret)
            .on_submit(State::save_provider);
        rows.push(setting(t, t!("providers.client-secret"), help, secret, narrow));

        let mut choices = Vec::new();
        for (at, (key, name, help)) in options().into_iter().enumerate() {
            let on = form.options.get(at).copied().unwrap_or_default();
            choices.push(option_row(t, key, name, help, on).on_press(move |s: &mut State| {
                if let Some(option) = s.providers.form.options.get_mut(at) {
                    *option = !*option;
                }
            }));
            if key == "provider-link" && on {
                let warning = label(t!("providers.link-accounts-warning"), UI, t.danger_text).wrap();
                choices
                    .push(col().w_full().py(12.0).px(16.0).key("provider-link-warning").role("status").child(warning));
            }
            if key == "provider-create" && on {
                choices.push(self.provider_workspace());
                choices.push(self.provider_role());
            }
        }

        let form = &s.providers.form;
        let (title, save) = match form.editing {
            Some(_) => (t!("providers.change-provider"), t!("providers.test-and-save")),
            None => (t!("providers.add-provider"), t!("providers.test-and-add")),
        };
        let mut foot = actions();
        if form.editing.is_some() {
            let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).key("provider-cancel");
            foot = foot.child(cancel.on_press(|s: &mut State| s.providers.form = Form::default()));
        }
        col()
            .child(section(t, title, first))
            .child(card(t, rows))
            .child(section(t, t!("providers.accounts"), false))
            .child(card(t, choices))
            .child(foot.child(self.submit(save, State::save_provider)))
    }

    /// The workspaces they are an admin of, and the one another admin chose.
    fn provider_workspace(&mut self) -> El {
        let (s, t) = (self.s, self.t);
        let form = &s.providers.form;
        let mut options = vec![SelectOption::new(NOWHERE, t!("common.none"))];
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
            .select("provider-workspace", t!("providers.workspace-of-new"), &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.providers.form.workspace = Some(id.to_owned()).filter(|id| id != NOWHERE);
            })
            .build(&t.kit, self.layer);
        let help = t!("providers.workspace-of-new-help");
        setting(t, t!("providers.workspace-of-new"), help, select_look(t, select), self.narrow())
    }

    fn provider_role(&mut self) -> El {
        let t = self.t;
        let role = self.s.providers.form.role.unwrap_or(Role::Member);
        let options = ROLES.map(|(id, role)| SelectOption::new(id, crate::members::role_name(role)));
        let current = ROLES.iter().find(|(_, of)| *of == role).map_or("member", |(id, _)| id);
        let select = self
            .select("provider-role", t!("providers.role-of-new"), &options, current, false)
            .on_choose(|s: &mut State, id, _: &mut Tx| {
                s.providers.form.role = ROLES.iter().find(|(of, _)| *of == id).map(|(_, role)| *role);
            })
            .build(&t.kit, self.layer);
        let help = t!("providers.role-of-new-help");
        setting(t, t!("providers.role-of-new"), help, select_look(t, select), self.narrow())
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
