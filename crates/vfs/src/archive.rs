//! Archives as sources: zip, tar and gzipped tar. An entry is read into memory when opened, since
//! neither a compressed entry nor a gzipped stream can be read from the middle.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::Mutex;

use crate::{Entry, ReadSeek, Vfs};

/// What kind of archive a name says a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
}

impl ArchiveKind {
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.to_lowercase();
        if name.ends_with(".zip") {
            Some(Self::Zip)
        } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            Some(Self::TarGz)
        } else if name.ends_with(".tar") {
            Some(Self::Tar)
        } else {
            None
        }
    }
}

/// Opens an archive of `kind` as a source.
pub fn open_archive(kind: ArchiveKind, file: Box<dyn ReadSeek>) -> io::Result<Box<dyn Vfs>> {
    Ok(match kind {
        ArchiveKind::Zip => Box::new(ZipSource::new(file)?),
        ArchiveKind::Tar => Box::new(TarSource::new(file, false)?),
        ArchiveKind::TarGz => Box::new(TarSource::new(file, true)?),
    })
}

fn not_found(path: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no {path} in the archive"))
}

/// Entry paths as the source shows them: no leading "./" or "/", and none that leave the root.
fn clean(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./").trim_start_matches('/');
    let safe = !path.is_empty() && path.split('/').all(|part| part != ".." && !part.is_empty());
    safe.then(|| path.to_owned())
}

pub struct ZipSource {
    archive: Mutex<zip::ZipArchive<Box<dyn ReadSeek>>>,
    entries: Vec<(Entry, usize)>,
}

impl ZipSource {
    pub fn new(file: Box<dyn ReadSeek>) -> io::Result<Self> {
        let mut archive = zip::ZipArchive::new(file).map_err(io::Error::other)?;
        let mut entries = Vec::new();
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index).map_err(io::Error::other)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().map_err(io::Error::other)?;
            if let Some(path) = clean(&name) {
                entries.push((
                    Entry {
                        path,
                        size: entry.size(),
                        modified: None,
                    },
                    index,
                ));
            }
        }
        entries.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        Ok(Self {
            archive: Mutex::new(archive),
            entries,
        })
    }
}

impl Vfs for ZipSource {
    fn list(&self) -> io::Result<Vec<Entry>> {
        Ok(self.entries.iter().map(|(e, _)| e.clone()).collect())
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn ReadSeek>> {
        let index = self
            .entries
            .iter()
            .find(|(e, _)| e.path == path)
            .map(|&(_, i)| i)
            .ok_or_else(|| not_found(path))?;
        let mut archive = self.archive.lock().unwrap_or_else(|p| p.into_inner());
        let mut entry = archive.by_index(index).map_err(io::Error::other)?;
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes)?;
        Ok(Box::new(Cursor::new(bytes)))
    }
}

pub struct TarSource {
    file: Mutex<Box<dyn ReadSeek>>,
    gzipped: bool,
    entries: Vec<Entry>,
}

impl TarSource {
    pub fn new(mut file: Box<dyn ReadSeek>, gzipped: bool) -> io::Result<Self> {
        let mut entries = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        {
            let reader = Self::reader(&mut file, gzipped);
            let mut archive = tar::Archive::new(reader);
            for entry in archive.entries()? {
                let entry = entry?;
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                let name = entry.path()?.to_string_lossy().into_owned();
                if let Some(path) = clean(&name) {
                    let modified = entry
                        .header()
                        .mtime()
                        .ok()
                        .map(|s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s));
                    entries.push(Entry {
                        path,
                        size: entry.size(),
                        modified,
                    });
                }
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self {
            file: Mutex::new(file),
            gzipped,
            entries,
        })
    }

    fn reader<'a>(file: &'a mut Box<dyn ReadSeek>, gzipped: bool) -> Box<dyn Read + 'a> {
        if gzipped {
            Box::new(flate2::read::GzDecoder::new(file))
        } else {
            Box::new(file)
        }
    }
}

impl Vfs for TarSource {
    fn list(&self) -> io::Result<Vec<Entry>> {
        Ok(self.entries.clone())
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn ReadSeek>> {
        if !self.entries.iter().any(|e| e.path == path) {
            return Err(not_found(path));
        }
        let mut file = self.file.lock().unwrap_or_else(|p| p.into_inner());
        file.seek(SeekFrom::Start(0))?;
        let mut archive = tar::Archive::new(Self::reader(&mut file, self.gzipped));
        for entry in archive.entries()? {
            let mut entry = entry?;
            let name = entry.path()?.to_string_lossy().into_owned();
            if clean(&name).as_deref() == Some(path) {
                let mut bytes = Vec::with_capacity(entry.size() as usize);
                entry.read_to_end(&mut bytes)?;
                return Ok(Box::new(Cursor::new(bytes)));
            }
        }
        Err(not_found(path))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn tar_bytes() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, body) in [
            ("run/a.xyz", "abc"),
            ("run/sub/b.out", "hello"),
            ("../evil", "x"),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(1_700_000_000);
            // Written raw, as a hostile archive would.
            header.as_gnu_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_cksum();
            builder.append(&header, body.as_bytes()).unwrap();
        }
        builder.into_inner().unwrap()
    }

    fn read(source: &dyn Vfs, path: &str) -> String {
        let mut text = String::new();
        source
            .open(path)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        text
    }

    #[test]
    fn tar_and_gzipped_tar() {
        let plain = tar_bytes();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&plain).unwrap();
        let gzipped = gz.finish().unwrap();
        for (bytes, kind) in [(plain, ArchiveKind::Tar), (gzipped, ArchiveKind::TarGz)] {
            let source = open_archive(kind, Box::new(Cursor::new(bytes))).unwrap();
            let paths: Vec<_> = source.list().unwrap().into_iter().map(|e| e.path).collect();
            assert_eq!(paths, ["run/a.xyz", "run/sub/b.out"], "{kind:?}");
            assert_eq!(read(source.as_ref(), "run/sub/b.out"), "hello");
            let folder: Vec<_> = source
                .list_folder("run")
                .unwrap()
                .into_iter()
                .map(|e| e.path)
                .collect();
            assert_eq!(folder, ["run/a.xyz"]);
            assert!(source.open("../evil").is_err());
        }
    }

    #[test]
    fn zip_with_deflated_entries() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file("job/water.xyz", options).unwrap();
        writer.write_all(b"3\nwater\nO 0 0 0\n").unwrap();
        writer.add_directory("job/empty/", options).unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let source = open_archive(ArchiveKind::Zip, Box::new(Cursor::new(bytes))).unwrap();
        let entries = source.list().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].size, 16);
        assert_eq!(
            read(source.as_ref(), "job/water.xyz"),
            "3\nwater\nO 0 0 0\n"
        );
    }

    #[test]
    fn kinds_from_names() {
        assert_eq!(ArchiveKind::from_name("a.ZIP"), Some(ArchiveKind::Zip));
        assert_eq!(ArchiveKind::from_name("a.tar.gz"), Some(ArchiveKind::TarGz));
        assert_eq!(ArchiveKind::from_name("a.tgz"), Some(ArchiveKind::TarGz));
        assert_eq!(ArchiveKind::from_name("a.tar"), Some(ArchiveKind::Tar));
        assert_eq!(ArchiveKind::from_name("a.xyz"), None);
    }
}
