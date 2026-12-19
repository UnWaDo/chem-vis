use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use eframe::egui;
use molviz_vfs::Vfs;

/// Something for the app to open, from a picker, another app or the system.
pub enum Incoming {
    /// A module installation (empty ID) or a file picked for a specific reader.
    Extension {
        id: String,
        data: Result<Vec<u8>, String>,
    },
    Cube {
        generation: u32,
        name: String,
        file: Box<dyn molviz_vfs::ReadSeek>,
    },
    /// A file, or a folder or an archive as a project, of the local file system.
    Open(PathBuf),
    /// Contents of a file supplied by the browser picker.
    Bytes {
        name: String,
        key: String,
        bytes: Vec<u8>,
    },
    /// A project in a source of the platform's own, as a folder that Android grants access to.
    Project {
        name: String,
        /// What reopens it later, as a URI.
        key: String,
        vfs: Box<dyn Vfs>,
    },
    /// The file could not be got at, for the user to read.
    Failed(String),
    /// Clipboard text explicitly requested by the link form on platforms with native access.
    PasteLink(String),
}

impl Incoming {
    pub fn extension(id: &str, file: impl std::io::Read) -> Self {
        #[cfg(feature = "plugins")]
        let data = {
            use molviz_app::extensions::{MAX_INPUT, MAX_MODULE, read_bounded};
            read_bounded(file, if id.is_empty() { MAX_MODULE } else { MAX_INPUT })
        };
        #[cfg(not(feature = "plugins"))]
        let data = {
            let _ = file;
            Err("WebAssembly support is not included in this build".into())
        };
        Self::Extension {
            id: id.into(),
            data,
        }
    }
}

/// Where the platform puts what the app should open. It may be filled from any thread.
#[derive(Clone, Default)]
pub struct Inbox(Arc<Mutex<InboxState>>);

#[derive(Default)]
struct InboxState {
    items: Vec<Incoming>,
    context: Option<egui::Context>,
}

impl Inbox {
    pub fn push(&self, item: Incoming) {
        let mut state = self.lock();
        state.items.push(item);
        if let Some(context) = &state.context {
            context.request_repaint();
        }
    }

    /// Asks the UI to draw again, as when something it reads has changed.
    pub fn wake(&self) {
        if let Some(context) = &self.lock().context {
            context.request_repaint();
        }
    }

    pub(crate) fn take(&self) -> Vec<Incoming> {
        std::mem::take(&mut self.lock().items)
    }

    /// Lets a push wake the UI up.
    pub(crate) fn attach(&self, context: &egui::Context) {
        self.lock().context = Some(context.clone());
    }

    fn lock(&self) -> MutexGuard<'_, InboxState> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_keeps_items_in_order() {
        let inbox = Inbox::default();
        let other = inbox.clone();
        other.push(Incoming::Open("a.xyz".into()));
        other.push(Incoming::Failed("b".into()));
        let items = inbox.take();
        assert!(matches!(&items[0], Incoming::Open(path) if path.as_os_str() == "a.xyz"));
        assert!(matches!(&items[1], Incoming::Failed(message) if message == "b"));
        assert!(inbox.take().is_empty());
    }
}
