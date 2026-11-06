//! Folders on a WebDAV server, such as a Nextcloud share, with a cache on disk: files once
//! opened open again without the network, and so does the listing.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use quick_xml::events::Event;
use ureq::http::{Method, Request};

use crate::{Entry, ReadSeek, Vfs, check};

const TIMEOUT: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The listing as last fetched, in the cache folder.
const LISTING: &str = "listing.tsv";
/// The version of each file downloaded, in the cache folder.
const DOWNLOADED: &str = "downloaded.tsv";
const FILES: &str = "files";
/// Requests sent at once when fetching the beginnings of many files.
const PARALLEL_REQUESTS: usize = 6;
const PROPFIND_BODY: &[u8] = br#"<?xml version="1.0"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/><d:getetag/></d:prop></d:propfind>"#;

/// Where a WebDAV folder is and how to get in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    /// The URL of the folder, ending in `/`.
    pub url: String,
    pub user: String,
    pub password: String,
}

impl Remote {
    /// The WebDAV folder of a Nextcloud or ownCloud public link, as
    /// `https://host/index.php/s/TOKEN` or `https://host/s/TOKEN`, with the password of the
    /// share if it has one.
    pub fn from_share_link(link: &str, password: &str) -> Option<Self> {
        let link = link.trim();
        let (scheme, rest) = link.split_once("://")?;
        if scheme != "https" && scheme != "http" {
            return None;
        }
        let rest = rest.split(['?', '#']).next()?;
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let at = parts.iter().position(|&p| p == "s")?;
        let token = *parts.get(at + 1)?;
        if token.is_empty() || !token.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let mut prefix: Vec<&str> = parts[..at].to_vec();
        if prefix.last() == Some(&"index.php") {
            prefix.pop();
        }
        let prefix: String = prefix.iter().map(|p| format!("/{p}")).collect();
        Some(Self {
            url: format!("{scheme}://{host}{prefix}/public.php/webdav/"),
            user: token.to_owned(),
            password: password.to_owned(),
        })
    }

    /// A WebDAV folder by its URL, as `https://host/remote.php/dav/files/USER/`.
    pub fn folder(url: &str, user: &str, password: &str) -> Self {
        let url = url.trim();
        Self {
            url: if url.ends_with('/') {
                url.to_owned()
            } else {
                format!("{url}/")
            },
            user: user.to_owned(),
            password: password.to_owned(),
        }
    }

    /// The path part of the URL, as the server writes it in `href`s.
    fn root_path(&self) -> &str {
        let rest = self.url.split_once("://").map_or("", |(_, r)| r);
        rest.find('/').map_or("/", |at| &rest[at..])
    }

    fn authorization(&self) -> Option<String> {
        if self.user.is_empty() && self.password.is_empty() {
            return None;
        }
        let pair = format!("{}:{}", self.user, self.password);
        Some(format!("Basic {}", base64(pair.as_bytes())))
    }
}

#[derive(Debug, Clone, PartialEq)]
struct RemoteFile {
    entry: Entry,
    etag: String,
}

/// A WebDAV folder as a source of files. Files are downloaded into the cache when first opened
/// and again when the server has a newer version.
pub struct WebDav {
    remote: Remote,
    agent: ureq::Agent,
    files: Vec<RemoteFile>,
    cache: Option<PathBuf>,
    /// Whether the server could not be reached, so that only cached files open.
    offline: bool,
    /// The beginnings of files read to find their formats, so that each is fetched once.
    heads: Mutex<HashMap<String, Vec<u8>>>,
    /// The version of each cached file.
    downloaded: Mutex<HashMap<String, String>>,
}

