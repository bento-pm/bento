//! Who is in the current workspace, who is asked to join, and the page an invitation's link opens.

use bento_api::{
    Account, Credentials, Invitation, InvitationCreated, InvitationPreview, Member, MemberPermissions, NewInvitation,
    Role, RoleChange, SignUp, rules,
};
use rune::{Align, Autofill, El, HasPopup, LiveRegion, SecretInput, TextEdit, Tx, col, el, icon, row, spacer};
use rune_kit::SelectOption;

use crate::client::{Body, Failure, Reply};
use crate::icons;
use crate::login::{labelled, tall_field};
use crate::route::Route;
use crate::settings::{Page, actions};
use crate::state::{State, request};
use crate::theme::{HAIRLINE, LARGE, MINI, SECTION, Theme, UI, UI_MEDIUM, radius};
use crate::ui::{
    Tone, button, button_box, card, field, label, link, locked_field, photo, pill, section, select_look, small_button,
    tick,
};

#[derive(Default)]
pub struct Members {
    /// `None` until the server answers.
    pub list: Option<Vec<Member>>,
    pub invitations: Vec<Invitation>,
    pub error: Option<String>,
    /// The invite dialog, while it is open.
    pub dialog: Option<InviteForm>,
    pub page: InvitePage,
}

pub struct InviteForm {
    pub email: TextEdit,
    pub role: Role,
    /// Ids of the teams they join. A guest joins only these.
    pub teams: Vec<String>,
    /// The link to send, once made: the server gives it only once.
    pub link: Option<String>,
    pub error: Option<String>,
}

/// What `/invite/{token}` shows.
#[derive(Default)]
pub struct InvitePage {
    /// `None` until the server answers; the error says why the link does not work.
    pub preview: Option<Result<InvitationPreview, String>>,
    pub name: TextEdit,
    pub password: SecretInput,
    pub error: Option<String>,
}

fn role_id(role: Role) -> &'static str {
    match role {
        Role::Owner => "owner",
        Role::Admin => "admin",
        Role::Member => "member",
        Role::Guest => "guest",
    }
}

fn role_of(id: &str) -> Role {
    Role::ALL.into_iter().find(|role| role_id(*role) == id).unwrap_or(Role::Member)
}

pub(crate) fn role_name(role: Role) -> &'static str {
    match role {
        Role::Owner => t!("common.owner"),
        Role::Admin => t!("common.admin"),
        Role::Member => t!("common.member"),
        Role::Guest => t!("common.guest"),
    }
}

fn role_help(role: Role) -> &'static str {
    match role {
        Role::Owner => t!("members.role-owner-help"),
        Role::Admin => t!("members.role-admin-help"),
        Role::Member => t!("members.role-member-help"),
        Role::Guest => t!("members.role-guest-help"),
    }
}

impl State {
    fn members_path(&self) -> Option<String> {
        Some(format!("{}/members", self.workspace_path()?))
    }

    fn invitations_path(&self) -> Option<String> {
        Some(format!("{}/invitations", self.workspace_path()?))
    }

    fn administers(&self) -> bool {
        self.account().and_then(Account::current).is_some_and(bento_api::Workspace::is_admin)
    }

    pub fn load_members(&mut self) {
        self.members.error = None;
        let Some(path) = self.members_path() else { return };
        self.get(&path, |s, list: Result<Vec<Member>, Failure>, _| s.got_members(list));
        if !self.administers() {
            self.members.invitations.clear();
            return;
        }
        let Some(path) = self.invitations_path() else { return };
        self.get(&path, |s, list: Result<Vec<Invitation>, Failure>, _| {
            if let Ok(list) = list {
                s.members.invitations = list;
            }
        });
    }

    fn got_members(&mut self, list: Result<Vec<Member>, Failure>) {
        if self.route != Route::Members {
            return;
        }
        match list {
            Ok(list) => {
                self.load_images(list.iter().filter_map(|m| m.avatar.clone()).collect());
                self.members.list = Some(list);
            }
            Err(failure) => self.fail(failure.message),
        }
    }

    fn set_role(&mut self, member: String, role: Role) {
        let Some(path) = self.members_path() else { return };
        let body = Body::json(&RoleChange { role });
        self.change(
            request("PATCH", &format!("{path}/{member}"), body),
            |s, saved: Result<Vec<Member>, Failure>, _| {
                s.got_members(saved);
                // Their own role may have changed what they may do.
                s.load();
            },
        );
    }

