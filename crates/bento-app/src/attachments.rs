//! The files attached to an issue or to its comments, on its page. They come by the + button, the
//! comment box's clip, or dropped on the page. A small image shows a preview; the web saves a download
//! through the browser, the desktop through a Save dialog.

use bento_api::{Attachment, rules};
use rune::{El, FileDialogOptions, FileHandle, FileHandlesResult, SurfaceFit, Tx, col, el, row};

use crate::client::{Body, Failure};
use crate::icons;
use crate::state::{State, request};
use crate::theme::{HAIRLINE, MINI, SECTION, Theme, UI_MEDIUM, radius};
use crate::ui::{icon_button, label};

/// Read in memory to be sent: past this, the client says no before the server does.
const READ_MAX: u64 = 1024 * 1024 * 1024;

#[derive(Default)]
pub struct Attachments {
    pub list: Vec<Attachment>,
    /// Files on their way to the server.
    pub sending: usize,
    /// Files for the comment being written, sent once it is.
    pub held: Vec<FileHandle>,
    /// A file drag is over the page.
    pub dropping: bool,
}

/// `1.5 MB`, `12 KB`, `300 B`.
pub fn size(bytes: u64) -> String {
    const KB: u64 = 1024;
    match bytes {
        0..KB => t!("attachments.bytes", size = bytes),
        KB..1_048_576 => t!("attachments.kilobytes", size = bytes.div_ceil(KB)),
        _ => t!("attachments.megabytes", size = format!("{:.1}", bytes as f64 / 1_048_576.0)),
    }
}

fn preview(workspace: &str, file: &Attachment) -> Option<String> {
    rules::has_preview(&file.content_type, file.size).then(|| format!("{workspace}/attachments/{}/preview", file.id))
}

/// Where the server is, for a URL the browser opens.
#[cfg(target_arch = "wasm32")]
fn origin() -> String {
    crate::preference::origin()
}

