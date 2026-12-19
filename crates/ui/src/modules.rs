//! Built-ins share the same selection as the file loaders and shortcuts.
use super::*;
use molviz_app::modules::Selection;

pub(super) fn choices(
    ui: &mut egui::Ui,
    modules: &mut Selection,
    editing: bool,
    calculating: bool,
) {
    ui.weak("Changes apply to new files and commands. The open structure stays visible.");
    for m in Builtin::ALL {
        if m == Builtin::Calculation && cfg!(any(target_arch = "wasm32", target_os = "android")) {
            continue;
        }
        let lock = match m {
            _ if !m.available() => Some("Not in this build"),
            Builtin::Editor if editing => Some("Close the editor first"),
            Builtin::Calculation if calculating => Some("Calculation in progress"),
            _ => None,
        };
        let mut active = modules.enabled(m);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(lock.is_none(), egui::Checkbox::new(&mut active, m.title()))
                .changed()
            {
                modules.set(m, active);
            }
            if let Some(reason) = lock {
                ui.weak(reason);
            }
        });
    }
}
