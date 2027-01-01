//! What people type, and what each form sends.

use bento_api::{
    Account, Credentials, DeleteWorkspace, Email, EmailChange, EmailNotifications, GoTo, LinkAnswer, NewPassword,
    NewSignUp, PasswordReset, PasswordResetRequest, PendingLink, Preferences, Profile, Storage, StorageChange,
    StorageSaved, Workspace, WorkspaceDetails, rules,
};
use rune::{FileDialogOptions, FileHandleResult, Image, SecretInput, TextEdit, Tx};

use crate::client::{Body, Failure, Reply, Request};
use crate::route::Route;
use crate::state::{State, request};

const LINK: &str = "/api/v1/session/link";

#[derive(Default)]
pub struct LoginForm {
    /// Desktop only: the browser already is on the server.
    pub server: TextEdit,
    /// Of a sign-up.
    pub name: TextEdit,
    pub email: TextEdit,
    pub password: SecretInput,
    /// Of the second factor, once the server asked for it.
    pub code: Option<TextEdit>,
    pub error: Option<String>,
    /// The key of the field `error` is about, for it to say so.
    pub invalid: Option<&'static str>,
    /// Desktop only: held while the browser is away with a sign-in. Letting it go gives up.
    pub away: Option<std::sync::Arc<()>>,
    /// The email a link to choose a new password, or to confirm a sign-up, was asked for.
    pub sent: Option<String>,
    /// `/reset-password/{token}`: the email of the account, or why the link does not work. `None` until the server
    /// answers. The new password is typed in `password`.
    pub reset: Option<Result<String, String>>,
    /// `/link-account`: what the sign-in asks, or why there is none. `None` until the server answers.
    pub link: Option<Result<PendingLink, String>>,
    /// A path of this site to open once signed in, from `/login?next=`.
    pub next: Option<String>,
}

impl LoginForm {
    pub fn first_field(&self) -> &'static str {
        if cfg!(not(target_arch = "wasm32")) && self.server.text.is_empty() { "server" } else { "email" }
    }

    pub fn forget_secrets(&mut self) {
        self.password.clear();
        self.code = None;
    }

    /// The code typed, if one is asked.
    pub fn typed_code(&self) -> Option<String> {
        self.code.as_ref().map(|code| code.text.trim().to_owned()).filter(|code| !code.is_empty())
    }

    /// After a sign-in refused. Keeps the password when a code is all that is missing or wrong: 428 asks for one.
    pub fn refused(&mut self, failure: Failure, tx: &mut Tx) {
        if failure.status == 428 && self.code.is_none() {
            // Nothing went wrong: the field says what it is for.
            self.error = None;
        } else {
            self.error = Some(failure.message);
        }
        if failure.status == 428 || self.code.is_some() {
            self.code = Some(TextEdit::default());
            tx.focus_when_shown("code", false);
        } else {
            self.password.clear();
        }
    }
}

#[derive(Default)]
pub struct ProfileForm {
    pub name: TextEdit,
    pub photo: ImageField,
}

impl ProfileForm {
    pub fn new(account: &Account) -> Self {
        Self { name: TextEdit::new(account.name.clone()), photo: ImageField::new(account.avatar.clone()) }
    }
}

/// An image to upload with a form: what is stored, and what saving changes.
#[derive(Default)]
pub struct ImageField {
    pub stored: Option<String>,
    pub change: ImageChange,
}

#[derive(Default)]
pub enum ImageChange {
    #[default]
    Keep,
    Remove,
    Upload(Vec<u8>, Image),
}

impl ImageField {
    fn new(stored: Option<String>) -> Self {
        Self { stored, change: ImageChange::Keep }
    }

    pub fn has_image(&self) -> bool {
        match self.change {
            ImageChange::Keep => self.stored.is_some(),
            ImageChange::Remove => false,
            ImageChange::Upload(..) => true,
        }
    }
}

pub struct WorkspaceForm {
    pub name: TextEdit,
    pub url_key: TextEdit,
    /// The URL follows the name until someone types one.
    pub url_typed: bool,
    /// The URL the workspace has now: it may keep it, even one that became reserved.
    pub kept_url_key: Option<String>,
    pub color: String,
    pub logo: ImageField,
    /// Email domains that join it, split by commas.
    pub domains: TextEdit,
    pub deleting: bool,
    pub confirm: TextEdit,
    pub not_deleted: Option<String>,
}

