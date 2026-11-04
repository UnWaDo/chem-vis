#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use molviz_ui::{MolvizApp, Startup};

fn main() -> eframe::Result {
    let startup = Startup {
        path: std::env::args_os().nth(1).map(Into::into),
        pick_file: Some(Box::new(|| rfd::FileDialog::new().pick_file())),
    };
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: molviz_ui::wgpu_options(),
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Molviz")
            .with_inner_size([1100.0, 750.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "molviz",
        options,
        Box::new(|context| Ok(Box::new(MolvizApp::new(context, startup)?))),
    )
}