    fn set_create_agents(&mut self, member: String, on: bool) {
        let Some(path) = self.members_path() else { return };
        let body = Body::json(&MemberPermissions { create_agents: on });
        let then = move |s: &mut State, saved: Result<Vec<Member>, Failure>, _: &mut Tx| {
            let ok = saved.is_ok();
            s.got_members(saved);
            if ok {
                s.done(if on { t!("members.agents-on") } else { t!("members.agents-off") });
            }
        };
        self.change(request("PUT", &format!("{path}/{member}/permissions"), body), then);
    }

    fn remove_member(&mut self, member: String, name: String) {
        let Some(path) = self.members_path() else { return };
        let then = move |s: &mut State, saved: Result<Vec<Member>, Failure>, _: &mut Tx| {
            let ok = saved.is_ok();
            s.got_members(saved);
            if ok {
                s.done(t!("members.removed", name = name));
            }
        };
        self.change(request("DELETE", &format!("{path}/{member}"), Body::None), then);
    }

    fn leave_workspace(&mut self, _: &mut Tx) {
        let Some(path) = self.workspace_path() else { return };
        self.change(request("DELETE", &format!("{path}/membership"), Body::None), |s, saved, tx| match saved {
            Ok(account) => {
                s.set_account(account);
                s.go(Route::Workspaces, tx);
                s.done(t!("members.left"));
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn open_invite(&mut self, _: &mut Tx) {
        let form =
            InviteForm { email: TextEdit::default(), role: Role::Member, teams: Vec::new(), link: None, error: None };
        self.members.dialog = Some(form);
    }

    fn send_invite(&mut self, _: &mut Tx) {
        let Some(form) = &mut self.members.dialog else { return };
        let email = form.email.text.trim().to_lowercase();
        let error = if !rules::valid_email(&email) {
            Some(rules::EMAIL_INVALID)
        } else if form.role == Role::Guest && form.teams.is_empty() {
            Some(t!("members.guest-needs-team"))
        } else {
            None
        };
        form.error = error.map(str::to_owned);
        if error.is_some() {
            return;
        }
        let teams = if form.role == Role::Guest { form.teams.clone() } else { Vec::new() };
        let body = Body::json(&NewInvitation { email, role: form.role, teams });
        let Some(path) = self.invitations_path() else { return };
        self.change(request("POST", &path, body), |s, made: Result<InvitationCreated, Failure>, _| {
            let Some(form) = &mut s.members.dialog else { return };
            match made {
                Ok(made) => {
                    form.link = Some(made.link);
                    s.members.invitations.retain(|i| i.email != made.invitation.email);
                    s.members.invitations.insert(0, made.invitation);
                }
                Err(failure) => form.error = Some(failure.message),
            }
        });
    }

    fn revoke(&mut self, invitation: String) {
        let Some(path) = self.invitations_path() else { return };
        let request = request("DELETE", &format!("{path}/{invitation}"), Body::None);
        self.change(request, |s, saved: Result<Vec<Invitation>, Failure>, _| match saved {
            Ok(list) => {
                s.members.invitations = list;
                s.done(t!("members.revoked"));
            }
            Err(failure) => s.fail(failure.message),
        });
    }

    fn token(&self) -> Option<String> {
        let Route::Invite(token) = &self.route else { return None };
        Some(token.clone())
    }

    pub fn load_invitation(&mut self) {
        self.members.page = InvitePage::default();
        let Some(token) = self.token() else { return };
        let path = format!("/api/v1/invitations/{token}");
        self.get(&path, move |s, found: Result<InvitationPreview, Failure>, _| {
            if s.token().as_ref() == Some(&token) {
                s.members.page.preview = Some(found.map_err(|failure| failure.message));
            }
        });
    }

    /// Signed in with the email it was sent to.
    fn accept_invitation(&mut self, _: &mut Tx) {
        let Some(token) = self.token() else { return };
        self.busy = true;
        let path = format!("/api/v1/invitations/{token}/acceptance");
        self.client.call(request("PUT", &path, Body::None), |s, joined: Result<Account, Failure>, tx| {
            s.busy = false;
            match joined {
                Ok(account) => {
                    s.set_account(account);
                    s.go(Route::Issues, tx);
                }
                Err(failure) => s.members.page.error = Some(failure.message),
            }
        });
    }

    /// Opens a session, then joins: with a new account, or with the password of theirs.
    fn join_signed_out(&mut self, _: &mut Tx) {
        let (Some(token), Some(Ok(preview))) = (self.token(), &self.members.page.preview) else { return };
        let page = &self.members.page;
        let password = page.password.expose_secret(str::to_owned);
        let (path, body, new) = if preview.has_account {
            let credentials = Credentials { email: preview.email.clone(), password, code: self.login.typed_code() };
            ("/api/v1/session".to_owned(), Body::json(&credentials), false)
        } else {
            let name = page.name.text.trim().to_owned();
            let problem = if !rules::valid_name(&name) {
                Some(rules::NAME_INVALID)
            } else if !rules::valid_password(&password) {
                Some(rules::PASSWORD_INVALID)
            } else {
                None
            };
            if let Some(problem) = problem {
                self.members.page.error = Some(problem.to_owned());
                return;
            }
            (format!("/api/v1/invitations/{token}/account"), Body::json(&SignUp { name, password }), true)
        };
        self.busy = true;
        self.members.page.error = None;
        self.client.sign_in(request("POST", &path, body), move |s, reply: Reply, tx| {
            s.busy = false;
            let account = reply.and_then(|body| {
                serde_json::from_slice::<Account>(&body)
                    .map_err(|_| Failure { status: 0, message: t!("members.went-wrong").to_owned() })
            });
            match account {
                Ok(account) if new => {
                    s.set_account(account);
                    s.go(Route::Issues, tx);
                }
                Ok(account) => {
                    s.set_account(account);
                    s.accept_invitation(tx);
                }
                Err(failure) => {
                    s.login.refused(failure, tx);
                    s.members.page.error = s.login.error.take();
                    if s.login.code.is_none() {
                        s.members.page.password.clear();
                    }
                }
            }
        });
    }
}

impl Page<'_> {
    pub fn members(&mut self) -> El {
        let t = self.t;
        let Some(list) = self.s.members.list.clone() else {
            return label(t!("members.loading"), UI, t.text_secondary).role("status");
        };
        let rows: Vec<El> = list.iter().map(|member| self.member_row(member)).collect();
        let mut page = col().child(card(t, rows));
        if !self.s.members.invitations.is_empty() {
            let rows = self.s.members.invitations.iter().map(|invitation| self.invitation_row(invitation));
            page = page.child(section(t, t!("members.pending"), false)).child(card(t, rows));
        }
        if let Some(form) = &self.s.members.dialog {
            let dialog = self.invite_dialog(form);
            self.layer.push(dialog);
        }
        page
    }

    /// The button at the top of the page.
    pub fn invite_button(&self) -> El {
        let t = self.t;
        button_box(t, Tone::Primary, true)
            .key("invite")
            .h(28.0)
            .px(12.0)
            .radius(radius::CONTROL)
            .has_popup(HasPopup::Dialog)
            .child(icon(&icons::PLUS, 16.0).color(t.primary_text))
            .child(label(t!("members.invite-people"), UI_MEDIUM, t.primary_text))
            .label(t!("members.invite-people"))
            .on_press(State::open_invite)
    }

    fn member_row(&mut self, member: &Member) -> El {
        let (t, busy) = (self.t, self.s.busy);
        let Some(me) = self.account.current() else { return el() };
        let is_me = member.user == self.account.id;
        let image = member.avatar.as_deref().and_then(|path| self.s.images.get(path));
        let name = if is_me { t!("members.you", name = member.name) } else { member.name.clone() };
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(name.clone(), UI_MEDIUM, t.text).truncate())
            .child(label(member.email.clone(), UI, t.text_secondary).truncate());
        // On a phone the controls go below, where they fit.
        let compact = crate::ui::compact();
        let who = row().gap(12.0).center_y().min_w(0.0).child(photo(&member.name, image)).child(words);
        let mut line = row().gap(if compact { 8.0 } else { 12.0 }).center_y();
        // Only an owner touches an owner.
        let may_change = me.is_admin() && (member.role != Role::Owner || me.is_owner());
        if may_change {
            let roles = Role::ALL.into_iter().filter(|role| *role != Role::Owner || me.is_owner());
            let options: Vec<SelectOption> =
                roles.map(|role| SelectOption::new(role_id(role), role_name(role))).collect();
            let id = member.id.clone();
            let select = self
                .select(
                    &format!("role-{}", member.id),
                    &t!("members.role-of", name = member.name),
                    &options,
                    role_id(member.role),
                    busy,
                )
                .width(120.0)
                .on_choose(move |s: &mut State, choice, _: &mut Tx| s.set_role(id.clone(), role_of(choice)))
                .build(&t.kit, self.layer);
            line = line.child(select_look(t, select));
        } else {
            line = line.child(pill(t, role_name(member.role)));
        }
        // Admins and owners always may; for the others, the admins say.
        if me.is_admin() && matches!(member.role, Role::Member | Role::Guest) {
            let (id, on) = (member.id.clone(), member.create_agents);
            let toggle = row()
                .key(format!("create-agents-{}", member.id))
                .h(32.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(radius::CONTROL)
                .hover_fill(t.translucent)
                .role("checkbox")
                .checked(on)
                .label(t!("members.makes-agents-of", name = member.name))
                .disabled(busy)
                .child(tick(t, on))
                .child(label(t!("members.makes-agents"), UI, t.text));
            line = line.child(if busy {
                toggle
            } else {
                toggle.on_press(move |s: &mut State| s.set_create_agents(id.clone(), !on))
            });
        }
        let action = if is_me {
            Some(small_button(t, t!("members.leave"), Tone::Ghost).key("leave").on_press(State::leave_workspace))
        } else if may_change {
            let (id, who) = (member.id.clone(), member.name.clone());
            let remove = small_button(t, t!("common.remove"), Tone::Ghost).key(format!("remove-{}", member.id));
            Some(remove.label(t!("members.remove-of", name = member.name)).on_press(move |s: &mut State| {
                s.remove_member(id.clone(), who.clone());
            }))
        } else {
            None
        };
        let line = line.children(action.map(|action| if busy { action.disabled(true) } else { action }));
        let frame = if compact { col() } else { row().center_y() };
        let frame = frame.key(format!("member-{}", member.id)).w_full().min_h(60.0).py(12.0).px(16.0).gap(12.0);
        frame.child(if compact { who.w_full() } else { who.grow(1.0) }).child(line)
    }

    fn invitation_row(&self, invitation: &Invitation) -> El {
        let t = self.t;
        let expires = invitation.expires_at.get(..10).unwrap_or_default();
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(invitation.email.clone(), UI_MEDIUM, t.text).truncate())
            .child(
                label(
                    match &invitation.invited_by {
                        Some(name) => t!("members.invited-by-expires", name = name, expires = expires),
                        None => t!("members.expires", expires = expires),
                    },
                    UI,
                    t.text_secondary,
                )
                .truncate(),
            );
        let id = invitation.id.clone();
        let revoke = small_button(t, t!("members.revoke"), Tone::Ghost)
            .key(format!("revoke-{}", invitation.id))
            .label(t!("members.revoke-of", email = invitation.email));
        let revoke = if self.s.busy {
            revoke.disabled(true)
        } else {
            revoke.on_press(move |s: &mut State| s.revoke(id.clone()))
        };
        row()
            .key(format!("invitation-{}", invitation.id))
            .w_full()
            .min_h(60.0)
            .py(12.0)
            .px(16.0)
            .gap(12.0)
            .center_y()
            .child(el().size(28.0, 28.0).radius(14.0).border(HAIRLINE, t.border_solid).border_dash(2.0, 2.0))
            .child(words)
            .child(pill(t, role_name(invitation.role)))
            .child(revoke)
    }

    fn invite_dialog(&self, form: &InviteForm) -> El {
        let t = self.t;
        let close = |s: &mut State| s.members.dialog = None;
        let mut panel = col()
            .w(460.0_f32.min(self.window.0 - 32.0))
            .padding(20.0)
            .gap(16.0)
            .radius(radius::DIALOG)
            .fill(t.raised)
            .border(HAIRLINE, t.border_solid)
            .role("dialog")
            .label(t!("members.invite-people"))
            .modal(true, close)
            .focus_return("invite")
            .child(label(t!("members.invite-people"), SECTION, t.title).role("heading").level(2));
        if let Some(link) = &form.link {
            let copy = link.clone();
            let copy = button(t, t!("members.copy-link"), Tone::Primary, true).key("copy-link").autofocus().on_press(
                move |s: &mut State, tx: &mut Tx| {
                    tx.copy(copy.clone());
                    s.done(t!("members.link-copied"));
                },
            );
            let words = t!("members.send-link", email = form.email.text.trim());
            let done = button(t, t!("common.done"), Tone::Ghost, true).key("invite-done").on_press(close);
            return panel
                .child(label(words, UI, t.text_secondary).wrap())
                .child(locked_field(t, "invite-link", t!("members.invitation-link"), link).w_full())
                .child(actions().mt(0.0).child(done).child(copy))
                .into_dialog(t, self.window);
        }
        let email = field(t, "invite-email", t!("common.email"), &form.email)
            .w_full()
            .required(true)
            .autofill(Autofill::Off)
            .autofocus()
            .placeholder("ann@example.com", t.text_tertiary)
            .on_edit_opt(|s: &mut State| s.members.dialog.as_mut().map(|form| &mut form.email))
            .on_submit(State::send_invite);
        let roles = [Role::Admin, Role::Member, Role::Guest].into_iter().map(|role| {
            let chosen = form.role == role;
            let choice = col()
                .key(format!("invite-role-{}", role_id(role)))
                .grow(1.0)
                .flex_basis(0.0)
                .gap(2.0)
                .padding(10.0)
                .radius(radius::FLOATING)
                .border(HAIRLINE, if chosen { t.focus } else { t.border_solid })
                .hover_border(if chosen { t.focus } else { t.border_solid_hover })
                .role("radio")
                .checked(chosen)
                .label(t!("members.role-choice", role = role_name(role), help = role_help(role)))
                .child(label(role_name(role), UI_MEDIUM, t.text))
                .child(label(role_help(role), MINI, t.text_secondary).wrap());
            choice.on_press(move |s: &mut State| {
                if let Some(form) = &mut s.members.dialog {
                    form.role = role;
                }
            })
        });
        let roles = row().gap(8.0).role("radiogroup").label(t!("members.role")).focus_group().children(roles);
        panel = panel.child(email).child(roles);
        if form.role == Role::Guest {
            let teams = self.s.teams.list.iter().flatten().map(|team| {
                let on = form.teams.contains(&team.id);
                let id = team.id.clone();
                row()
                    .key(format!("invite-team-{}", team.id))
                    .h(32.0)
                    .px(8.0)
                    .gap(8.0)
                    .center_y()
                    .radius(radius::CONTROL)
                    .hover_fill(t.translucent)
                    .role("checkbox")
                    .checked(on)
                    .label(team.name.clone())
                    .child(tick(t, on))
                    .child(label(team.name.clone(), UI, t.text))
                    .child(label(team.key.clone(), MINI, t.text_secondary))
                    .on_press(move |s: &mut State| {
                        let Some(form) = &mut s.members.dialog else { return };
                        if let Some(at) = form.teams.iter().position(|team| *team == id) {
                            form.teams.remove(at);
                        } else {
                            form.teams.push(id.clone());
                        }
                    })
            });
            let teams = col().role("group").label(t!("members.teams")).children(teams);
            panel = panel.child(label(t!("members.teams-they-join"), UI_MEDIUM, t.text)).child(teams);
        }
        if let Some(error) = &form.error {
            panel = panel.child(label(error.clone(), UI, t.danger_text).wrap().role("alert"));
        }
        let cancel = button(t, t!("common.cancel"), Tone::Ghost, true).on_press(close);
        let send = button(t, t!("members.invite"), Tone::Primary, !self.s.busy).key("send-invite");
        let send = if self.s.busy { send } else { send.on_press(State::send_invite) };
        panel.child(actions().mt(0.0).child(cancel).child(send)).into_dialog(t, self.window)
    }
}

trait IntoDialog {
    fn into_dialog(self, t: &Theme, window: (f32, f32)) -> El;
}

impl IntoDialog for El {
    /// Over the page, which darkens.
    fn into_dialog(self, t: &Theme, window: (f32, f32)) -> El {
        el().key("invite-dialog")
            .absolute(crate::ui::origin().0, crate::ui::origin().1)
            .size(window.0, window.1)
            .center()
            .fill(t.overlay)
            .child(t.raise_high(self))
    }
}

/// The page of an invitation's link, signed in or not.
pub fn invite_view(s: &State, t: &Theme) -> El {
    let page = &s.members.page;
    let mut card = col().w(320.0).mt(144.0).gap(16.0);
    let logo = el().size(48.0, 48.0).radius(10.0).role("img").label("Bento").self_center();
    let logo = match if t.dark { &s.images.symbol } else { &s.images.symbol_dark } {
        Some(symbol) => logo.pixels(symbol.pixels()),
        None => logo,
    };
    card = card.child(logo);
    let heading = |words: String| label(words, LARGE, t.text).role("heading").level(1).self_center().mt(16.0);
    let words = |words: String| label(words, UI, t.text_secondary).wrap().align(Align::Center);
    let preview = match &page.preview {
        None => return center(t, card.child(words(t!("members.opening").to_owned()).role("status"))),
        Some(Err(problem)) => {
            let home = link(button(t, t!("members.go-to-bento"), Tone::Secondary, true).self_center(), Route::Issues);
            let card = card.child(heading(t!("members.link-broken").to_owned())).child(words(problem.clone()));
            return center(t, card.child(home));
        }
        Some(Ok(preview)) => preview,
    };
    let role = role_name(preview.role).to_lowercase();
    card = card.child(heading(t!("members.join", workspace = preview.workspace_name))).child(words(
        match &preview.invited_by {
            Some(name) => t!("members.invited-by", name = name, role = role),
            None => t!("members.invited", role = role),
        },
    ));
    if let Some(error) = &page.error {
        let alert = label(error.clone(), UI, t.danger_text).wrap().align(Align::Center);
        card = card.child(alert.key("invite-error").role("alert").live_region(LiveRegion::Assertive));
    }
    let submit = |name: &str, then: fn(&mut State, &mut Tx)| {
        let button = button_box(t, Tone::Primary, !s.busy)
            .key("join")
            .h(44.0)
            .w_full()
            .radius(radius::FLOATING)
            .label(name)
            .child(label(name, UI_MEDIUM, t.primary_text));
        if s.busy { button } else { button.on_press(then) }
    };
    if let Some(account) = s.account() {
        if account.email != preview.email {
            let card = card.child(words(t!("members.other-account", email = preview.email, account = account.email)));
            let out = button(t, t!("members.log-out"), Tone::Secondary, true).self_center().on_press(State::log_out);
            return center(t, card.child(out));
        }
        return center(
            t,
            card.child(submit(&t!("members.join", workspace = preview.workspace_name), State::accept_invitation)),
        );
    }
    let email = locked_field(t, "invite-email", t!("common.email"), &preview.email)
        .w_full()
        .h(44.0)
        .px(14.0)
        .radius(radius::FLOATING);
    card = card.child(labelled(t, t!("common.email"), email));
    if !preview.has_account {
        let name = rune::text_input(&page.name, UI).on_edit(|s: &mut State| &mut s.members.page.name);
        let name = tall_field(t, name, "invite-name", t!("members.full-name"), t!("members.full-name"))
            .autofill(Autofill::Name);
        card = card.child(labelled(t, t!("members.full-name"), name.on_submit(State::join_signed_out)));
    }
    let password = rune::secret_input(&page.password, UI).on_secret_edit(|s: &mut State| &mut s.members.page.password);
    let (placeholder, fill, go) = if preview.has_account {
        (t!("common.password"), Autofill::CurrentPassword, t!("members.log-in-and-join"))
    } else {
        (t!("members.choose-password"), Autofill::NewPassword, t!("members.create-and-join"))
    };
    let password = tall_field(t, password, "invite-password", t!("common.password"), placeholder).autofill(fill);
    let password = labelled(t, t!("common.password"), password.on_submit(State::join_signed_out));
    let code = crate::login::code_field(s, t, State::join_signed_out);
    center(t, card.child(password).children(code).child(submit(go, State::join_signed_out)))
}

fn center(t: &Theme, card: El) -> El {
    col().w_full().h_full().items_center().pt(48.0).pb(88.0).fill(t.base).role("main").child(card).child(spacer())
}
