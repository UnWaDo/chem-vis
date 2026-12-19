use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, Cursor};
use std::sync::{Arc, Mutex};

use js_sys::{Function, Promise, Uint8Array};
use molviz_io::Format;
use molviz_ui::Incoming;
use molviz_vfs::{Entry, ReadSeek, Vfs, parent};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};

use crate::INBOX;

// JS callbacks belong to the browser thread. Only their IDs enter the shared VFS.
thread_local! {
    static LOADERS: RefCell<BTreeMap<u32, Function>> = RefCell::default();
    static NEXT_ID: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

struct FileHead {
    entry: Entry,
    format: Option<Format>,
    bytes: Arc<[u8]>,
}

#[derive(Default)]
struct DatasetLoad {
    generation: u64,
    ready: Option<String>,
    completed: Option<io::Result<String>>,
    files: BTreeMap<String, Arc<[u8]>>,
}

#[wasm_bindgen]
#[derive(Default)]
pub struct BrowserProject {
    heads: BTreeMap<String, FileHead>,
    modules: molviz_app::modules::Selection,
}

#[wasm_bindgen]
impl BrowserProject {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            modules: molviz_app::settings::Storage::new("molviz")
                .settings()
                .modules,
            ..Self::default()
        }
    }

    /// Keep all headers so a reader can be re-enabled without scanning
    /// the folder again. Do not warm the cache for disabled readers.
    pub fn should_prefetch(&self, path: &str) -> bool {
        self.heads.get(path).is_some_and(|head| {
            head.format.map_or_else(
                || self.modules.enabled(molviz_app::modules::Builtin::Md),
                |format| self.modules.reader_enabled(format),
            )
        })
    }

    pub fn head_size(&self) -> usize {
        molviz_io::HEAD_SIZE as usize
    }

    pub fn add(&mut self, path: String, size: f64, bytes: Vec<u8>) -> Result<bool, JsValue> {
        if path.split('/').any(|part| matches!(part, "" | "." | ".."))
            || self.heads.contains_key(&path)
        {
            return Err(JsValue::from_str(&format!(
                "Invalid or duplicate path: {path}"
            )));
        }
        let format = molviz_io::detect_format(&bytes);
        // A long PDB preamble can hide its format; the DCD reader still tries it as a topology.
        if format.is_none()
            && path != ".molviz/project.toml"
            && !path.to_lowercase().ends_with(".pdb")
            && !path.to_lowercase().ends_with(".ent")
        {
            return Ok(false);
        }
        let entry = Entry {
            path: path.clone(),
            size: size as u64,
            modified: None,
        };
        self.heads.insert(
            path,
            FileHead {
                entry,
                format,
                bytes: bytes.into(),
            },
        );
        Ok(true)
    }

    pub fn open(self, key: String, name: String, load: Function) {
        let id = NEXT_ID.with(|next| {
            let id = next.get();
            next.set(id + 1);
            id
        });
        LOADERS.with_borrow_mut(|loaders| loaders.insert(id, load));
        let source = BrowserSource {
            id,
            heads: self.heads,
            load_state: Arc::default(),
        };
        INBOX.with(|inbox| {
            inbox.push(Incoming::Project {
                name,
                key,
                vfs: Box::new(source),
            })
        });
    }
}

struct BrowserSource {
    id: u32,
    heads: BTreeMap<String, FileHead>,
    load_state: Arc<Mutex<DatasetLoad>>,
}

impl Drop for BrowserSource {
    fn drop(&mut self) {
        LOADERS.with_borrow_mut(|loaders| loaders.remove(&self.id));
    }
}

impl Vfs for BrowserSource {
    fn list(&self) -> io::Result<Vec<Entry>> {
        Ok(self.heads.values().map(|f| f.entry.clone()).collect())
    }

    fn open_head(&self, path: &str, _: u64) -> io::Result<Box<dyn ReadSeek>> {
        let head = self.heads.get(path).ok_or(io::ErrorKind::NotFound)?;
        Ok(Box::new(Cursor::new(head.bytes.clone())))
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn ReadSeek>> {
        let head = self.heads.get(path).ok_or(io::ErrorKind::NotFound)?;
        let bytes = if head.bytes.len() as u64 == head.entry.size {
            head.bytes.clone()
        } else {
            self.load_state
                .lock()
                .unwrap()
                .files
                .get(path)
                .cloned()
                .ok_or(io::ErrorKind::NotFound)?
        };
        Ok(Box::new(Cursor::new(bytes)))
    }

    fn ready_to_open(&self, path: &str) -> io::Result<bool> {
        let mut load_state = self.load_state.lock().unwrap();
        // Invalidate any earlier selection, even if this file already fits in its head.
        load_state.generation += 1;
        load_state.completed = None;
        if load_state.ready.as_deref() == Some(path) {
            return Ok(true);
        }
        let main = self.heads.get(path).ok_or(io::ErrorKind::NotFound)?;
        let neighbors = self.list_folder(parent(path))?;
        let mut wanted = vec![path.to_owned()];
        if let Some(format) = main.format {
            for (entry, expected) in molviz_io::companion_candidates(path, format, &neighbors) {
                // PDB topology candidates are parsed directly even with a long REMARK preamble.
                if expected == Format::Pdb || self.heads[&entry.path].format == Some(expected) {
                    wanted.push(entry.path.clone());
                }
            }
        }
        wanted.retain(|p| self.heads[p].bytes.len() as u64 != self.heads[p].entry.size);
        load_state.ready = None;
        load_state.files.clear();
        if wanted.is_empty() {
            return Ok(true);
        }
        let generation = load_state.generation;
        let state = self.load_state.clone();
        let load = LOADERS.with_borrow(|loaders| loaders[&self.id].clone());
        let selected = path.to_owned();
        spawn_local(async move {
            let result = async {
                let mut files = BTreeMap::new();
                for path in wanted {
                    let fetch = async {
                        let promise = load.call1(&JsValue::UNDEFINED, &path.as_str().into())?;
                        JsFuture::from(Promise::resolve(&promise)).await
                    };
                    let buffer = match fetch.await {
                        Ok(buffer) => buffer,
                        // Native readers also try other neighbors if one is unavailable.
                        Err(_) if path != selected => continue,
                        Err(error) => return Err(error),
                    };
                    if state.lock().unwrap().generation != generation {
                        break;
                    }
                    files.insert(path, Arc::from(Uint8Array::new(&buffer).to_vec()));
                }
                Ok::<_, JsValue>(files)
            }
            .await;
            let mut load_state = state.lock().unwrap();
            if load_state.generation != generation {
                return;
            }
            load_state.completed = Some(match result {
                Ok(files) => {
                    load_state.files = files;
                    load_state.ready = Some(selected.clone());
                    Ok(selected)
                }
                Err(err) => Err(io::Error::other(format!(
                    "{selected}: {}",
                    js_sys::Error::from(err)
                        .to_string()
                        .as_string()
                        .unwrap_or_default()
                ))),
            });
            drop(load_state);
            INBOX.with(|inbox| inbox.wake());
        });
        Ok(false)
    }

    fn completed_open(&self) -> Option<io::Result<String>> {
        self.load_state.lock().unwrap().completed.take()
    }
}