impl WebDav {
    /// Lists the folder. Without a connection, the listing cached in `cache` stands in, and the
    /// source works offline with the files cached there.
    pub fn connect(remote: Remote, cache: Option<PathBuf>) -> io::Result<Self> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .allow_non_standard_methods(true)
            .timeout_global(Some(TIMEOUT))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .user_agent("molviz")
            .build()
            .into();
        let mut source = Self {
            remote,
            agent,
            files: Vec::new(),
            cache,
            offline: false,
            heads: Mutex::default(),
            downloaded: Mutex::default(),
        };
        if let Some(cache) = &source.cache {
            let downloaded = read_table(&cache.join(DOWNLOADED))
                .into_iter()
                .filter_map(|row| Some((row.first()?.clone(), row.get(1)?.clone())))
                .collect();
            source.downloaded = Mutex::new(downloaded);
        }
        match source.fetch_listing() {
            Ok(files) => {
                source.files = files;
                source.save_listing();
            }
            Err(error) if is_network(&error) => {
                let cached = source.cached_listing().ok_or(error)?;
                source.files = cached;
                source.offline = true;
            }
            Err(error) => return Err(error),
        }
        Ok(source)
    }

    /// Whether the server was out of reach, so that the listing and the files are those cached.
    pub fn is_offline(&self) -> bool {
        self.offline
    }

    fn request(&self, method: &str, path: &str) -> ureq::http::request::Builder {
        let mut builder = Request::builder()
            .method(Method::from_bytes(method.as_bytes()).expect("a valid method"))
            .uri(format!("{}{}", self.remote.url, encode_path(path)));
        if let Some(authorization) = self.remote.authorization() {
            builder = builder.header("Authorization", authorization);
        }
        builder
    }

    /// Every file under the folder: with one request where the server allows it, else folder by
    /// folder.
    fn fetch_listing(&self) -> io::Result<Vec<RemoteFile>> {
        let mut files = Vec::new();
        match self.propfind("", "infinity") {
            Ok(found) => files.extend(
                found
                    .into_iter()
                    .filter_map(|(file, folder)| (!folder).then_some(file)),
            ),
            // Servers may refuse a listing of everything at once.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && !self.forbidden() => {
                let mut folders = vec![String::new()];
                while let Some(folder) = folders.pop() {
                    for (file, is_folder) in self.propfind(&folder, "1")? {
                        if is_folder {
                            if file.entry.path != folder {
                                folders.push(file.entry.path);
                            }
                        } else {
                            files.push(file);
                        }
                    }
                }
            }
            Err(error) => return Err(error),
        }
        files.sort_by(|a, b| a.entry.path.cmp(&b.entry.path));
        Ok(files)
    }

    /// Whether the folder itself is closed to us, as with a wrong password.
    fn forbidden(&self) -> bool {
        self.propfind("", "0").is_err()
    }

    /// The items in `folder` to `depth`, each with whether it is a folder.
    fn propfind(&self, folder: &str, depth: &str) -> io::Result<Vec<(RemoteFile, bool)>> {
        let request = self
            .request("PROPFIND", folder)
            .header("Depth", depth)
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(PROPFIND_BODY)
            .map_err(io::Error::other)?;
        let mut response = self.agent.run(request).map_err(http_error)?;
        let body = response
            .body_mut()
            .with_config()
            .limit(256 << 20)
            .read_to_vec()
            .map_err(http_error)?;
        parse_multistatus(&body, self.remote.root_path())
    }

    fn cached_listing(&self) -> Option<Vec<RemoteFile>> {
        let cache = self.cache.as_ref()?;
        let rows = read_table(&cache.join(LISTING));
        if rows.is_empty() {
            return None;
        }
        Some(
            rows.into_iter()
                .filter_map(|row| {
                    let [path, size, modified, etag] = row.as_slice() else {
                        return None;
                    };
                    Some(RemoteFile {
                        entry: Entry {
                            path: path.clone(),
                            size: size.parse().ok()?,
                            modified: modified
                                .parse()
                                .ok()
                                .map(|s| UNIX_EPOCH + Duration::from_secs(s)),
                        },
                        etag: etag.clone(),
                    })
                })
                .collect(),
        )
    }

    fn save_listing(&self) {
        let Some(cache) = &self.cache else { return };
        let rows: Vec<Vec<String>> = self
            .files
            .iter()
            .map(|file| {
                let modified = file
                    .entry
                    .modified
                    .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                    .map_or(String::new(), |d| d.as_secs().to_string());
                vec![
                    file.entry.path.clone(),
                    file.entry.size.to_string(),
                    modified,
                    file.etag.clone(),
                ]
            })
            .collect();
        // The cache only saves time: failing to write it is no error.
        let _ = write_table(&cache.join(LISTING), &rows);
    }

    fn file(&self, path: &str) -> io::Result<&RemoteFile> {
        self.files
            .iter()
            .find(|f| f.entry.path == path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no file {path}")))
    }

    fn cached_path(&self, path: &str) -> Option<PathBuf> {
        Some(self.cache.as_ref()?.join(FILES).join(check(path).ok()?))
    }

    /// The cached copy, if it is the version the listing has.
    fn fresh_copy(&self, file: &RemoteFile) -> Option<PathBuf> {
        let cached = self.cached_path(&file.entry.path)?;
        let downloaded = self.downloaded.lock().ok()?;
        let version = downloaded.get(&file.entry.path)?;
        (version == &file.etag && cached.is_file()).then_some(cached)
    }

    /// Downloads a file into the cache, or into memory without one.
    fn download(&self, file: &RemoteFile) -> io::Result<Box<dyn ReadSeek>> {
        let request = self
            .request("GET", &file.entry.path)
            .body(())
            .map_err(io::Error::other)?;
        let response = self.agent.run(request).map_err(http_error)?;
        let mut reader = response.into_body().into_reader();
        let Some(cached) = self.cached_path(&file.entry.path) else {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            return Ok(Box::new(Cursor::new(bytes)));
        };
        if let Some(folder) = cached.parent() {
            fs::create_dir_all(folder)?;
        }
        // Into a temporary file first, so that a broken download leaves no truncated copy.
        let partial = cached.with_extension("molviz-partial");
        {
            let mut out = File::create(&partial)?;
            io::copy(&mut reader, &mut out)?;
            out.flush()?;
        }
        fs::rename(&partial, &cached)?;
        if let Ok(mut downloaded) = self.downloaded.lock() {
            downloaded.insert(file.entry.path.clone(), file.etag.clone());
            if let Some(cache) = &self.cache {
                let rows: Vec<Vec<String>> = downloaded
                    .iter()
                    .map(|(path, etag)| vec![path.clone(), etag.clone()])
                    .collect();
                let _ = write_table(&cache.join(DOWNLOADED), &rows);
            }
        }
        Ok(Box::new(File::open(cached)?))
    }
}