impl Default for WorkspaceForm {
    fn default() -> Self {
        Self {
            name: TextEdit::default(),
            url_key: TextEdit::default(),
            url_typed: false,
            kept_url_key: None,
            color: "indigo".to_owned(),
            logo: ImageField::default(),
            domains: TextEdit::default(),
            deleting: false,
            confirm: TextEdit::default(),
            not_deleted: None,
        }
    }
}

impl WorkspaceForm {
    pub fn new(workspace: &Workspace) -> Self {
        Self {
            name: TextEdit::new(workspace.name.clone()),
            url_key: TextEdit::new(workspace.url_key.clone()),
            url_typed: true,
            kept_url_key: Some(workspace.url_key.clone()),
            color: workspace.color.clone(),
            logo: ImageField::new(workspace.icon.clone()),
            domains: TextEdit::new(workspace.join_domains.join(", ")),
            ..Self::default()
        }
    }

    /// The URL suggested by the name; empty while there is no name.
    pub fn name_changed(&mut self) {
        if !self.url_typed {
            let name = &self.name.text;
            let key = if name.trim().is_empty() { String::new() } else { rules::url_key_of(name) };
            self.url_key = TextEdit::new(key);
        }
    }

    pub fn url_changed(&mut self) {
        self.url_typed = !self.url_key.text.is_empty();
    }

    /// What the server would refuse is refused here first, with the same words.
    fn details(&self) -> Result<WorkspaceDetails, &'static str> {
        let name = self.name.text.trim().to_owned();
        let typed = self.url_key.text.trim().to_lowercase();
        let url_key = if typed.is_empty() { rules::url_key_of(&name) } else { typed };
        if !rules::valid_name(&name) {
            return Err(rules::NAME_INVALID);
        }
        if !rules::valid_url_key(&url_key) {
            return Err(rules::URL_KEY_INVALID);
        }
        if rules::reserved_url_key(&url_key) && self.kept_url_key.as_deref() != Some(url_key.as_str()) {
            return Err(rules::URL_KEY_RESERVED);
        }
        let join_domains = rules::domains(&self.domains.text).ok_or(rules::DOMAIN_INVALID)?;
        Ok(WorkspaceDetails { name, url_key, color: self.color.clone(), join_domains })
    }
}

/// The storage settings that are typed, by their key in the API.
pub const STORAGE_FIELDS: [&str; 6] =
    ["fs_path", "s3_endpoint", "s3_region", "s3_bucket", "s3_access_key_id", "attachment_max_mb"];

#[derive(Default)]
pub struct StorageForm {
    pub loaded: Option<Storage>,
    pub backend: String,
    /// `on`: attachments are downloaded straight from the bucket.
    pub direct_downloads: String,
    pub fields: [TextEdit; 6],
    pub secret: SecretInput,
}

impl StorageForm {
    fn new(storage: Storage) -> Self {
        let value = |key: &str| storage.setting(key).map(|s| s.value.clone()).unwrap_or_default();
        Self {
            backend: value("backend"),
            direct_downloads: value("s3_direct_downloads"),
            fields: STORAGE_FIELDS.map(|key| TextEdit::new(value(key))),
            secret: SecretInput::default(),
            loaded: Some(storage),
        }
    }

    /// The environment variable that decides this setting, if there is one.
    pub fn set_by(&self, key: &str) -> Option<&str> {
        self.loaded.as_ref()?.setting(key)?.set_by.as_deref()
    }

    /// Everything but what the environment decides, and a secret nobody typed.
    fn change(&self) -> StorageChange {
        let mut change = StorageChange::default();
        let free = |key: &str, value: &str| self.set_by(key).is_none().then(|| value.to_owned());
        let [path, endpoint, region, bucket, access_key, attachment_max] = &self.fields;
        change.backend = free("backend", &self.backend);
        change.fs_path = free("fs_path", &path.text);
        change.s3_endpoint = free("s3_endpoint", &endpoint.text);
        change.s3_region = free("s3_region", &region.text);
        change.s3_bucket = free("s3_bucket", &bucket.text);
        change.s3_access_key_id = free("s3_access_key_id", &access_key.text);
        change.attachment_max_mb = free("attachment_max_mb", &attachment_max.text);
        change.s3_direct_downloads = free("s3_direct_downloads", &self.direct_downloads);
        if !self.secret.is_empty() {
            change.s3_secret_access_key = self.secret.expose_secret(|secret| free("s3_secret_access_key", secret));
        }
        change
    }
}

