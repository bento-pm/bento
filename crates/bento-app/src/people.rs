//! The page of a member: who they are, their teams, and the issues assigned to them, created by them or where
//! they are mentioned, in the list of every other page of issues.

use bento_api::{Member, Role, TeamPerson};
use rune::{El, row, spacer};

use crate::client::Failure;
use crate::route::{PersonTab, Route};
use crate::state::State;
use crate::theme::{HAIRLINE, MINI, MINI_MEDIUM, Theme, UI_MEDIUM};
use crate::ui::{label, link, small_photo};

/// What the page shows of the member besides their issues.
#[derive(Default)]
pub struct Person {
    /// The id of their membership.
    member: String,
    /// The names of the teams they are in, among those seen here, as their answers come.
    pub teams: Vec<String>,
    /// Not known to a guest, who may not list the people of the workspace.
    pub role: Option<Role>,
}

impl State {
    /// Their teams, and their role when the signed-in person may see the people of the workspace.
    pub fn open_person(&mut self, member: String) {
        if self.person.member == member {
            return;
        }
        self.person = Person { member: member.clone(), ..Person::default() };
        let Some(workspace) = self.workspace_path() else { return };
        let guest = self.account().and_then(|account| account.current()).is_none_or(bento_api::Workspace::is_guest);
        if !guest {
            let member = member.clone();
            self.get(&format!("{workspace}/members"), move |s, list: Result<Vec<Member>, Failure>, _| {
                if s.person.member == member {
                    s.person.role =
                        list.ok().and_then(|list| list.into_iter().find(|m| m.id == member)).map(|m| m.role);
                }
            });
        }
        let teams: Vec<(String, String)> =
            self.teams.list.iter().flatten().map(|team| (team.id.clone(), team.name.clone())).collect();
        for (team, name) in teams {
            let member = member.clone();
            let path = format!("{workspace}/teams/{team}/members");
            self.get(&path, move |s, people: Result<Vec<TeamPerson>, Failure>, _| {
                let joined = people.is_ok_and(|people| people.iter().any(|p| p.id == member && p.joined));
                if joined && s.person.member == member {
                    s.person.teams.push(name);
                    s.person.teams.sort();
                }
            });
        }
    }
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Owner => "Owner",
        Role::Admin => "Admin",
        Role::Member => "Member",
        Role::Guest => "Guest",
    }
}

/// Their photo and name, which of their issues, then their role and teams.
pub fn header(s: &State, t: &Theme, narrow: bool) -> Option<El> {
    let Route::Person { workspace, member, tab } = &s.route else { return None };
    let person = s.issues.person(member);
    let name = s.issues.person_name(Some(member));
    let image = person.and_then(|person| s.images.get(person.avatar.as_deref()?));
    let tabs = PersonTab::ALL.into_iter().map(|(each, words)| {
        let active = each == *tab;
        let ink = if active { t.title } else { t.text_secondary };
        let chip = row().h(28.0).px(10.0).center_y().radius(14.0).label(words).child(label(words, MINI_MEDIUM, ink));
        let chip = if active {
            t.button_rim(chip.fill(t.tertiary_selected)).current(rune::Current::Page)
        } else {
            chip.border(HAIRLINE, t.border).hover_fill(t.tertiary_hover)
        };
        let to = Route::Person { workspace: workspace.clone(), member: member.clone(), tab: each };
        link(chip.key(format!("person-{}", each.role())), to)
    });
    let role = s.person.role.map(role_name);
    let about: Vec<&str> = role.into_iter().chain(s.person.teams.iter().map(String::as_str)).collect();
    let mut header = row()
        .h(44.0)
        .px(16.0)
        .gap(10.0)
        .center_y()
        .child(small_photo(&name, image).a11y_hidden())
        .child(label(name.clone(), UI_MEDIUM, t.text).truncate().min_w(24.0).role("heading").level(1))
        .child(row().gap(4.0).role("navigation").label(format!("Issues of {name}")).children(tabs).shrink().clip_x())
        .child(spacer());
    if !narrow && !about.is_empty() {
        header = header.child(label(about.join(" · "), MINI, t.text_secondary).key("person-about").truncate().shrink());
    }
    Some(header)
}
