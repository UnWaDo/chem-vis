use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use eframe::egui;

/// Something for the app to open, from a picker, another app or the system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Open(PathBuf),
    /// The file could not be got at, for the user to read.
    Failed(String),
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
        assert_eq!(
            inbox.take(),
            [Incoming::Open("a.xyz".into()), Incoming::Failed("b".into())]
        );
        assert!(inbox.take().is_empty());
    }
}