/// The email settings that are typed, by their key in the API.
pub const EMAIL_FIELDS: [&str; 4] = ["smtp_host", "smtp_port", "smtp_username", "smtp_from"];

#[derive(Default)]
pub struct EmailForm {
    pub loaded: Option<Email>,
    /// `starttls`, `tls` or `none`.
    pub security: String,
    pub fields: [TextEdit; 4],
    pub password: SecretInput,
}

impl EmailForm {
    fn new(email: Email) -> Self {
        let value = |key: &str| email.setting(key).map(|s| s.value.clone()).unwrap_or_default();
        Self {
            security: value("smtp_security"),
            fields: EMAIL_FIELDS.map(|key| TextEdit::new(value(key))),
            password: SecretInput::default(),
            loaded: Some(email),
        }
    }

    /// The environment variable that decides this setting, if there is one.
    pub fn set_by(&self, key: &str) -> Option<&str> {
        self.loaded.as_ref()?.setting(key)?.set_by.as_deref()
    }

    /// Everything but what the environment decides, and a password nobody typed.
    fn change(&self) -> EmailChange {
        let free = |key: &str, value: &str| self.set_by(key).is_none().then(|| value.trim().to_owned());
        let [host, port, username, from] = &self.fields;
        EmailChange {
            smtp_host: free("smtp_host", &host.text),
            smtp_port: free("smtp_port", &port.text),
            smtp_security: free("smtp_security", &self.security),
            smtp_username: free("smtp_username", &username.text),
            smtp_password: self.password.expose_secret(|password| free("smtp_password", password)),
            smtp_from: free("smtp_from", &from.text),
        }
    }
}

/// Which form an image belongs to.
#[derive(Clone, Copy)]
pub enum Picture {
    Photo,
    Logo,
}

impl State {
    pub fn submit_login(&mut self, tx: &mut Tx) {
        if self.busy {
            return;
        }
        self.login.away = None;
        #[cfg(not(target_arch = "wasm32"))]
        if !self.take_typed_server() {
            return self.refuse_login("server", t!("forms.enter-server"), tx);
        }
        let credentials = Credentials {
            email: self.login.email.text.trim().to_owned(),
            password: self.login.password.expose_secret(str::to_owned),
            code: self.login.typed_code(),
        };
        if credentials.email.is_empty() || credentials.password.is_empty() {
            let field = if credentials.email.is_empty() { "email" } else { "password" };
            self.refuse_login(field, t!("forms.enter-email-password"), tx);
            // Or one of the buttons, for who came here from the address.
            #[cfg(not(target_arch = "wasm32"))]
            self.find_server();
            return;
        }
        self.open_session("/api/v1/session", &credentials);
    }

    /// Sends a link to choose a new password, if the email has an account: the answer does not say.
    pub fn submit_forgot(&mut self, tx: &mut Tx) {
        if self.busy {
            return;
        }
        let email = self.login.email.text.trim().to_lowercase();
        if !rules::valid_email(&email) {
            return self.refuse_login("email", rules::EMAIL_INVALID, tx);
        }
        self.busy = true;
        self.login.error = None;
        self.login.invalid = None;
        let body = Body::json(&PasswordResetRequest { email: email.clone() });
        self.client.send(request("POST", "/api/v1/password-resets", body), move |s, sent: Reply, _| {
            s.busy = false;
            match sent {
                Ok(_) => s.login.sent = Some(email),
                Err(failure) => s.login.error = Some(failure.message),
            }
        });
    }

    pub fn submit_sign_up(&mut self, tx: &mut Tx) {
        if self.busy {
            return;
        }
        let name = self.login.name.text.trim().to_owned();
        let email = self.login.email.text.trim().to_lowercase();
        if !rules::valid_name(&name) {
            return self.refuse_login("name", rules::NAME_INVALID, tx);
        }
        if !rules::valid_email(&email) {
            return self.refuse_login("email", rules::EMAIL_INVALID, tx);
        }
        self.busy = true;
        self.login.error = None;
        self.login.invalid = None;
        let language = Some(crate::i18n::current().to_owned());
        let body = Body::json(&NewSignUp { name, email: email.clone(), language });
        self.client.send(request("POST", "/api/v1/sign-ups", body), move |s, sent: Reply, _| {
            s.busy = false;
            match sent {
                Ok(_) => s.login.sent = Some(email),
                Err(failure) => s.login.error = Some(failure.message),
            }
        });
    }

