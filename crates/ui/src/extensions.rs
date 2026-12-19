//! User extensions are run only for an explicit command. File pickers carry
//! the selected reader's ID, so a dropped file cannot replace an extension.
use super::*;
use molviz_app::{
    extensions::{self, Kind, Manifest},
    modules::Selection,
};

pub(super) struct Extensions {
    pick: Option<PickExtension>,
    candidate: Option<(Manifest, Vec<u8>)>,
    removing: Option<String>,
    message: Option<Result<String, String>>,
    result: Option<(Manifest, String)>,
}

impl Extensions {
    pub fn new(pick: Option<PickExtension>) -> Self {
        Self {
            pick,
            candidate: None,
            removing: None,
            message: None,
            result: None,
        }
    }

    pub fn clear_settings(&mut self) {
        self.candidate = None;
        self.removing = None;
        self.message = None;
    }

    pub fn settings(&mut self, ui: &mut egui::Ui, viewer: &mut Viewer, modules: &mut Selection) {
        ui.separator();
        ui.strong(format!("User modules · API {}", extensions::API_VERSION));
        ui.weak(
            "Installation and removal take effect immediately. Apply saves the enabled modules.",
        );
        if ui
            .add_enabled(self.pick.is_some(), Icon::File.button("Install .wasm…"))
            .clicked()
        {
            self.clear_settings();
            if let Some(pick) = &mut self.pick {
                pick("", "wasm");
            }
        }
        let installed = viewer.installed_extensions();
        if let Some((m, bytes)) = &self.candidate {
            let previous = installed.iter().find(|old| old.id == m.id);
            let mut discard = false;
            ui.group(|ui| {
                ui.strong(format!("{} · {} · {}", m.name, m.version, m.kind.label()));
                ui.label(format!("ID {} · {} KiB", m.id, bytes.len().div_ceil(1024)));
                if let Some(old) = previous {
                    ui.label(format!("Replaces {} {}", old.name, old.version));
                }
                ui.weak(
                    "The module receives the selected file or molecular data only when invoked.",
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(if previous.is_some() {
                            "Replace"
                        } else {
                            "Install"
                        })
                        .clicked()
                    {
                        self.message = Some(
                            viewer
                                .install_extension(m, bytes)
                                .map(|_| format!("Installed {}", m.name)),
                        );
                        discard = true;
                    }
                    discard |= ui.button("Discard").clicked();
                });
            });
            if discard {
                self.candidate = None;
            }
        }
        if let Some(status) = &self.message {
            match status {
                Ok(msg) => {
                    ui.weak(msg);
                }
                Err(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
            }
        }
        for m in installed {
            ui.push_id(&m.id, |ui| {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let mut enabled = modules.extension_enabled(&m.id);
                    if ui.checkbox(&mut enabled, &m.name).changed() {
                        modules.set_extension(&m.id, enabled);
                    }
                    ui.weak(format!("{} · {}", m.kind.label(), m.version));
                    if self.removing.as_ref() == Some(&m.id) {
                        if ui.button("Confirm removal").clicked() {
                            self.message = Some(viewer.uninstall_extension(&m.id).map(|_| {
                                modules.set_extension(&m.id, true);
                                format!("Removed {}", m.name)
                            }));
                            self.removing = None;
                        }
                        if ui.button("Keep").clicked() {
                            self.removing = None;
                        }
                    } else if ui.button("Remove…").clicked() {
                        self.removing = Some(m.id.clone());
                        self.candidate = None;
                    }
                });
            });
        }
    }

    pub fn has_result(&self) -> bool {
        self.result.is_some()
    }
}

impl MolvizApp {
    pub(super) fn on_extension_file(&mut self, id: &str, data: Result<Vec<u8>, String>) {
        if id.is_empty() {
            if self.preferences.is_some() {
                match data.and_then(|bytes| extensions::inspect(&bytes).map(|info| (info, bytes))) {
                    Ok(candidate) => self.extensions.candidate = Some(candidate),
                    Err(message) => self.extensions.message = Some(Err(message)),
                }
            }
        } else {
            match data.and_then(|bytes| self.viewer.import_with_extension(id, &bytes)) {
                Ok(next) => self.open_generated(next, false),
                Err(message) => self.viewer.error = Some(message),
            }
        }
    }

    pub(super) fn extension_readers(&mut self, ui: &mut egui::Ui) {
        let readers = self.viewer.active_extensions(Kind::Import);
        if readers.is_empty() {
            return;
        }
        if let Some(pick) = &mut self.extensions.pick {
            ui.menu_button("Import with module", |ui| {
                for m in readers {
                    if ui
                        .button(format!("{} (.{})…", m.name, m.extension))
                        .clicked()
                    {
                        pick(&m.id, &m.extension);
                        ui.close();
                    }
                }
            });
        }
    }

    pub(super) fn extension_tools(&mut self, ui: &mut egui::Ui) {
        let mut tools = self.viewer.active_extensions(Kind::Tool);
        tools.extend(self.viewer.active_extensions(Kind::Transform));
        if tools.is_empty() {
            return;
        }
        let mut action = None;
        ui.menu_button("User modules", |ui| {
            for m in tools {
                if ui
                    .add_enabled(self.viewer.num_atoms() > 0, egui::Button::new(&m.name))
                    .on_hover_text(format!("{} · {}", m.kind.label(), m.id))
                    .clicked()
                {
                    action = Some(m);
                    ui.close();
                }
            }
        });
        ui.separator();
        if let Some(m) = action {
            self.player.playing = false;
            let result = self
                .viewer
                .export_structure()
                .and_then(|s| self.viewer.run_extension(&m, &s));
            match result {
                Ok(text) if m.kind == Kind::Transform => {
                    match self.viewer.extension_document(&m, text) {
                        Ok(next) => self.navigation.transformed(next),
                        Err(message) => self.viewer.error = Some(message),
                    }
                }
                Ok(text) => self.extensions.result = Some((m, text)),
                Err(message) => self.viewer.error = Some(message),
            }
        }
    }

    pub(super) fn extension_dialog(&mut self, ctx: &egui::Context) {
        let Some((m, text)) = &self.extensions.result else {
            return;
        };
        let mut close = false;
        let size = ctx.content_rect().size();
        let modal = egui::Modal::new(egui::Id::unique("module output")).show(ctx, |ui| {
            ui.set_width((size.x - 44.).clamp(210., 610.));
            ui.heading(&m.name);
            let limit = text.floor_char_boundary(text.len().min(32_000));
            egui::ScrollArea::both()
                .max_height((size.y - 190.).max(95.))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(&text[..limit]).monospace())
                            .extend()
                            .selectable(true),
                    );
                });
            if limit < text.len() {
                ui.weak("Preview shortened. Copy or save for full output.");
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.button("Copy").clicked() {
                    ctx.copy_text(text.clone());
                }
                if let Some(save) = &mut self.save_file
                    && ui.add(Icon::Save.button("Save file…")).clicked()
                {
                    let ext = if m.extension.is_empty() {
                        "txt"
                    } else {
                        &m.extension
                    };
                    save(&format!("result-{}.{ext}", m.id), text);
                }
                close = ui.button("Close").clicked();
            });
        });
        if close || modal.should_close() {
            self.extensions.result = None;
        }
    }
}
