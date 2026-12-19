//! A generated document takes the regular viewer's place. The source document
//! and any unsaved editor work are suspended until the user goes back.
use super::*;

struct Previous {
    viewer: Viewer,
    #[cfg(feature = "editor")]
    editor: Option<editor::EditorPane>,
    source: source::SourceView,
    panel: PanelTab,
    side_panel: bool,
    #[cfg(feature = "view")]
    view_open: bool,
    spectrum: bool,
    uv_spectrum: bool,
    uv_state: Option<usize>,
    plot: bool,
    atom_types: bool,
    series_choice: usize,
    /// The active document was exported directly from this editor.
    snapshot: bool,
}

impl Previous {
    fn has_editor(&self) -> bool {
        #[cfg(feature = "editor")]
        {
            self.editor.is_some()
        }
        #[cfg(not(feature = "editor"))]
        {
            false
        }
    }
}

#[derive(Default)]
pub(super) struct Navigation {
    path: Vec<Previous>,
    action: Option<Action>,
}

enum Action {
    Back,
    #[cfg(feature = "plugins")]
    Transformed(Box<Viewer>),
    #[cfg(feature = "editor")]
    ResumeEditing,
    #[cfg(all(
        feature = "editor",
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    UseGeometry,
}

impl Navigation {
    #[cfg(feature = "plugins")]
    pub fn transformed(&mut self, next: Viewer) {
        self.action = Some(Action::Transformed(Box::new(next)));
    }

    #[cfg(feature = "editor")]
    pub fn is_snapshot(&self) -> bool {
        self.path.last().is_some_and(|p| p.snapshot)
    }

    pub fn can_go_back(&self) -> bool {
        !self.path.is_empty()
    }

    pub fn has_editor(&self) -> bool {
        self.path.iter().any(Previous::has_editor)
    }

    /// Opening a file replaces generated results. Keep a route to any unsaved draft.
    pub fn external_document(&mut self) {
        self.action = None;
        if let Some(i) = self.path.iter().rposition(Previous::has_editor) {
            self.path.truncate(i + 1);
            self.path[i].snapshot = false;
        } else {
            self.path.clear();
        }
    }

    pub fn back_button(&mut self, ui: &mut egui::Ui, labels: bool) {
        let Some(previous) = self.path.last() else {
            return;
        };
        let target = if previous.has_editor() {
            "Back to editor".into()
        } else {
            format!(
                "Back to {}",
                previous.viewer.name().unwrap_or("original document")
            )
        };
        if ui
            .add(Icon::Back.button(if labels { "Back" } else { "" }))
            .accessible_name(&target)
            .on_hover_text(target)
            .clicked()
        {
            self.action = Some(Action::Back);
        }
    }

    #[cfg(feature = "editor")]
    pub fn resume_editing(&mut self) {
        self.action = Some(Action::ResumeEditing);
    }
}

impl MolvizApp {
    /// A drop or an asynchronous file picker can arrive while a draft is open.
    /// Load it with the real storage, but leave the editor's source intact.
    pub(super) fn open_incoming_document(&mut self, load: impl FnOnce(&mut Viewer)) {
        if !self.editing() {
            load(&mut self.viewer);
            self.after_open();
            return;
        }

        let mut previous = Viewer::new();
        previous.inherit_view(&self.viewer);
        self.viewer.exchange_document(&mut previous);
        load(&mut self.viewer);
        if let Some(error) = self.viewer.error.take() {
            self.viewer.exchange_document(&mut previous);
            self.viewer.error = Some(error);
            return;
        }
        self.suspend_previous(previous, false);
    }

    #[cfg(any(feature = "plugins", feature = "editor", feature = "calculation"))]
    pub(super) fn open_generated(&mut self, mut next: Viewer, snapshot: bool) {
        self.viewer.exchange_document(&mut next);
        self.suspend_previous(next, snapshot);
    }

