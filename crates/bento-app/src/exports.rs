//! The exports of a workspace, in its settings, for its admins (#245): one archive of everything in it.

use std::time::Duration;

use bento_api::{ExportStatus, NewExport, WorkspaceExport};
use rune::{El, Tx, col, row};

use crate::attachments::size;
use crate::client::{Body, Failure};
use crate::route::Route;
use crate::settings::Page;
use crate::state::{State, request};
use crate::theme::{MINI, UI, UI_MEDIUM};
use crate::ui::{Tone, button, card, label, name_and_help, section, setting_with, small_button};
use crate::webhooks::moment;

/// How often a list with an export being made is read again, in seconds.
const CHECK_EVERY: f64 = 3.0;

#[derive(Default)]
pub struct Exports {
    /// `None` until the server answers.
    list: Option<Vec<WorkspaceExport>>,
    /// When to read the list again, while one is being made.
    check_at: Option<f64>,
}

fn making(list: &[WorkspaceExport]) -> bool {
    list.iter().any(|e| matches!(e.status, ExportStatus::Queued | ExportStatus::Running))
}

impl State {
    /// Of the workspace whose settings are open, when they administer it.
    fn exports_path(&self) -> Option<String> {
        let workspace = self.edited_workspace().filter(|w| w.is_admin())?;
        Some(format!("/api/v1/workspaces/{}/exports", workspace.id))
    }

    pub fn open_exports(&mut self) {
        self.exports = Exports::default();
        let Some(path) = self.exports_path() else { return };
        self.get(&path, |s, list: Result<Vec<WorkspaceExport>, Failure>, _| s.got_exports(list));
    }

    fn got_exports(&mut self, list: Result<Vec<WorkspaceExport>, Failure>) {
        if !matches!(self.route, Route::Workspace(_)) {
            return;
        }
        match list {
            Ok(list) => {
                let was_making = self.exports.list.as_deref().is_some_and(making);
                if was_making && !making(&list) && list.first().is_some_and(|e| e.status == ExportStatus::Done) {
                    self.done("The export is ready to download.");
                }
                self.exports.check_at = None;
                self.exports.list = Some(list);
            }
            Err(failure) => self.fail(failure.message),
        }
    }

    fn export_workspace(&mut self, _: &mut Tx) {
        let Some(path) = self.exports_path() else { return };
        let then = |s: &mut State, made: Result<WorkspaceExport, Failure>, _: &mut Tx| match made {
            Ok(made) => {
                s.exports.list.get_or_insert_default().insert(0, made);
                s.done("Export started. It is made in the background: you can leave this page.");
            }
            Err(failure) => s.fail(failure.message),
        };
        self.change(request("POST", &path, Body::json(&NewExport {})), then);
    }

    /// Reads the list again while an export is being made. `now` is in seconds.
    pub fn check_exports(&mut self, now: f64, tx: &mut Tx) {
        if !matches!(self.route, Route::Workspace(_)) || !self.exports.list.as_deref().is_some_and(making) {
            return;
        }
        let due = *self.exports.check_at.get_or_insert(now + CHECK_EVERY);
        if due > now {
            return tx.wake_after(Duration::from_secs_f64(due - now));
        }
        // Not again until it answers.
        self.exports.check_at = Some(f64::INFINITY);
        let Some(path) = self.exports_path() else { return };
        self.get(&path, |s, list: Result<Vec<WorkspaceExport>, Failure>, _| s.got_exports(list));
    }

    /// The system browser has no session: the desktop asks where, then fetches it itself.
    #[cfg(not(target_arch = "wasm32"))]
    fn save_export(&mut self, path: String, name: String, tx: &mut Tx) {
        let options = rune::FileDialogOptions::new()
            .add_to_recent(false)
            .message(format!("Save {name}"))
            .filter("Archive", &["gz"]);
        tx.pick_save_file(options, move |s: &mut Self, picked: rune::FileHandleResult, _| {
            let to = match picked {
                Ok(Some(to)) => to,
                Ok(None) => return,
                Err(e) => return s.fail(format!("The archive could not be saved: {e}")),
            };
            s.client.download(path, to, |s, done, _| match done {
                Ok(()) => s.done("Archive saved."),
                Err(failure) => s.fail(failure.message),
            });
        });
    }
}

/// How it is going, in words.
fn status(export: &WorkspaceExport) -> String {
    let asked = moment(&export.created_at);
    let expires = export.expires_at.as_deref().map(moment).unwrap_or_default();
    match export.status {
        ExportStatus::Queued => format!("Waiting to start · Asked {asked}"),
        ExportStatus::Running => format!("Being made · Asked {asked}"),
        ExportStatus::Done => {
            let size = size(export.size.and_then(|s| u64::try_from(s).ok()).unwrap_or_default());
            format!(
                "{size} · Made {} · Deleted {expires}",
                export.finished_at.as_deref().map(moment).unwrap_or_default()
            )
        }
        ExportStatus::Failed => {
            format!("Failed: {} · Asked {asked}", export.error.as_deref().unwrap_or("no reason given"))
        }
    }
}

impl Page<'_> {
    /// Under the workspace's settings, for its admins.
    pub fn exports(&self) -> Option<El> {
        let path = self.s.exports_path()?;
        let (s, t, narrow) = (self.s, self.t, self.narrow());
        let list = s.exports.list.as_deref();
        let busy = s.busy || list.is_none_or(making);
        let words = name_and_help(
            t,
            "Export workspace",
            "One archive of everything in it, private teams included: issues, comments, projects, cycles, \
             initiatives, docs, views, recurring tasks, links and attached files. It is made in the background and \
             kept for 7 days. Bento's importer reads it back.",
        );
        let start = button(t, "Export workspace", Tone::Secondary, !busy).key("export-workspace");
        let start = if busy { start } else { start.on_press(State::export_workspace) };
        let mut rows = vec![setting_with(words, start, narrow)];
        for export in list.into_iter().flatten() {
            rows.push(self.export_row(&path, export));
        }
        Some(col().child(section(t, "Export", false)).child(card(t, rows)))
    }

    fn export_row(&self, path: &str, export: &WorkspaceExport) -> El {
        let t = self.t;
        let made = export.created_at.get(..10).unwrap_or_default();
        let name = format!("bento-export-{made}.tar.gz");
        let tone = if export.status == ExportStatus::Failed { t.danger_text } else { t.text_secondary };
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(label(
                format!("Export of {}", made.get(..10).map(crate::list::day).unwrap_or_default()),
                UI_MEDIUM,
                t.text,
            ))
            .child(label(status(export), MINI, tone).wrap());
        let mut line = row()
            .key(format!("export-{}", export.id))
            .w_full()
            .min_h(56.0)
            .py(10.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .child(words);
        if matches!(export.status, ExportStatus::Queued | ExportStatus::Running) {
            line = line.child(label("Preparing…", UI, t.text_secondary).role("status"));
        }
        if export.status == ExportStatus::Done {
            let archive = format!("{path}/{}/archive", export.id);
            let download = small_button(t, "Download", Tone::Ghost)
                .key(format!("download-export-{}", export.id))
                .label(format!("Download {name}"));
            #[cfg(target_arch = "wasm32")]
            let download = download.href(format!("{}{archive}", crate::preference::origin()));
            #[cfg(not(target_arch = "wasm32"))]
            let download = download
                .role("link")
                .on_press(move |s: &mut State, tx: &mut Tx| s.save_export(archive.clone(), name.clone(), tx));
            line = line.child(download);
        }
        line
    }
}