impl Vfs for WebDav {
    fn list(&self) -> io::Result<Vec<Entry>> {
        Ok(self.files.iter().map(|f| f.entry.clone()).collect())
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn ReadSeek>> {
        let file = self.file(path)?;
        if let Some(cached) = self.fresh_copy(file) {
            return Ok(Box::new(File::open(cached)?));
        }
        if self.offline {
            // An older copy beats none.
            if let Some(cached) = self.cached_path(path).filter(|p| p.is_file()) {
                return Ok(Box::new(File::open(cached)?));
            }
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                format!("{path} was not downloaded while online"),
            ));
        }
        self.download(file)
    }

    /// The first `length` bytes, by a range request, unless the file is cached.
    fn open_head(&self, path: &str, length: u64) -> io::Result<Box<dyn ReadSeek>> {
        let file = self.file(path)?;
        if self.offline || self.fresh_copy(file).is_some() || file.entry.size <= length {
            return self.open(path);
        }
        if let Some(head) = self.heads.lock().ok().and_then(|h| h.get(path).cloned()) {
            return Ok(Box::new(Cursor::new(head)));
        }
        self.fetch_head(path, length)
    }

    /// Fetches the heads of many files on a few connections at once: each request waits for
    /// the server more than for the bytes.
    fn prefetch_heads(&self, paths: &[&str], length: u64) {
        if self.offline {
            return;
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..PARALLEL_REQUESTS.min(paths.len()) {
                scope.spawn(|| {
                    loop {
                        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&path) = paths.get(at) else { break };
                        // Errors show again when the file is opened.
                        let _ = self.open_head(path, length);
                    }
                });
            }
        });
    }
}

