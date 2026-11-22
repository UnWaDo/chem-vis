#![cfg(target_arch = "wasm32")]

use std::io::Cursor;

use molviz_ui::{Inbox, Incoming, MolvizApp, Startup};
use molviz_vfs::{ArchiveKind, open_archive};
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, HtmlInputElement};

thread_local! {
    static INBOX: Inbox = Inbox::default();
    static RUNNER: eframe::WebRunner = eframe::WebRunner::new();
}

#[wasm_bindgen]
pub async fn start(canvas: HtmlCanvasElement, picker: HtmlInputElement) -> Result<(), JsValue> {
    let startup = Startup {
        pick_file: Some(Box::new(move || picker.click())),
        inbox: INBOX.with(Clone::clone),
        touch: web_sys::window().is_some_and(|w| w.navigator().max_touch_points() > 0),
        ..Default::default()
    };
    let options = eframe::WebOptions {
        wgpu_options: molviz_ui::wgpu_options(),
        ..Default::default()
    };
    RUNNER
        .with(Clone::clone)
        .start(
            canvas,
            options,
            Box::new(move |cc| Ok(Box::new(MolvizApp::new(cc, startup)?))),
        )
        .await
}

#[wasm_bindgen]
pub fn open_file(name: String, bytes: Vec<u8>) {
    let item = match ArchiveKind::from_name(&name) {
        Some(kind) => match open_archive(kind, Box::new(Cursor::new(bytes))) {
            Ok(vfs) => Incoming::Project {
                key: format!("file://{name}"),
                name,
                vfs,
            },
            Err(err) => Incoming::Failed(format!("{name}: {err}")),
        },
        None => Incoming::Bytes { name, bytes },
    };
    INBOX.with(|inbox| inbox.push(item));
}
