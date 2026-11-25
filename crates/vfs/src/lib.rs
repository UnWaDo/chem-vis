//! A common interface to where files live: local folders, archives and WebDAV folders such as
//! Nextcloud shares.

mod archive;
pub mod remote;
pub use remote::Remote;
#[cfg(not(target_arch = "wasm32"))]
mod webdav;

pub use archive::{ArchiveKind, TarSource, ZipSource, open_archive};
#[cfg(not(target_arch = "wasm32"))]
pub use webdav::WebDav;

use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// A file in a source. The path is relative to the source root, with `/` separators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

pub trait Vfs: Send + Sync {
    /// Every file, in all folders.
    fn list(&self) -> io::Result<Vec<Entry>>;
    fn open(&self, path: &str) -> io::Result<Box<dyn ReadSeek>>;

    /// Browser-backed sources stage a dataset asynchronously before synchronous parsing.
    #[cfg(target_arch = "wasm32")]
    fn ready_to_open(&self, _path: &str) -> io::Result<bool> {
        Ok(true)
    }

    #[cfg(target_arch = "wasm32")]
    fn completed_open(&self) -> Option<io::Result<String>> {
        None
    }

    /// At least the first `length` bytes of a file, to tell its format; remote sources fetch
    /// only those.
    fn open_head(&self, path: &str, length: u64) -> io::Result<Box<dyn ReadSeek>> {
        let _ = length;
        self.open(path)
    }

    /// Gets ready to open the heads of `paths` soon, as a remote source does by fetching them
    /// all at once.
    fn prefetch_heads(&self, paths: &[&str], length: u64) {
        let _ = (paths, length);
    }

    /// The files directly in `folder` ("" for the root), without going into subfolders.
    fn list_folder(&self, folder: &str) -> io::Result<Vec<Entry>> {
        let folder = folder.trim_end_matches('/');
        Ok(self
            .list()?
            .into_iter()
            .filter(|entry| parent(&entry.path) == folder)
            .collect())
    }
}

/// A folder, or an archive by its name, of the local file system as a source.
pub fn open_local(path: &Path) -> io::Result<Box<dyn Vfs>> {
    if path.is_dir() {
        return Ok(Box::new(LocalDir::new(path)));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let kind = ArchiveKind::from_name(&name).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name} is neither a folder nor a zip or tar archive"),
        )
    })?;
    open_archive(kind, Box::new(File::open(path)?))
}

/// The folder of a path within a source, "" at the root.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Rejects paths that would leave the source root.
fn check(path: &str) -> io::Result<&Path> {
    let relative = Path::new(path);
    if relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        Ok(relative)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path escapes the source root: {path}"),
        ))
    }
}

/// A folder on the local file system.
pub struct LocalDir {
    root: PathBuf,
}

impl LocalDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn walk(&self, dir: &Path, prefix: &str, entries: &mut Vec<Entry>) -> io::Result<()> {
        for item in std::fs::read_dir(dir)? {
            let item = item?;
            let metadata = item.metadata()?;
            let path = format!("{prefix}{}", item.file_name().to_string_lossy());
            if metadata.is_dir() {
                self.walk(&item.path(), &format!("{path}/"), entries)?;
            } else {
                entries.push(Entry {
                    path,
                    size: metadata.len(),
                    modified: metadata.modified().ok(),
                });
            }
        }
        Ok(())
    }
}

impl Vfs for LocalDir {
    fn list(&self) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        self.walk(&self.root, "", &mut entries)?;
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn ReadSeek>> {
        Ok(Box::new(File::open(self.root.join(check(path)?))?))
    }

    fn list_folder(&self, folder: &str) -> io::Result<Vec<Entry>> {
        let folder = folder.trim_end_matches('/');
        let directory = if folder.is_empty() {
            self.root.clone()
        } else {
            self.root.join(check(folder)?)
        };
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let mut entries = Vec::new();
        for item in std::fs::read_dir(directory)? {
            let item = item?;
            let metadata = item.metadata()?;
            if metadata.is_file() {
                entries.push(Entry {
                    path: format!("{prefix}{}", item.file_name().to_string_lossy()),
                    size: metadata.len(),
                    modified: metadata.modified().ok(),
                });
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("molviz-vfs-{name}-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.xyz"), "abc").unwrap();
        fs::write(dir.join("sub").join("b.out"), "hello").unwrap();
        dir
    }

    #[test]
    fn lists_files_recursively() {
        let dir = temp_dir("list");
        let entries = LocalDir::new(&dir).list().unwrap();
        let paths: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["a.xyz", "sub/b.out"]);
        assert_eq!(entries[1].size, 5);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn opens_with_random_access() {
        let dir = temp_dir("open");
        let mut file = LocalDir::new(&dir).open("sub/b.out").unwrap();
        file.seek(io::SeekFrom::Start(2)).unwrap();
        let mut rest = String::new();
        file.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "llo");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_one_folder() {
        let dir = temp_dir("folder");
        let source = LocalDir::new(&dir);
        let root: Vec<_> = source
            .list_folder("")
            .unwrap()
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(root, ["a.xyz"]);
        let sub: Vec<_> = source
            .list_folder("sub")
            .unwrap()
            .into_iter()
            .map(|e| e.path)
            .collect();
        assert_eq!(sub, ["sub/b.out"]);
        assert_eq!(parent("sub/b.out"), "sub");
        assert_eq!(parent("a.xyz"), "");
        assert!(source.list_folder("..").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refuses_to_leave_the_root() {
        let dir = temp_dir("escape");
        let source = LocalDir::new(&dir);
        assert!(source.open("../a.xyz").is_err());
        assert!(source.open("sub/../../a.xyz").is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
