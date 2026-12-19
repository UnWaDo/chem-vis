#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use molviz_ui::{Inbox, Incoming, MolvizApp, Startup};

fn main() -> eframe::Result {
    let inbox = Inbox::default();
    let (file, folder) = (inbox.clone(), inbox.clone());
    let cubes = inbox.clone();
    let modules = inbox.clone();
    let exports = inbox.clone();
    let mut startup = Startup {
        path: std::env::args_os().nth(1).map(Into::into),
        #[cfg(feature = "calculation")]
        output_folder: Some(Box::new(|| rfd::FileDialog::new().pick_folder())),
        import_view: Some(Box::new(|| {
            let Some(path) = rfd::FileDialog::new()
                .add_filter("Molviz view", &["toml"])
                .pick_file()
            else {
                return Ok(None);
            };
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
            use std::io::Read;
            let mut text = String::new();
            file.take(65_537).read_to_string(&mut text).map_err(|e| e.to_string())?;
            Ok(Some((name, text)))
        })),
        export_view: Some(Box::new(|text| {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Molviz view", &["toml"])
                .set_file_name("view.toml")
                .save_file()
            {
                std::fs::write(path, text).map_err(|e| e.to_string())?;
            }
            Ok(())
        })),
        save_file: Some(Box::new(move |filename, text| {
            let extension = filename.rsplit('.').next().unwrap_or("txt");
            if let Some(path) = rfd::FileDialog::new()
                .add_filter(extension.to_ascii_uppercase(), &[extension])
                .set_file_name(filename)
                .save_file()
                && let Err(error) = std::fs::write(&path, text)
            {
                exports.push(Incoming::Failed(format!("{}: {error}", path.display())));
            }
        })),
        pick_file: Some(Box::new(move || {
            if let Some(path) = rfd::FileDialog::new().pick_file() {
                file.push(Incoming::Open(path));
            }
        })),
        pick_extension: Some(Box::new(move |id, ext| {
            let name = if id.is_empty() {
                "WebAssembly module"
            } else {
                "Input file"
            };
            if let Some(path) = rfd::FileDialog::new()
                .add_filter(name, &[ext])
                .add_filter("All files", &["*"])
                .pick_file()
            {
                modules.push(match std::fs::File::open(&path) {
                    Ok(file) => Incoming::extension(id, file),
                    Err(e) => Incoming::Extension {
                        id: id.into(),
                        data: Err(e.to_string()),
                    },
                });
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
