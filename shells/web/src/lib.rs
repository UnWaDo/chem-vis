#![cfg(target_arch = "wasm32")]

mod project;

use js_sys::Function;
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
pub async fn start(
    canvas: HtmlCanvasElement,
    picker: HtmlInputElement,
    folder: HtmlInputElement,
    pick_cube: Function,
    pick_extension: Function,
    reopen: Function,
    connect: Function,
    download: Function,
) -> Result<(), JsValue> {
    let save = download.clone();
    let startup = Startup {
        save_file: Some(Box::new(move |filename, text| {
            if let Err(error) = save.call2(&JsValue::UNDEFINED, &text.into(), &filename.into()) {
                report(error);
            }
        })),
        pick_file: Some(Box::new(move || picker.click())),
        pick_extension: Some(Box::new(move |id, extension| {
            if let Err(error) =
                pick_extension.call2(&JsValue::UNDEFINED, &id.into(), &extension.into())
            {
                report(error);
            }
        })),
        pick_cube: Some(Box::new(move |generation| {
            if let Err(err) = pick_cube.call1(&JsValue::UNDEFINED, &JsValue::from(generation)) {
                report(err);
            }
        })),
        pick_folder: Some(Box::new(move || folder.click())),
        data_dir: Some("molviz".into()),
        reopen: Some(Box::new(move |key| {
            if let Err(error) = reopen.call1(&JsValue::UNDEFINED, &key.into()) {
                report(error);
            }
        })),
        connect: Some(Box::new(move |link, url, user, password| {
            if let Err(error) = connect.call4(
                &JsValue::UNDEFINED,
                &link.into(),
                &url.into(),
                &user.into(),
                &password.into(),
            ) {
                report(error);
            }
        })),
        download_settings: Some(Box::new(move |text| {
            if let Err(error) = download.call1(&JsValue::UNDEFINED, &text.into()) {
                report(error);
            }
        })),
        inbox: INBOX.with(Clone::clone),
        touch: web_sys::window().is_some_and(|window| {
            window
                .match_media("(pointer: coarse)")
                .ok()
                .flatten()
                .map_or_else(
                    || window.navigator().max_touch_points() > 0,
                    |media| media.matches(),
                )
        }),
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
pub fn extension_file(id: String, bytes: Vec<u8>, error: Option<String>) {
    let item = if let Some(message) = error {
        Incoming::Extension {
            id,
            data: Err(message),
        }
    } else {
        Incoming::extension(&id, Cursor::new(bytes))
    };
    INBOX.with(|inbox| inbox.push(item));
}

#[wasm_bindgen]
pub fn add_cube(generation: u32, name: String, bytes: Vec<u8>) {
    INBOX.with(|inbox| {
        inbox.push(Incoming::Cube {
            generation,
            name,
            file: Box::new(Cursor::new(bytes)),
        })
    });
}
#[wasm_bindgen]
pub fn open_file(name: String, key: String, bytes: Vec<u8>) {
    let item = match ArchiveKind::from_name(&name) {
        Some(kind) => match open_archive(kind, Box::new(Cursor::new(bytes))) {
            Ok(vfs) => Incoming::Project { key, name, vfs },
            Err(err) => Incoming::Failed(format!("{name}: {err}")),
        },
        None => Incoming::Bytes { name, key, bytes },
    };
    INBOX.with(|inbox| inbox.push(item));
}

fn report(error: JsValue) {
    open_error(
        js_sys::JsString::from(error)
            .as_string()
            .unwrap_or_else(|| "Browser operation failed".into()),
    );
}

#[wasm_bindgen]
pub fn open_error(message: String) {
    INBOX.with(|inbox| inbox.push(Incoming::Failed(message)));
}