impl WebDav {
    fn fetch_head(&self, path: &str, length: u64) -> io::Result<Box<dyn ReadSeek>> {
        let request = self
            .request("GET", path)
            .header("Range", format!("bytes=0-{}", length - 1))
            .body(())
            .map_err(io::Error::other)?;
        let response = self.agent.run(request).map_err(http_error)?;
        // A server that ignores the range sends everything: read what was asked for and stop.
        let mut head = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(length)
            .read_to_end(&mut head)?;
        if let Ok(mut heads) = self.heads.lock() {
            heads.insert(path.to_owned(), head.clone());
        }
        Ok(Box::new(Cursor::new(head)))
    }
}

/// Whether an error means the server could not be reached, rather than that it said no.
fn is_network(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotConnected
            | io::ErrorKind::TimedOut
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkUnreachable
    )
}

fn http_error(error: ureq::Error) -> io::Error {
    match error {
        ureq::Error::StatusCode(401) => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the server asks for a password, or the password is wrong",
        ),
        ureq::Error::StatusCode(403) => {
            io::Error::new(io::ErrorKind::PermissionDenied, "the server refused access")
        }
        ureq::Error::StatusCode(404) => io::Error::new(
            io::ErrorKind::NotFound,
            "no such folder: the link may have expired",
        ),
        ureq::Error::StatusCode(code) => {
            io::Error::other(format!("the server answered with HTTP status {code}"))
        }
        ureq::Error::Io(error) => error,
        ureq::Error::Timeout(_) => {
            io::Error::new(io::ErrorKind::TimedOut, "the server is slow to answer")
        }
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => {
            io::Error::new(io::ErrorKind::NotConnected, "the server is out of reach")
        }
        other => io::Error::other(other.to_string()),
    }
}

