//! Portable, isolated Molviz extensions.
//!
//! No WASI, filesystem, network or host calls. A fresh, fuel-limited instance
//! per invocation gives native, Android and browser shells the same ABI.
use serde::{Deserialize, Serialize};
use wasmi::{
    Config, Engine, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc,
};

pub const API_VERSION: i32 = 1;
pub const MAX_MODULE: usize = 2 << 20;
pub const MAX_INPUT: usize = 8 << 20;
const MAX_OUTPUT: usize = 8 << 20;
const MAX_MANIFEST: usize = 8 << 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Tool,
    Export,
    Import,
    Transform,
    View,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tool => "Analysis",
            Self::Export => "Exporter",
            Self::Import => "Reader",
            Self::Transform => "Transform",
            Self::View => "Appearance",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Input {
    #[default]
    Xyz,
    Json,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: Kind,
    #[serde(default)]
    pub input: Input,
    #[serde(default)]
    pub extension: String,
}

impl Manifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty()
            || self.id.len() > 64
            || !self
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'_'))
        {
            return Err("Module ID must use 1–64 lowercase letters, digits, - or _".into());
        }
        for field in [&self.name, &self.version] {
            if field.trim().is_empty()
                || field.chars().count() > 64
                || field.chars().any(char::is_control)
            {
                return Err("Invalid module name or version".into());
            }
        }
        if self.extension.len() > 16
            || !self.extension.bytes().all(|b| b.is_ascii_alphanumeric())
            || matches!(self.kind, Kind::Export | Kind::Import) && self.extension.is_empty()
        {
            return Err("A reader or exporter needs a valid file extension".into());
        }
        Ok(())
    }
}

fn error(err: impl std::fmt::Display) -> String {
    format!("WebAssembly: {err}")
}

struct Guest {
    store: Store<StoreLimits>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    run: TypedFunc<(i32, i32), i64>,
    manifest: Manifest,
}

impl Guest {
    fn new(binary: &[u8]) -> Result<Self, String> {
        if binary.len() > MAX_MODULE || !binary.starts_with(b"\0asm") {
            return Err("Choose a binary .wasm module up to 2 MiB".into());
        }
        let mut config = Config::default();
        config.consume_fuel(true).set_max_recursion_depth(128);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, binary).map_err(error)?;
        if module.imports().next().is_some() {
            return Err(
                "Modules must be self-contained. Host imports and WASI are disabled.".into(),
            );
        }
        let limits = StoreLimitsBuilder::new()
            .memories(1)
            .memory_size(32 << 20)
            .tables(1)
            .table_elements(16_384)
            .instances(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(&engine, limits);
        store.limiter(|limits| limits);
        store.set_fuel(1_000_000).map_err(error)?;
        let instance = Linker::new(&engine)
            .instantiate_and_start(&mut store, &module)
            .map_err(error)?;
        let api = instance
            .get_typed_func::<(), i32>(&store, "molviz_api_version")
            .map_err(error)?
            .call(&mut store, ())
            .map_err(error)?;
        if api != API_VERSION {
            return Err(format!(
                "Unsupported module API {api}. Expected {API_VERSION}."
            ));
        }
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or("Module must export memory")?;
        let alloc = instance
            .get_typed_func::<i32, i32>(&store, "molviz_alloc")
            .map_err(error)?;
        let run = instance
            .get_typed_func::<(i32, i32), i64>(&store, "molviz_run")
            .map_err(error)?;
        let data = instance
            .get_typed_func::<(), i64>(&store, "molviz_manifest")
            .map_err(error)?
            .call(&mut store, ())
            .map_err(error)?;
        let json = read(memory.data(&store), data, MAX_MANIFEST)?;
        let manifest: Manifest = serde_json::from_str(json).map_err(error)?;
        manifest.validate()?;
        Ok(Self {
            store,
            memory,
            alloc,
            run,
            manifest,
        })
    }
}

/// Upper 32 bits are a byte offset, lower 32 bits the byte length.
/// Validate before allocating host memory, also on 32-bit hosts.
fn read(memory: &[u8], packed: i64, limit: usize) -> Result<&str, String> {
    let start = (packed as u64 >> 32) as usize;
    let length = packed as u32 as usize;
    if length > limit {
        return Err("Module output exceeds the size limit".into());
    }
    let bytes = memory
        .get(start..)
        .and_then(|b| b.get(..length))
        .ok_or("Invalid module memory range")?;
    std::str::from_utf8(bytes).map_err(|_| "Module returned invalid UTF-8".into())
}

pub fn inspect(binary: &[u8]) -> Result<Manifest, String> {
    Guest::new(binary).map(|g| g.manifest)
}

pub fn invoke(binary: &[u8], expected: &Manifest, input: &[u8]) -> Result<String, String> {
    if input.len() > MAX_INPUT {
        return Err("Module input exceeds 8 MiB".into());
    }
    let mut guest = Guest::new(binary)?;
    if &guest.manifest != expected {
        return Err("The module manifest changed. Install the file again.".into());
    }
    guest.store.set_fuel(20_000_000).map_err(error)?;
    let n = input.len() as i32;
    let offset = guest.alloc.call(&mut guest.store, n).map_err(error)?;
    guest
        .memory
        .write(&mut guest.store, offset as u32 as usize, input)
        .map_err(error)?;
    let data = guest
        .run
        .call(&mut guest.store, (offset, n))
        .map_err(error)?;
    let text = read(guest.memory.data(&guest.store), data, MAX_OUTPUT)?;
    if text.trim().is_empty() {
        return Err("The module returned an empty result".into());
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(version: i32, body: &str) -> Vec<u8> {
        let manifest = r#"{"id":"echo","name":"Echo","version":"1","kind":"tool"}"#;
        let text = manifest.replace('"', r#"\""#);
        let n = manifest.len();
        wat::parse_str(format!(
            r#"(module
            (memory (export "memory") 1)
            (data (i32.const 0) "{text}")
            (func (export "molviz_api_version") (result i32) i32.const {version})
            (func (export "molviz_manifest") (result i64) i64.const {n})
            (func (export "molviz_alloc") (param i32) (result i32) i32.const 512)
            (func (export "molviz_run") (param i32 i32) (result i64) {body})
        )"#
        ))
        .unwrap()
    }

    #[test]
    fn verified_round_trip_and_manifest_identity() {
        let wasm = fixture(
            1,
            "local.get 0 i64.extend_i32_u i64.const 32 i64.shl local.get 1 i64.extend_i32_u i64.or",
        );
        let mut info = inspect(&wasm).unwrap();
        assert_eq!(invoke(&wasm, &info, "H₂O".as_bytes()).unwrap(), "H₂O");
        info.id = "different".into();
        assert!(invoke(&wasm, &info, b"molecule").is_err());
        info.id = "../path".into();
        assert!(info.validate().is_err());
    }

    #[test]
    fn invalid_imports_versions_bounds_and_runaway_code_fail_closed() {
        let import = wat::parse_str(r#"(module (import "host" "open" (func)))"#).unwrap();
        assert!(inspect(&import).unwrap_err().contains("imports"));
        assert!(
            inspect(&fixture(2, "i64.const 0"))
                .unwrap_err()
                .contains("API")
        );
        assert!(inspect(&[0; 100]).is_err());
        for code in [
            "i64.const -1",
            "i64.const 429496729600001",
            "i32.const 700 memory.grow drop i64.const 1",
            "(loop br 0) unreachable",
        ] {
            let wasm = fixture(1, code);
            let info = inspect(&wasm).unwrap();
            assert!(invoke(&wasm, &info, b"test").is_err(), "{code}");
        }
    }
}