    /// Makes the account of the link with the password chosen, which signs in.
    pub fn submit_confirm(&mut self, tx: &mut Tx) {
        let Route::ConfirmSignUp(token) = &self.route else { return };
        self.choose_password(&format!("/api/v1/sign-ups/{token}"), tx);
    }

    pub fn load_link(&mut self) {
        self.login.link = None;
        self.login.error = None;
        self.login.invalid = None;
        self.login.forget_secrets();
        self.get(LINK, |s, found: Result<PendingLink, Failure>, tx| {
            if s.route == Route::LinkAccount {
                if found.as_ref().is_ok_and(|link| link.asks_password) {
                    tx.focus_when_shown("password", false);
                }
                s.login.link = Some(found.map_err(|failure| failure.message));
            }
        });
    }

    /// Links the account, and signs in.
    pub fn accept_link(&mut self, _: &mut Tx) {
        let Some(Ok(link)) = &self.login.link else { return };
        let password = link.asks_password.then(|| self.login.password.expose_secret(str::to_owned));
        self.answer_link("POST", Body::json(&LinkAnswer { password, code: self.login.typed_code() }));
    }

    pub fn refuse_link(&mut self, _: &mut Tx) {
        self.answer_link("DELETE", Body::None);
    }

    fn answer_link(&mut self, method: &'static str, body: Body) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.login.error = None;
        // Not `change`: nobody is signed in yet, and a 401 is a wrong password.
        self.client.call(request(method, LINK, body), |s, there: Result<GoTo, Failure>, tx| {
            s.busy = false;
            // The page is left, for the app to start with the new session or for the desktop app that waits.
            let left = there
                .and_then(|to| crate::preference::leave(&to.url, tx).map_err(|message| Failure { status: 0, message }));
            if let Err(failure) = left {
                s.login.refused(failure, tx);
            }
        });
    }

    fn reset_token(&self) -> Option<String> {
        match &self.route {
            Route::ResetPassword(token) => Some(token.clone()),
            _ => None,
        }
    }

    pub fn load_reset(&mut self) {
        self.login.reset = None;
        self.login.error = None;
        self.login.invalid = None;
        self.login.forget_secrets();
        let Some(token) = self.reset_token() else { return };
        self.get(&format!("/api/v1/password-resets/{token}"), move |s, found: Result<PasswordReset, Failure>, tx| {
            if s.reset_token().as_ref() == Some(&token) {
                if found.as_ref().is_ok_and(|reset| reset.two_factor) {
                    s.login.code = Some(TextEdit::default());
                }
                s.login.reset = Some(found.map(|reset| reset.email).map_err(|failure| failure.message));
                tx.focus_when_shown("new-password", false);
            }
        });
    }

    /// Sets the new password, which signs in.
    pub fn submit_reset(&mut self, tx: &mut Tx) {
        let Some(token) = self.reset_token() else { return };
        self.choose_password(&format!("/api/v1/password-resets/{token}"), tx);
    }

    /// Sends the password typed to what a link of an email opened, which signs in.
    fn choose_password(&mut self, path: &str, tx: &mut Tx) {
        if self.busy {
            return;
        }
        let password = self.login.password.expose_secret(str::to_owned);
        if !rules::valid_password(&password) {
            return self.refuse_login("new-password", rules::PASSWORD_INVALID, tx);
        }
        self.busy = true;
        self.login.error = None;
        self.login.invalid = None;
        let body = Body::json(&NewPassword { password, code: self.login.typed_code() });
        self.client.sign_in(request("PUT", path, body), |s, reply: Reply, tx| {
            s.busy = false;
            let account = reply.and_then(|body| {
                serde_json::from_slice::<Account>(&body)
                    .map_err(|_| Failure { status: 0, message: t!("forms.something-wrong").to_owned() })
            });
            match account {
                Ok(account) => {
                    s.login.forget_secrets();
                    s.set_account(account);
                    s.go(Route::Issues, tx);
                }
                // The new password stays, to send again.
                Err(failure) if s.login.code.is_some() || failure.status == 428 => s.login.refused(failure, tx),
                Err(failure) => s.login.error = Some(failure.message),
            }
        });
    }