/// The files and folders of a WebDAV `multistatus` answer, with paths relative to `root`, the
/// path of the folder listed.
fn parse_multistatus(xml: &[u8], root: &str) -> io::Result<Vec<(RemoteFile, bool)>> {
    let invalid =
        |e: &dyn std::fmt::Display| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut found = Vec::new();
    let mut buffer = Vec::new();
    // The text of the element being read, entities and all.
    let mut text = String::new();
    let mut href = String::new();
    let mut size = 0;
    let mut modified = None;
    let mut etag = String::new();
    let mut folder = false;
    let root = percent_decode(root);
    loop {
        match reader
            .read_event_into(&mut buffer)
            .map_err(|e| invalid(&e))?
        {
            Event::Start(start) => {
                text.clear();
                match local_name(start.name().as_ref()) {
                    "response" => {
                        (href, size, modified, etag, folder) =
                            (String::new(), 0, None, String::new(), false);
                    }
                    "collection" => folder = true,
                    _ => {}
                }
            }
            Event::Empty(empty) => {
                if local_name(empty.name().as_ref()) == "collection" {
                    folder = true;
                }
            }
            Event::Text(part) => text.push_str(&part.xml10_content()),
            Event::CData(part) => text.push_str(&part.into_inner()),
            Event::GeneralRef(reference) => {
                let name = reference.into_inner();
                text.push_str(match name.as_ref() {
                    "quot" => "\"",
                    "amp" => "&",
                    "apos" => "'",
                    "lt" => "<",
                    "gt" => ">",
                    _ => "",
                });
                if let Some(code) = name.strip_prefix('#') {
                    let value = match code.strip_prefix('x') {
                        Some(hex) => u32::from_str_radix(hex, 16).ok(),
                        None => code.parse().ok(),
                    };
                    text.extend(value.and_then(char::from_u32));
                }
            }
            Event::End(end) => {
                let value = text.trim();
                match local_name(end.name().as_ref()) {
                    "href" => href = value.to_owned(),
                    "getcontentlength" => size = value.parse().unwrap_or(0),
                    "getlastmodified" => modified = parse_http_date(value),
                    "getetag" => etag = value.trim_matches('"').to_owned(),
                    "response" => {
                        let path = percent_decode(&href);
                        let relative = path
                            .strip_prefix(&root)
                            .or_else(|| path.split_once(&root).map(|(_, r)| r))
                            .unwrap_or(&path)
                            .trim_matches('/')
                            .to_owned();
                        found.push((
                            RemoteFile {
                                entry: Entry {
                                    path: relative,
                                    size,
                                    modified,
                                },
                                etag: etag.clone(),
                            },
                            folder,
                        ));
                    }
                    _ => {}
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    Ok(found)
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// "Thu, 05 Nov 2026 22:57:39 GMT".
fn parse_http_date(text: &str) -> Option<SystemTime> {
    let parts: Vec<&str> = text.split_whitespace().collect();
    let [_, day, month, year, time, ..] = parts.as_slice() else {
        return None;
    };
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS.iter().position(|m| m == month)? as i64 + 1;
    let (day, year): (i64, i64) = (day.parse().ok()?, year.parse().ok()?);
    let hms: Vec<i64> = time.split(':').filter_map(|p| p.parse().ok()).collect();
    let [h, m, s] = hms.as_slice() else {
        return None;
    };
    // Days from the civil date, after Howard Hinnant.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + h * 3600 + m * 60 + s;
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(seconds).ok()?))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = text
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Escapes a path for a URL, keeping its slashes.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - chunk.len()));
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Rows of tab-separated fields; missing or unreadable reads as empty.
fn read_table(path: &Path) -> Vec<Vec<String>> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .collect()
}

fn write_table(path: &Path, rows: &[Vec<String>]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let text: String = rows.iter().map(|row| row.join("\t") + "\n").collect();
    let partial = path.with_extension("partial");
    fs::write(&partial, text)?;
    fs::rename(partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_links() {
        let remote = Remote::from_share_link(
            "https://cloud.example.org/storage/index.php/s/Ab12Cd34Ef56Gh7",
            "",
        )
        .unwrap();
        assert_eq!(
            remote.url,
            "https://cloud.example.org/storage/public.php/webdav/"
        );
        assert_eq!(remote.user, "Ab12Cd34Ef56Gh7");
        assert_eq!(remote.root_path(), "/storage/public.php/webdav/");
        let short =
            Remote::from_share_link("https://cloud.example.org/s/Ab12?dir=/x", "pw").unwrap();
        assert_eq!(short.url, "https://cloud.example.org/public.php/webdav/");
        assert_eq!(short.password, "pw");
        assert!(Remote::from_share_link("https://example.org/files/a", "").is_none());
        assert!(Remote::from_share_link("ftp://example.org/s/abc", "").is_none());
    }

    #[test]
    fn multistatus_of_nextcloud() {
        let xml = br#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:s="http://sabredav.org/ns"><d:response><d:href>/storage/public.php/webdav/</d:href><d:propstat><d:prop><d:getlastmodified>Thu, 05 Nov 2026 22:57:53 GMT</d:getlastmodified><d:resourcetype><d:collection/></d:resourcetype><d:getetag>&quot;6aed09f1ab885&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response><d:response><d:href>/storage/public.php/webdav/sub%20dir/cf2h%C3%A9.log</d:href><d:propstat><d:prop><d:getlastmodified>Thu, 05 Nov 2026 22:57:39 GMT</d:getlastmodified><d:getcontentlength>319403</d:getcontentlength><d:resourcetype/><d:getetag>&quot;8e7664d5&quot;</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat><d:propstat><d:prop><d:quota/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response></d:multistatus>"#;
        let found = parse_multistatus(xml, "/storage/public.php/webdav/").unwrap();
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].0.entry.path, "");
        assert!(found[0].1);
        let file = &found[1].0;
        assert_eq!(file.entry.path, "sub dir/cf2hé.log");
        assert_eq!(file.entry.size, 319_403);
        assert_eq!(file.etag, "8e7664d5");
        assert!(!found[1].1);
        let seconds = file
            .entry
            .modified
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(seconds, 1_793_919_459);
    }

    #[test]
    fn encodings() {
        assert_eq!(base64(b"user:"), "dXNlcjo=");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(encode_path("sub dir/a+b.log"), "sub%20dir/a%2Bb.log");
        assert_eq!(percent_decode("a%20b%C3%A9"), "a bé");
    }

    #[test]
    fn http_dates() {
        let date = parse_http_date("Thu, 01 Jan 1970 00:01:00 GMT").unwrap();
        assert_eq!(date, UNIX_EPOCH + Duration::from_secs(60));
    }
}
