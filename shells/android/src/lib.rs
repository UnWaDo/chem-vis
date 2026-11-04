#![cfg(target_os = "android")]

use molviz_ui::{MolvizApp, Startup};
use winit::platform::android::activity::AndroidApp;

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: molviz_ui::wgpu_options(),
        android_app: Some(app),
        ..Default::default()
    };
    let result = eframe::run_native(
        "molviz",
        options,
        Box::new(|context| Ok(Box::new(MolvizApp::new(context, Startup::default())?))),
    );
    if let Err(error) = result {
        log::error!("{error}");
    }
}
