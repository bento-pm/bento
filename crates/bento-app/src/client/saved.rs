//! What the server answered to the last reads, on this device, to show when it cannot be reached (#68). Only reads:
//! a change needs the server. Emptied when the person signs out.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// The folder that holds the answers. `None` without a place to write (no home folder).
pub fn folder() -> Option<PathBuf> {
    Some(rune::dirs::AppDirs::new("dev.bento.client")?.cache().join("saved"))
}

/// The file of one read from one server.
// The std hasher may change with Rust: at worst, an upgraded app starts with nothing saved.
pub fn file(folder: &Path, server: &str, path: &str) -> PathBuf {
    let mut hasher = std::hash::DefaultHasher::new();
    (server, path).hash(&mut hasher);
    folder.join(format!("{:016x}", hasher.finish()))
}

/// Keeps an answer, in place of the one before. Written beside it then renamed, so a reader never sees half.
// shortcut: nothing is ever evicted (each answer is at most 8 MB, one per page seen), add a size cap if folders grow.
pub fn keep(file: &Path, body: &[u8]) {
    let part = file.with_extension("part");
    let kept = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&part, body));
    if let Err(e) = kept.and_then(|()| std::fs::rename(&part, file)) {
        eprintln!("saved answers: {e}");
    }
}

pub fn read(file: &Path) -> Option<Vec<u8>> {
    std::fs::read(file).ok()
}

/// Forgets every answer.
pub fn clear(folder: &Path) {
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => eprintln!("saved answers: {e}"),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_comes_back_until_it_is_replaced_or_cleared() {
        let folder = std::env::temp_dir().join(format!("bento-saved-{}", std::process::id()));
        let issues = file(&folder, "https://a", "/api/v1/issues");
        assert_ne!(issues, file(&folder, "https://b", "/api/v1/issues"), "one server's answers are not another's");
        assert_eq!(read(&issues), None);
        keep(&issues, b"[1]");
        keep(&issues, b"[1,2]");
        assert_eq!(read(&issues).as_deref(), Some(&b"[1,2]"[..]));
        clear(&folder);
        assert_eq!(read(&issues), None);
        clear(&folder);
    }
}