impl State {
    pub fn load_attachments(&mut self) {
        let (Some(workspace), Some(issue)) = (self.workspace_path(), self.detail.issue()) else { return };
        let (path, id) = (format!("{workspace}/issues/{}/attachments", issue.id), issue.id.clone());
        self.get(&path, move |s, list: Result<Vec<Attachment>, Failure>, _| {
            if s.detail.issue().is_none_or(|issue| issue.id != id) {
                return;
            }
            match list {
                Ok(list) => {
                    s.detail.attachments.list = list;
                    s.load_previews();
                }
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn load_previews(&mut self) {
        let Some(workspace) = self.workspace_path() else { return };
        let paths = self.detail.attachments.list.iter().filter_map(|file| preview(&workspace, file)).collect();
        self.load_images(paths);
    }

    fn pick_files(&mut self, tx: &mut Tx, then: impl FnOnce(&mut Self, Vec<FileHandle>) + 'static) {
        tx.pick_files(
            FileDialogOptions::new().add_to_recent(false),
            move |s: &mut Self, picked: FileHandlesResult, _| match picked {
                Ok(Some(files)) => then(s, files),
                Ok(None) => {}
                Err(e) => s.fail(t!("attachments.open-failed", error = e)),
            },
        );
    }

    fn pick_attachments(&mut self, tx: &mut Tx) {
        self.pick_files(tx, |s, files| s.attach(files, None));
    }

    pub fn pick_for_comment(&mut self, tx: &mut Tx) {
        self.pick_files(tx, |s, files| s.detail.attachments.held.extend(files));
    }

    /// Sends each file, to the issue or to one of its comments.
    pub fn attach(&mut self, files: impl IntoIterator<Item = FileHandle>, comment: Option<String>) {
        let Some(issue) = self.detail.issue().map(|issue| issue.id.clone()) else { return };
        for file in files {
            if file.size().is_some_and(|size| size > READ_MAX) {
                self.fail(t!("attachments.too-big", name = file.name()));
                continue;
            }
            let (name, issue, comment) = (file.name().to_owned(), issue.clone(), comment.clone());
            self.detail.attachments.sending = self.detail.attachments.sending.saturating_add(1);
            self.client.read(file, move |s, data, _| s.send_attachment(&issue, &name, comment.as_deref(), data));
        }
    }

    pub(crate) fn send_attachment(
        &mut self,
        issue: &str,
        name: &str,
        comment: Option<&str>,
        data: std::io::Result<Vec<u8>>,
    ) {
        let data = match data {
            Ok(data) => data,
            Err(e) => {
                self.detail.attachments.sending = self.detail.attachments.sending.saturating_sub(1);
                return self.fail(t!("attachments.read-failed", error = e));
            }
        };
        let Some(workspace) = self.workspace_path() else { return };
        let mut path = format!("{workspace}/issues/{issue}/attachments?name={}", crate::palette::encode(name));
        if let Some(comment) = comment {
            path = format!("{path}&comment={comment}");
        }
        let issue = issue.to_owned();
        self.change(request("POST", &path, Body::Bytes(data)), move |s, added: Result<Attachment, Failure>, _| {
            s.detail.attachments.sending = s.detail.attachments.sending.saturating_sub(1);
            match added {
                Ok(added) if s.detail.issue().is_some_and(|open| open.id == issue) => {
                    s.detail.attachments.list.retain(|known| known.id != added.id);
                    s.detail.attachments.list.push(added);
                    s.load_previews();
                }
                Ok(_) => {}
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn delete_attachment(&mut self, id: String) {
        let Some(workspace) = self.workspace_path() else { return };
        let path = format!("{workspace}/attachments/{id}");
        self.change(request("DELETE", &path, Body::None), move |s, gone: Result<Attachment, Failure>, _| match gone {
            Ok(_) => s.detail.attachments.list.retain(|known| known.id != id),
            Err(failure) => s.fail(failure.message),
        });
    }

    /// The system browser has no session: the desktop asks where, then fetches it itself.
    #[cfg(not(target_arch = "wasm32"))]
    fn save_attachment(&mut self, file: &Attachment, tx: &mut Tx) {
        let Some(workspace) = self.workspace_path() else { return };
        let path = format!("{workspace}/attachments/{}", file.id);
        let mut options =
            FileDialogOptions::new().add_to_recent(false).message(t!("attachments.save", name = file.file_name));
        if let Some((_, extension)) = file.file_name.rsplit_once('.') {
            options = options.filter(extension.to_uppercase(), &[extension]);
        }
        tx.pick_save_file(options, move |s: &mut Self, picked: rune::FileHandleResult, _| {
            let to = match picked {
                Ok(Some(to)) => to,
                Ok(None) => return,
                Err(e) => return s.fail(t!("attachments.save-failed", error = e)),
            };
            s.client.download(path, to, |s, done, _| {
                if let Err(failure) = done {
                    s.fail(failure.message);
                }
            });
        });
    }
}

/// Files, each a line to download it and, for whoever may, to delete it.
pub fn files<'a>(
    s: &State,
    t: &Theme,
    key: &str,
    list: impl IntoIterator<Item = &'a Attachment>,
    editable: bool,
) -> El {
    let workspace = s.workspace_path().unwrap_or_default();
    let lines = list.into_iter().map(|file| {
        let who = s.issues.person_name(Some(&file.uploaded_by));
        let thumbnail = preview(&workspace, file).and_then(|path| s.images.get(&path)).map(|image| {
            el().size(40.0, 40.0).radius(radius::SMALL).a11y_hidden().pixels_fit(image.pixels(), SurfaceFit::Fill)
        });
        let name = row()
            .gap(8.0)
            .center_y()
            .grow(1.0)
            .min_w(0.0)
            .radius(radius::CONTROL)
            .px(8.0)
            .min_h(32.0)
            .py(if thumbnail.is_some() { 4.0 } else { 0.0 })
            .hover_fill(t.tertiary_hover)
            .key(format!("attachment-{}", file.id))
            .label(t!("attachments.download", name = file.file_name, size = size(file.size)))
            .help(t!("attachments.added-by", who = who))
            .children(thumbnail)
            .child(label(file.file_name.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0))
            .child(label(size(file.size), MINI, t.text_secondary));
        #[cfg(target_arch = "wasm32")]
        let name = name.href(format!("{}{workspace}/attachments/{}", origin(), file.id));
        #[cfg(not(target_arch = "wasm32"))]
        let name = {
            let file = file.clone();
            name.role("link").focusable(true).on_press(move |s: &mut State, tx: &mut Tx| s.save_attachment(&file, tx))
        };
        let mut line = row().gap(4.0).center_y().role("listitem").child(name);
        if editable {
            let id = file.id.clone();
            let off = icon_button(t, &icons::CLOSE, &t!("attachments.delete", name = file.file_name))
                .key(format!("delete-attachment-{}", file.id))
                .hover_fill(t.tertiary_hover)
                .on_press(move |s: &mut State| s.delete_attachment(id.clone()));
            line = line.child(off);
        }
        line
    });
    col().key(key.to_owned()).gap(2.0).role("list").label(t!("attachments.attachments")).children(lines)
}

/// The files added to the issue itself. Dropping files anywhere on the page adds them here.
pub fn view(s: &State, t: &Theme, editable: bool) -> El {
    let page = &s.detail.attachments;
    // A merge request's diff shows under it, in the code (#187), one kept for a review on its page, and a proof on its run (#303).
    let held = |file: &Attachment| {
        s.detail.code.list.iter().any(|link| link.attachment.as_deref() == Some(file.id.as_str()))
            || crate::evidence::holds(s, &file.id)
            || crate::code::commit(&file.file_name).is_some()
    };
    let own: Vec<&Attachment> = page.list.iter().filter(|file| file.comment.is_none() && !held(file)).collect();
    let mut heading = row()
        .gap(8.0)
        .center_y()
        .child(label(t!("attachments.attachments"), SECTION, t.title).role("heading").level(2));
    if !own.is_empty() {
        heading = heading.child(label(own.len().to_string(), MINI, t.text_secondary));
    }
    if page.sending > 0 {
        heading = heading
            .child(label(t!("attachments.sending"), MINI, t.text_secondary).live_region(rune::LiveRegion::Polite));
    }
    if editable {
        let attach =
            icon_button(t, &icons::PLUS, t!("attachments.attach")).key("attach-file").hover_fill(t.tertiary_hover);
        heading = heading.child(el().grow(1.0)).child(attach.on_press(State::pick_attachments));
    }
    let mut section = col().w_full().gap(8.0).child(heading);
    if page.dropping {
        let hint = label(t!("attachments.drop"), UI_MEDIUM, t.text_secondary).live_region(rune::LiveRegion::Polite);
        section = section.child(
            row()
                .key("attachments-drop")
                .h(48.0)
                .center()
                .radius(radius::FLOATING)
                .border(HAIRLINE, t.accent)
                .child(hint),
        );
    }
    section.child(files(s, t, "attachments", own, editable))
}

/// The files held for the comment being written, each with a button to take it back.
pub fn held(s: &State, t: &Theme) -> El {
    let chips = s.detail.attachments.held.iter().enumerate().map(|(n, file)| {
        let off = icon_button(t, &icons::CLOSE, &t!("attachments.remove", name = file.name()))
            .size(24.0, 24.0)
            .key(format!("held-off-{n}"))
            .on_press(move |s: &mut State| {
                if n < s.detail.attachments.held.len() {
                    s.detail.attachments.held.remove(n);
                }
            });
        row()
            .key(format!("held-{n}"))
            .gap(4.0)
            .center_y()
            .pl(8.0)
            .radius(radius::CONTROL)
            .border(HAIRLINE, t.border_solid)
            .role("listitem")
            .child(label(file.name().to_owned(), MINI, t.text).truncate().max_w(200.0))
            .child(off)
    });
    row().key("comment-files").gap(6.0).flex_wrap().role("list").label(t!("attachments.held")).children(chips)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_size_is_read_at_a_glance() {
        assert_eq!(super::size(300), "300 B");
        assert_eq!(super::size(12 * 1024 + 1), "13 KB");
        assert_eq!(super::size(3 * 1024 * 1024 / 2), "1.5 MB");
    }
}
