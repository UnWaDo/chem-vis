//! Projects in WebDAV folders and Nextcloud shares. Connecting is slow, so it is done away from
//! the UI thread, and gets the project ready to open and to work offline later.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use molviz_io::project;
use molviz_vfs::{Remote, Vfs, WebDav};

use crate::settings::{Storage, hash};

/// Files of a known format up to this size are downloaded when connecting, in bytes.
const PREFETCH_FILE: u64 = 32 << 20;
/// And up to this much in all.
const PREFETCH_TOTAL: u64 = 256 << 20;
const PARALLEL_DOWNLOADS: usize = 4;

/// A project to open, once connected.
pub struct Connected {
    pub name: String,
    /// What reopens it: the link or URL.
    pub key: String,
    pub vfs: Box<dyn Vfs>,
}

/// Whether a recent project is remote, by its key.
pub fn is_remote(key: &str) -> bool {
    key.starts_with("https://") || key.starts_with("http://")
}

/// A short name for a link: the host and the start of the share token or the last folder.
pub fn name_of(link: &str) -> String {
    let rest = link.split_once("://").map_or(link, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let host = rest.split('/').next().unwrap_or(rest);
    let last = rest
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|l| *l != host)
        .unwrap_or("");
    let last: String = last.chars().take(8).collect();
    if last.is_empty() {
        host.to_owned()
    } else {
        format!("{host} · {last}")
    }
}

/// Connects to a Nextcloud public link, or to a WebDAV folder by its URL, finds the formats of
/// its files and downloads the data files that are not too large. Without a connection, what
/// was cached under `data_dir` before opens instead. Blocks for as long as that takes.
pub fn connect(
    link: &str,
    user: &str,
    password: &str,
    data_dir: Option<&Path>,
) -> Result<Connected, String> {
    let link = link.trim();
    let remote = Remote::from_share_link(link, password)
        .unwrap_or_else(|| Remote::folder(link, user, password));
    let mut name = name_of(link);
    let cache = data_dir.map(|dir| dir.join("cloud").join(hash(link)));
    let source = WebDav::connect(remote, cache).map_err(|error| format!("{name}: {error}"))?;
    if source.is_offline() {
        name.push_str(" (offline)");
    } else {
        prefetch(&source, link, data_dir);
    }
    Ok(Connected {
        name,
        key: link.to_owned(),
        vfs: Box::new(source),
    })
}

/// Finds the formats, keeping them in the project's index, and downloads data files.
fn prefetch(source: &WebDav, key: &str, data_dir: Option<&Path>) {
    let storage = data_dir.map(Storage::new);
    let mut index = storage.as_ref().map(|s| s.index(key)).unwrap_or_default();
    let Ok(files) = project::scan(source, &mut index) else {
        return;
    };
    if let Some(storage) = &storage {
        let _ = storage.save_index(key, &index);
    }
    let mut total = 0;
    let wanted: Vec<&str> = files
        .iter()
        .filter(|(entry, _)| entry.size <= PREFETCH_FILE)
        .take_while(|(entry, _)| {
            total += entry.size;
            total <= PREFETCH_TOTAL
        })
        .map(|(entry, _)| entry.path.as_str())
        .collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL_DOWNLOADS.min(wanted.len()) {
            scope.spawn(|| {
                while let Some(path) = wanted.get(next.fetch_add(1, Ordering::Relaxed)) {
                    // A file that fails now is tried again when opened.
                    let _ = source.open(path);
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_links() {
        assert_eq!(
            name_of("https://cloud.example.org/storage/index.php/s/Ab12Cd34Ef56Gh7"),
            "cloud.example.org · Ab12Cd34"
        );
        assert_eq!(
            name_of("https://cloud.example.org/remote.php/dav/files/me/runs/"),
            "cloud.example.org · runs"
        );
        assert_eq!(name_of("https://example.org/"), "example.org");
        assert!(is_remote("https://example.org/s/abc"));
        assert!(!is_remote("content://com.android/tree/x"));
    }
}