    pub fn load_email(&mut self) {
        self.change(request("GET", "/api/v1/admin/email", Body::None), |s, email, _| match email {
            Ok(email) => s.email = EmailForm::new(email),
            Err(failure) => s.fail(failure.message),
        });
    }

    pub fn save_email(&mut self, _: &mut Tx) {
        let body = Body::json(&self.email.change());
        self.change(request("PUT", "/api/v1/admin/email", body), |s, saved: Result<Email, Failure>, _| match saved {
            Ok(email) => {
                let words = if email.configured { t!("forms.email-saved") } else { t!("forms.email-off") };
                s.email = EmailForm::new(email);
                s.done(words);
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    /// What is wrong with a field of the login screens: said beside it, and the focus goes back to it.
    fn refuse_login(&mut self, field: &'static str, words: &str, tx: &mut Tx) {
        self.login.error = Some(words.to_owned());
        self.login.invalid = Some(field);
        tx.focus(field, true);
    }

    fn open_session(&mut self, path: &'static str, proof: &impl serde::Serialize) {
        self.busy = true;
        self.login.error = None;
        self.login.invalid = None;
        self.client.sign_in(request("POST", path, Body::json(proof)), |s, reply: Reply, tx| {
            s.busy = false;
            let account = reply.and_then(|body| {
                serde_json::from_slice(&body)
                    .map_err(|_| Failure { status: 0, message: t!("forms.something-wrong").to_owned() })
            });
            match account {
                Ok(account) => s.sign_in(account, tx),
                Err(failure) => s.login.refused(failure, tx),
            }
        });
    }

    /// Whether the server is the one typed: what it said of its providers is about another one otherwise.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn at_typed_server(&self) -> bool {
        crate::client::server_url(&self.login.server.text).unwrap_or_default() == self.client.session.server
    }

    /// Asks the server typed for its providers.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn find_server(&mut self) {
        if self.take_typed_server() && self.instance.is_none() {
            self.load_instance();
        }
    }

    /// `false`: what is typed is no address.
    #[cfg(not(target_arch = "wasm32"))]
    fn take_typed_server(&mut self) -> bool {
        let Some(server) = crate::client::server_url(&self.login.server.text) else { return false };
        if server != self.client.session.server {
            // The token is for the server it came from, and no other.
            self.client.session = crate::client::Session { server, token: None };
            self.instance = None;
            self.login.away = None;
        }
        true
    }

    /// Leaves for the provider, in this tab: the browser comes back signed in.
    #[cfg(target_arch = "wasm32")]
    pub fn sign_in_with(&mut self, provider: &str, tx: &mut Tx) {
        if let Err(e) = tx.open_url_same_tab(&self.provider_start(provider)) {
            self.login.error = Some(t!("forms.provider-cannot-open", e = e));
        }
    }

    /// Where the browser starts a sign-in with a provider, and the page it comes back to.
    #[cfg(target_arch = "wasm32")]
    pub fn provider_start(&self, provider: &str) -> String {
        let next = self.login.next.as_deref().map(|next| format!("?next={}", crate::route::encode(next)));
        format!("/auth/start/{provider}{}", next.unwrap_or_default())
    }

    /// Opens the provider in the system's browser, and waits for what it brings back.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn sign_in_with(&mut self, provider: &str, tx: &mut Tx) {
        use crate::client::{Back, Door};

        self.login.error = None;
        let opened = Door::open().map_err(|e| e.to_string()).and_then(|door| {
            let url = format!("{}{}", self.client.session.server, door.path(provider));
            tx.open_url(&url).map(|()| door).map_err(|e| e.to_string())
        });
        let door = match opened {
            Ok(door) => door,
            Err(e) => {
                self.login.error = Some(t!("forms.browser-cannot-open", e = e));
                return;
            }
        };
        let away = std::sync::Arc::new(());
        let wanted = std::sync::Arc::downgrade(&away);
        self.login.away = Some(away);
        let mine = wanted.clone();
        let wait = move || {
            let back = door.wait(&wanted);
            (door, back)
        };
        self.client.run(wait, move |s, (door, back), _| {
            if mine.strong_count() == 0 {
                return;
            }
            s.login.away = None;
            match back {
                Some(Back::Code(code)) => s.open_session("/api/v1/session/code", &door.key(code)),
                Some(Back::Problem(problem)) => s.refuse_sign_in(&problem),
                None => s.refuse_sign_in("expired"),
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn refuse_sign_in(&mut self, problem: &str) {
        let words = rules::sign_in_problem(problem).or_else(|| rules::sign_in_problem("failed"));
        self.login.error = words.map(str::to_owned);
        self.login.invalid = None;
    }

    pub fn save_profile(&mut self, _: &mut Tx) {
        let name = self.profile.name.text.trim().to_owned();
        if !rules::valid_name(&name) {
            self.fail(rules::NAME_INVALID);
            return;
        }
        self.change(request("PATCH", "/api/v1/me", Body::json(&Profile { name })), |s, saved, tx| {
            let Some(account) = s.saved(saved) else { return };
            let image = image_request(&mut s.profile.photo, "/api/v1/me/avatar");
            s.after_image(image, account, Route::Profile, tx, |s, stored, _| {
                s.fill_profile();
                if stored {
                    s.done(t!("forms.profile-saved"));
                } else {
                    s.fail(t!("forms.photo-not-stored"));
                }
            });
        });
    }

    pub fn set_email_notifications(&mut self, choice: EmailNotifications) {
        let body = Body::json(&Preferences { email_notifications: Some(choice), ..Preferences::default() });
        self.change(request("PATCH", "/api/v1/me/preferences", body), |s, saved, _| {
            let Some(account) = s.saved(saved) else { return };
            s.set_account(account);
            s.done(t!("forms.email-notifications-saved"));
        });
    }

    /// `""` follows the system again.
    pub fn set_language(&mut self, id: &str) {
        let body = Body::json(&Preferences { language: Some(id.to_owned()), ..Preferences::default() });
        self.change(request("PATCH", "/api/v1/me/preferences", body), |s, saved, _| {
            let Some(account) = s.saved(saved) else { return };
            s.set_account(account);
            s.done(t!("forms.language-saved"));
        });
    }

    pub fn save_workspace(&mut self, _: &mut Tx) {
        let details = match self.workspace.details() {
            Ok(details) => details,
            Err(message) => return self.fail(message),
        };
        let Route::Workspace(id) = self.route.clone() else {
            self.change(request("POST", "/api/v1/workspaces", Body::json(&details)), |s, saved, tx| {
                let Some(account) = s.saved(saved) else { return };
                // A new workspace is the current one.
                let id = account.current_workspace.clone().unwrap_or_default();
                let image = image_request(&mut s.workspace.logo, &format!("/api/v1/workspaces/{id}/icon"));
                s.after_image(image, account, Route::NewWorkspace, tx, move |s, stored, tx| {
                    if stored {
                        s.go(Route::Workspaces, tx);
                        s.done(t!("forms.workspace-created"));
                    } else {
                        s.go(Route::Workspace(id), tx);
                        s.fail(logo_failed());
                    }
                });
            });
            return;
        };
        let path = format!("/api/v1/workspaces/{id}");
        self.change(request("PATCH", &path, Body::json(&details)), move |s, saved, tx| {
            let Some(account) = s.saved(saved) else { return };
            let image = image_request(&mut s.workspace.logo, &format!("{path}/icon"));
            s.after_image(image, account, Route::Workspace(id), tx, |s, stored, _| {
                s.fill_workspace();
                if stored {
                    s.done(t!("forms.workspace-saved"));
                } else {
                    s.fail(logo_failed());
                }
            });
        });
    }

    /// The account a change gave back, or `None` after showing why there is none.
    fn saved(&mut self, saved: Result<Account, Failure>) -> Option<Account> {
        saved.map_err(|failure| self.fail(failure.message)).ok()
    }

    /// Sends the image of a form whose fields are saved. `then` learns whether it was stored, and
    /// only runs if the person is still on `route`.
    fn after_image(
        &mut self,
        image: Option<Request>,
        account: Account,
        route: Route,
        tx: &mut Tx,
        then: impl FnOnce(&mut Self, bool, &mut Tx) + Send + 'static,
    ) {
        self.set_account(account);
        if self.route != route {
            return;
        }
        let Some(image) = image else { return then(self, true, tx) };
        self.change(image, move |s, saved: Result<Account, Failure>, tx| {
            let stored = saved.map(|account| s.set_account(account)).is_ok();
            if s.route == route {
                then(s, stored, tx);
            }
        });
    }

    pub fn ask_to_delete(&mut self, _: &mut Tx) {
        self.workspace.deleting = true;
        self.workspace.confirm = TextEdit::default();
    }

    pub fn delete_workspace(&mut self, _: &mut Tx) {
        let Route::Workspace(id) = self.route.clone() else { return };
        let confirm = self.workspace.confirm.text.trim().to_owned();
        self.workspace.deleting = false;
        let body = Body::json(&DeleteWorkspace { confirm });
        self.change(
            request("DELETE", &format!("/api/v1/workspaces/{id}"), body),
            move |s, deleted, tx| match deleted {
                Ok(account) => {
                    s.set_account(account);
                    if s.route == Route::Workspace(id) {
                        s.go(Route::Workspaces, tx);
                        s.done(t!("forms.workspace-deleted"));
                    }
                }
                Err(failure) => s.workspace.not_deleted = Some(failure.message),
            },
        );
    }

    pub fn load_storage(&mut self) {
        self.change(request("GET", "/api/v1/admin/storage", Body::None), |s, storage, _| match storage {
            Ok(storage) => s.storage = StorageForm::new(storage),
            Err(failure) => s.fail(failure.message),
        });
    }

    pub fn save_storage(&mut self, _: &mut Tx) {
        let body = Body::json(&self.storage.change());
        self.change(request("PUT", "/api/v1/admin/storage", body), |s, saved: Result<StorageSaved, Failure>, _| {
            match saved {
                Ok(saved) => {
                    s.storage = StorageForm::new(saved.storage);
                    s.done(match saved.copied {
                        0 => t!("forms.storage-saved").to_owned(),
                        n => tn!("forms.storage-saved-copied", usize::try_from(n).unwrap_or(usize::MAX)),
                    });
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn image_field(&mut self, picture: Picture) -> &mut ImageField {
        match picture {
            Picture::Photo => &mut self.profile.photo,
            Picture::Logo => &mut self.workspace.logo,
        }
    }

    pub fn pick_image(&mut self, picture: Picture, tx: &mut Tx) {
        let options = FileDialogOptions::new()
            .filter(t!("forms.images"), &["png", "jpg", "jpeg", "webp", "gif"])
            .add_to_recent(false);
        tx.pick_file(options, move |s: &mut Self, picked: FileHandleResult, _| {
            let file = match picked {
                Ok(Some(file)) => file,
                Ok(None) => return,
                Err(e) => return s.fail(t!("forms.file-cannot-open", e = e)),
            };
            // Before reading it: a video would fill the memory.
            if file.size().is_some_and(|size| size > rules::IMAGE_MAX as u64) {
                return s.fail(rules::IMAGE_TOO_BIG);
            }
            let route = s.route.clone();
            s.client.read(file, move |s, data, _| {
                if s.route == route {
                    s.set_image(picture, data);
                }
            });
        });
    }

    fn set_image(&mut self, picture: Picture, data: std::io::Result<Vec<u8>>) {
        let data = match data {
            Ok(data) => data,
            Err(e) => return self.fail(t!("forms.file-cannot-read", e = e)),
        };
        if let Err(message) = rules::check_image(&data) {
            return self.fail(message);
        }
        let Some(image) = self.images.cache.as_ref().map(|cache| cache.load(data.clone())) else { return };
        self.notice = None;
        self.image_field(picture).change = ImageChange::Upload(data, image);
    }

    pub fn remove_image(&mut self, picture: Picture) {
        let field = self.image_field(picture);
        field.change = if field.stored.is_some() { ImageChange::Remove } else { ImageChange::Keep };
    }
}

fn logo_failed() -> &'static str {
    t!("forms.logo-not-stored")
}

fn image_request(field: &mut ImageField, path: &str) -> Option<Request> {
    match std::mem::take(&mut field.change) {
        ImageChange::Keep => None,
        ImageChange::Remove => Some(request("DELETE", path, Body::None)),
        ImageChange::Upload(data, _) => Some(request("PUT", path, Body::Bytes(data))),
    }
}
