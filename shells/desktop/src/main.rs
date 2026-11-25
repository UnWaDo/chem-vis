#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use molviz_ui::{Inbox, Incoming, MolvizApp, Startup};

fn main() -> eframe::Result {
    let inbox = Inbox::default();
    let (file, folder) = (inbox.clone(), inbox.clone());
    let cubes = inbox.clone();
    let mut startup = Startup {
        path: std::env::args_os().nth(1).map(Into::into),
        pick_file: Some(Box::new(move || {
            if let Some(path) = rfd::FileDialog::new().pick_file() {
                file.push(Incoming::Open(path));
            }
        })),
        pick_cube: Some(Box::new(move |generation| {
            if let Some(paths) = rfd::FileDialog::new()
                .add_filter("Gaussian Cube", &["cub", "cube"])
                .pick_files()
            {
                for path in paths {
                    let name = path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    cubes.push(match std::fs::File::open(&path) {
                        Ok(file) => Incoming::Cube {
                            generation,
                            name,
                            file: Box::new(file),
                        },
                        Err(e) => Incoming::Failed(format!("{name}: {e}")),
                    });
                }
            }
        })),
        pick_folder: Some(Box::new(move || {
            if let Some(path) = rfd::FileDialog::new().pick_folder() {
                folder.push(Incoming::Open(path));
            }
        })),
        inbox,
        data_dir: dirs::data_dir().map(|dir| dir.join("molviz")),
        ..Default::default()
    };
    // MOLVIZ_PHONE=left,top,right,bottom shows the phone layout with system bars of those sizes
    // in pixels, to try it out without a phone.
    if let Ok(insets) = std::env::var("MOLVIZ_PHONE") {
        let mut sizes = insets.split(',').map(|s| s.trim().parse().unwrap_or(0.0));
        let insets: [f32; 4] = std::array::from_fn(|_| sizes.next().unwrap_or(0.0));
        startup.safe_area = Some(Box::new(move || insets));
        startup.touch = true;
    }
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