    fn suspend_previous(&mut self, viewer: Viewer, snapshot: bool) {
        #[cfg(feature = "editor")]
        if let Some(editor) = &mut self.editor {
            editor.prepare_to_leave();
        }
        self.navigation.path.push(Previous {
            viewer,
            #[cfg(feature = "editor")]
            editor: self.editor.take(),
            source: std::mem::take(&mut self.source),
            panel: self.panel_tab,
            side_panel: self.side_panel,
            #[cfg(feature = "view")]
            view_open: std::mem::take(&mut self.view_panel.open),
            spectrum: self.spectrum,
            uv_spectrum: self.uv_spectrum,
            uv_state: self.uv_state,
            plot: self.plot_window,
            atom_types: self.atom_types,
            series_choice: self.series_choice,
            snapshot,
        });
        self.reset_document_ui();
    }

    fn go_back(&mut self) {
        let Some(mut prior) = self.navigation.path.pop() else {
            return;
        };
        self.viewer.exchange_document(&mut prior.viewer);
        #[cfg(feature = "editor")]
        {
            self.editor = prior.editor;
        }
        #[cfg(feature = "editor")]
        if let Some(editor) = &mut self.editor {
            editor.model.refresh_scene();
        }
        #[cfg(feature = "view")]
        {
            self.view_panel.new_document();
            self.view_panel.open = prior.view_open && self.viewer.module_enabled(Builtin::View);
        }
        self.document_generation = self.document_generation.wrapping_add(1);
        self.source = prior.source;
        self.panel_tab = prior.panel;
        self.side_panel = prior.side_panel;
        self.drawer = false;
        self.player.playing = false;
        self.spectrum = prior.spectrum;
        self.uv_spectrum = prior.uv_spectrum;
        self.uv_state = prior.uv_state;
        self.atom_types = prior.atom_types;
        self.plot_window = prior.plot;
        self.series_choice = prior.series_choice;
    }

    /// Complete transitions outside the panel closures. The frame must never
    /// start with one document's toolbar and end with another document's data.
    pub(super) fn finish_navigation(&mut self, context: &egui::Context) {
        let Some(action) = self.navigation.action.take() else {
            return;
        };
        match action {
            Action::Back => self.go_back(),
            #[cfg(feature = "plugins")]
            Action::Transformed(next) => self.open_generated(*next, false),
            #[cfg(feature = "editor")]
            Action::ResumeEditing => {
                let view = self.viewer.capture_view(true);
                self.go_back();
                if let Some(editor) = &mut self.editor {
                    editor
                        .model
                        .configure_view(|display| display.apply_view(&view));
                }
            }
            #[cfg(all(
                feature = "editor",
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            Action::UseGeometry => {
                if let Err(message) = self.use_calculated_geometry() {
                    self.viewer.error = Some(message);
                }
            }
        }
        context.request_repaint();
    }
}

#[cfg(all(
    feature = "editor",
    feature = "calculation",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
impl Navigation {
    pub fn use_geometry(&mut self) {
        self.action = Some(Action::UseGeometry);
    }

    fn source_index(&self) -> Option<usize> {
        let top = self.path.len().checked_sub(1)?;
        // A calculation launched from the XYZ snapshot still belongs to the
        // editor behind that snapshot. Reuse its fragment groups and Undo.
        if top > 0 && self.path[top].editor.is_none() && self.path[top - 1].snapshot {
            Some(top - 1)
        } else {
            Some(top)
        }
    }

    pub fn has_source_editor(&self) -> bool {
        self.source_index()
            .is_some_and(|i| self.path[i].editor.is_some())
    }
}

#[cfg(all(
    feature = "editor",
    feature = "calculation",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
impl MolvizApp {
    fn use_calculated_geometry(&mut self) -> Result<(), String> {
        let output = self.viewer.calculation().ok_or("No calculation to apply")?;
        let i = self.navigation.source_index().ok_or("No source geometry")?;
        let previous = &mut self.navigation.path[i];
        if let Some(editor) = &mut previous.editor {
            editor.use_optimization(output)?;
        } else {
            let mut editor = editor::EditorPane::new(Some(&previous.viewer));
            editor.use_optimization(output)?;
            previous.editor = Some(editor);
        }
        while self.navigation.path.len() > i {
            self.go_back();
        }
        Ok(())
    }
}
