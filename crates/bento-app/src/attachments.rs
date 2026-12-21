//! The files attached to an issue, on its page. A download opens in the browser, which saves it.

use bento_api::Attachment;
use rune::{El, FileDialogOptions, FileHandleResult, Tx, col, el, row};

use crate::client::{Body, Failure};
use crate::icons;
use crate::state::{State, request};
use crate::theme::{MINI, SECTION, Theme, UI_MEDIUM};
use crate::ui::{icon_button, label};

/// Read in memory to be sent: past this, the client says no before the server does.
const READ_MAX: u64 = 1024 * 1024 * 1024;

#[derive(Default)]
pub struct Attachments {
    pub list: Vec<Attachment>,
    /// Files on their way to the server.
    pub sending: usize,
}

/// `1.5 MB`, `12 KB`, `300 B`.
pub fn size(bytes: u64) -> String {
    const KB: u64 = 1024;
    match bytes {
        0..KB => format!("{bytes} B"),
        KB..1_048_576 => format!("{} KB", bytes.div_ceil(KB)),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// Where the server is, for a URL the system opens.
#[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
fn origin(s: &State) -> String {
    #[cfg(target_arch = "wasm32")]
    let origin = crate::preference::origin();
    #[cfg(not(target_arch = "wasm32"))]
    let origin = crate::client::server_url(&s.client.session.server).unwrap_or_default();
    origin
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
                Ok(list) => s.detail.attachments.list = list,
                Err(failure) => s.fail(failure.message),
            }
        });
    }

    fn pick_attachment(&mut self, tx: &mut Tx) {
        let Some(issue) = self.detail.issue().map(|issue| issue.id.clone()) else { return };
        tx.pick_file(
            FileDialogOptions::new().add_to_recent(false),
            move |s: &mut Self, picked: FileHandleResult, _| {
                let file = match picked {
                    Ok(Some(file)) => file,
                    Ok(None) => return,
                    Err(e) => return s.fail(format!("The file could not be opened: {e}")),
                };
                if file.size().is_some_and(|size| size > READ_MAX) {
                    return s.fail("A file must be 1 GB or smaller.");
                }
                let name = file.name().to_owned();
                s.detail.attachments.sending = s.detail.attachments.sending.saturating_add(1);
                s.client.read(file, move |s, data, _| s.send_attachment(&issue, &name, data));
            },
        );
    }

    pub(crate) fn send_attachment(&mut self, issue: &str, name: &str, data: std::io::Result<Vec<u8>>) {
        let data = match data {
            Ok(data) => data,
            Err(e) => {
                self.detail.attachments.sending = self.detail.attachments.sending.saturating_sub(1);
                return self.fail(format!("The file could not be read: {e}"));
            }
        };
        let Some(workspace) = self.workspace_path() else { return };
        let path = format!("{workspace}/issues/{issue}/attachments?name={}", crate::palette::encode(name));
        let issue = issue.to_owned();
        self.change(request("POST", &path, Body::Bytes(data)), move |s, added: Result<Attachment, Failure>, _| {
            s.detail.attachments.sending = s.detail.attachments.sending.saturating_sub(1);
            match added {
                Ok(added) if s.detail.issue().is_some_and(|open| open.id == issue) => {
                    s.detail.attachments.list.retain(|known| known.id != added.id);
                    s.detail.attachments.list.push(added);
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
}

pub fn view(s: &State, t: &Theme, editable: bool) -> El {
    let page = &s.detail.attachments;
    let mut heading = row().gap(8.0).center_y().child(label("Attachments", SECTION, t.title).role("heading").level(2));
    if !page.list.is_empty() {
        heading = heading.child(label(page.list.len().to_string(), MINI, t.text_secondary));
    }
    if page.sending > 0 {
        heading = heading.child(label("Sending…", MINI, t.text_secondary).live_region(rune::LiveRegion::Polite));
    }
    if editable {
        let attach = icon_button(t, &icons::PLUS, "Attach a file").key("attach-file").hover_fill(t.tertiary_hover);
        heading = heading.child(el().grow(1.0)).child(attach.on_press(State::pick_attachment));
    }
    let workspace = s.workspace_path().unwrap_or_default();
    let server = origin(s);
    let lines = page.list.iter().map(|file| {
        let url = format!("{server}{workspace}/attachments/{}", file.id);
        let who = s.issues.person_name(Some(&file.uploaded_by));
        let name = row()
            .gap(8.0)
            .center_y()
            .grow(1.0)
            .min_w(0.0)
            .radius(6.0)
            .px(8.0)
            .h(32.0)
            .hover_fill(t.tertiary_hover)
            .key(format!("attachment-{}", file.id))
            .href(url)
            .label(format!("Download {}, {}", file.file_name, size(file.size)))
            .help(format!("Added by {who}"))
            .child(label(file.file_name.clone(), UI_MEDIUM, t.text).truncate().grow(1.0).min_w(0.0))
            .child(label(size(file.size), MINI, t.text_secondary));
        let mut line = row().gap(4.0).center_y().role("listitem").child(name);
        if editable {
            let id = file.id.clone();
            let off = icon_button(t, &icons::CLOSE, &format!("Delete {}", file.file_name))
                .key(format!("delete-attachment-{}", file.id))
                .hover_fill(t.tertiary_hover)
                .on_press(move |s: &mut State| s.delete_attachment(id.clone()));
            line = line.child(off);
        }
        line
    });
    let list = col().key("attachments").gap(2.0).role("list").label("Attachments").children(lines);
    col().w_full().gap(8.0).child(heading).child(list)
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
