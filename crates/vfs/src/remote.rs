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
        if host.is_empty() || host.contains('@') {
            return None;
        }
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        if parts.contains(&"remote.php") {
            return None;
        }
        let (prefix, token) = match parts.as_slice() {
            [prefix @ .., "s", token] | [prefix @ .., "s", token, "download"] => (prefix, *token),
            _ => return None,
        };
        if token.is_empty()
            || !token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return None;
        }
        let prefix = prefix.strip_suffix(&["index.php"]).unwrap_or(prefix);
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
