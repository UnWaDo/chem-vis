//! Explicit, local WebAssembly extension installation. Only the small JSON
//! manifest is read on startup. Replacing a module stages a second copy until
//! its new settings record is committed, including on browser quota errors.
use super::{
    Viewer,
    export::{Options, Structure},
    modules::Builtin,
    settings::Storage,
};
#[cfg(target_arch = "wasm32")]
use base64::prelude::{BASE64_STANDARD, Engine as _};
pub use molviz_modules::{API_VERSION, Input, Kind, MAX_INPUT, MAX_MODULE, Manifest, inspect};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};

#[derive(Serialize, Deserialize)]
struct Record {
    manifest: Manifest,
    alternate: bool,
}

impl Record {
    fn parse(id: &str, text: &str) -> Option<Self> {
        let rec: Self = serde_json::from_str(text).ok()?;
        rec.manifest.validate().ok()?;
        (rec.manifest.id == id).then_some(rec)
    }

    fn path(&self, storage: &Storage) -> std::path::PathBuf {
        // IDs have been validated. A prefix also excludes Windows device names.
        storage.dir.join("modules").join(format!(
            "module-{}-{}.wasm",
            self.manifest.id,
            u8::from(self.alternate)
        ))
    }

    fn read(&self, storage: &Storage) -> Result<Vec<u8>, String> {
        let path = self.path(storage);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let file =
                std::fs::File::open(&path).map_err(|e| format!("{} · {e}", self.manifest.name))?;
            read_bounded(file, MAX_MODULE)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let data = super::settings::browser_storage()
                .and_then(|s| s.get_item(&path.to_string_lossy()).ok().flatten())
                .ok_or("Could not read the module from browser storage")?;
            if data.len() > MAX_MODULE.div_ceil(3) * 4 {
                return Err("Module too large".into());
            }
            BASE64_STANDARD.decode(data).map_err(|e| e.to_string())
        }
    }

    fn write(&self, storage: &Storage, bytes: &[u8]) -> Result<(), String> {
        let path = self.path(storage);
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(path, bytes).map_err(|e| e.to_string())
        }
        #[cfg(target_arch = "wasm32")]
        {
            super::settings::browser_storage()
                .ok_or("Browser storage unavailable")?
                .set_item(&path.to_string_lossy(), &BASE64_STANDARD.encode(bytes))
                .map_err(|_| "Browser storage unavailable or full".to_owned())
        }
    }

    fn remove(&self, storage: &Storage) -> Result<(), String> {
        let path = self.path(storage);
        #[cfg(not(target_arch = "wasm32"))]
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
        #[cfg(target_arch = "wasm32")]
        super::settings::browser_storage()
            .ok_or("Browser storage unavailable")?
            .remove_item(&path.to_string_lossy())
            .map_err(|_| "Cannot remove the module from browser storage".to_owned())
    }
}

pub fn read_bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(format!("File exceeds {} MiB", limit >> 20));
    }
    Ok(bytes)
}

impl Viewer {
    fn storage_for_extensions(&self) -> Result<&Storage, String> {
        self.storage
            .as_ref()
            .ok_or_else(|| "Local storage is unavailable".into())
    }

    fn extension(&self, id: &str) -> Option<Record> {
        Record::parse(id, self.settings.extensions.get(id)?)
    }

    pub fn installed_extensions(&self) -> Vec<Manifest> {
        self.settings
            .extensions
            .iter()
            .filter_map(|(id, text)| Record::parse(id, text).map(|r| r.manifest))
            .collect()
    }

    pub fn active_extensions(&self, kind: Kind) -> Vec<Manifest> {
        if !self.module_enabled(Builtin::Plugins) || self.settings.extensions.is_empty() {
            return vec![];
        }
        self.installed_extensions()
            .into_iter()
            .filter(|m| m.kind == kind && self.modules().extension_enabled(&m.id))
            .collect()
    }

    pub fn install_extension(&mut self, expected: &Manifest, bytes: &[u8]) -> Result<(), String> {
        let manifest = inspect(bytes)?;
        if manifest != *expected {
            return Err("The module manifest changed".into());
        }
        let id = manifest.id.clone();
        let old = self.extension(&id);
        let rec = Record {
            manifest,
            alternate: old.as_ref().is_some_and(|r| !r.alternate),
        };
        let mut settings = self.settings.clone();
        settings
            .extensions
            .insert(id, serde_json::to_string(&rec).map_err(|e| e.to_string())?);
        rec.write(self.storage_for_extensions()?, bytes)?;
        if let Err(e) = self.commit_settings(settings) {
            let _ = rec.remove(self.storage_for_extensions()?);
            return Err(e);
        }
        if let Some(old) = old {
            old.remove(self.storage_for_extensions()?)?;
        }
        Ok(())
    }

    pub fn uninstall_extension(&mut self, id: &str) -> Result<(), String> {
        let record = self.extension(id).ok_or("Module is not installed")?;
        let mut settings = self.settings.clone();
        settings.extensions.remove(id);
        settings.modules.set_extension(id, true);
        self.commit_settings(settings)?;
        record.remove(self.storage_for_extensions()?)
    }

    fn invoke_extension(&self, m: &Manifest, bytes: &[u8]) -> Result<String, String> {
        if !self.module_enabled(Builtin::Plugins) || !self.modules().extension_enabled(&m.id) {
            return Err("This module is disabled".into());
        }
        let rec = self.extension(&m.id).ok_or("Module is not installed")?;
        if rec.manifest != *m {
            return Err("The installed module changed".into());
        }
        let binary = rec.read(self.storage_for_extensions()?)?;
        molviz_modules::invoke(&binary, m, bytes)
    }

    pub fn run_extension(&self, m: &Manifest, structure: &Structure) -> Result<String, String> {
        if m.kind == Kind::Import {
            return Err("Select an input file for this reader".into());
        }
        self.invoke_extension(m, &encode(structure, m.input)?)
    }

    pub fn import_with_extension(&self, id: &str, bytes: &[u8]) -> Result<Viewer, String> {
        let manifest = self
            .extension(id)
            .ok_or("Module is not installed")?
            .manifest;
        if manifest.kind != Kind::Import {
            return Err("Select a reader module".into());
        }
        let text = self.invoke_extension(&manifest, bytes)?;
        self.extension_document(&manifest, text)
    }

    /// Keep a potentially malformed result separate from the current document.
    pub fn extension_document(&self, m: &Manifest, text: String) -> Result<Viewer, String> {
        validate_xyz(&text)?;
        let mut next = Viewer::new();
        next.inherit_view(self);
        next.open(
            &format!("{}.xyz", m.id),
            Box::new(Cursor::new(text.into_bytes())),
        );
        if let Some(error) = next.error.take() {
            return Err(error);
        }
        Ok(next)
    }
}

fn encode(s: &Structure, input: Input) -> Result<Vec<u8>, String> {
    s.validate()?;
    if s.elements.len() > 300_000 || s.bonds.len() > 1_000_000 {
        return Err("Structure too large for a module".into());
    }
    if input == Input::Xyz {
        return s.write(&Options::default()).map(String::into_bytes);
    }
    #[derive(Serialize)]
    struct Snapshot<'a> {
        name: &'a str,
        comment: &'a str,
        frame: usize,
        energy: Option<f64>,
        elements: Vec<&'static str>,
        positions: &'a [[f32; 3]],
        bonds: &'a [[u32; 2]],
        bond_orders: Option<Vec<&'static str>>,
        names: &'a [String],
        formal_charges: &'a [i32],
        sybyl_types: &'a [String],
        charges: &'a [f32],
        atom_ids: &'a [i64],
        types: &'a [u32],
        cell: Option<Cell>,
    }
    #[derive(Serialize)]
    struct Cell {
        origin: [f32; 3],
        vectors: [[f32; 3]; 3],
    }
    serde_json::to_vec(&Snapshot {
        name: &s.name,
        comment: &s.comment,
        frame: s.frame,
        energy: s.energy,
        elements: s.elements.iter().map(|e| e.symbol()).collect(),
        positions: &s.positions,
        bonds: &s.bonds,
        bond_orders: s
            .bond_orders
            .as_ref()
            .map(|orders| orders.iter().map(|o| o.tripos_code()).collect()),
        names: &s.names,
        formal_charges: &s.formal_charges,
        sybyl_types: &s.sybyl_types,
        charges: &s.charges,
        atom_ids: &s.atom_ids,
        types: &s.types,
        cell: s.cell.map(|c| Cell {
            origin: c.origin,
            vectors: c.vectors,
        }),
    })
    .map_err(|e| e.to_string())
}

// A guest cannot use its output to trigger arbitrary parser selection or
// pathological bond searches back in the host. A reader may return a trajectory.
fn validate_xyz(text: &str) -> Result<(), String> {
    use molviz_core::Element;
    const BAD: &str = "Expected complete XYZ frames with finite coordinates";
    let head = &text.as_bytes()[..text.len().min(molviz_io::HEAD_SIZE as usize)];
    if molviz_io::detect_format(head) != Some(molviz_io::Format::Xyz) {
        return Err(BAD.into());
    }
    let mut lines = text.lines();
    let mut count = None;
    let mut elements = Vec::new();
    let mut cells = std::collections::HashMap::<[i32; 3], usize>::new();
    while let Some(line) = lines.find(|line| !line.trim().is_empty()) {
        let n = line.trim().parse::<usize>().map_err(|_| BAD)?;
        if !(1..=100_000).contains(&n) || count.is_some_and(|c| c != n) {
            return Err(BAD.into());
        }
        count = Some(n);
        lines.next().ok_or(BAD)?;
        cells.clear();
        for i in 0..n {
            let mut fields = lines.next().ok_or(BAD)?.split_whitespace();
            let symbol = fields.next().ok_or(BAD)?;
            let element = if symbol.eq_ignore_ascii_case("X") {
                Element::UNKNOWN
            } else {
                symbol
                    .parse::<u32>()
                    .ok()
                    .and_then(Element::from_atomic_number)
                    .or_else(|| Element::from_symbol(symbol))
                    .ok_or("Unknown element in module output")?
            };
            if let Some(first) = elements.get(i) {
                if *first != element {
                    return Err("The atom order changed between XYZ frames".into());
                }
            } else {
                elements.push(element);
            }
            let mut key = [0; 3];
            for v in &mut key {
                let x = fields.next().ok_or(BAD)?.parse::<f32>().map_err(|_| BAD)?;
                if !x.is_finite() || x.abs() > 1e8 {
                    return Err(BAD.into());
                }
                *v = (x / 4.).floor() as i32;
            }
            let occupancy = cells.entry(key).or_default();
            *occupancy += 1;
            if *occupancy > 128 {
                return Err("Too many overlapping atoms in the module result".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo(version: u32) -> Vec<u8> {
        let json =
            format!(r#"{{"id":"test","name":"Echo","version":"{version}","kind":"transform"}}"#);
        let len = json.len();
        let escaped = json.replace('"', r#"\""#);
        wat::parse_str(format!(
            r#"(module
            (memory (export "memory") 1)
            (data (i32.const 0) "{escaped}")
            (func (export "molviz_api_version") (result i32) i32.const 1)
            (func (export "molviz_manifest") (result i64) i64.const {len})
            (func (export "molviz_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "molviz_run") (param i32 i32) (result i64)
                i64.const 4398046511104 local.get 1 i64.extend_i32_u i64.or)
        )"#
        ))
        .unwrap()
    }

    #[test]
    fn module_data_distinguishes_explicit_orders_from_missing_connectivity() {
        use molviz_core::{BondOrder, Element};
        let mut s = Structure {
            elements: vec![Element(6), Element(7)],
            positions: vec![[0.; 3], [1.35, 0., 0.]],
            bonds: vec![[0, 1]],
            names: vec!["C1".into(), "N1".into()],
            formal_charges: vec![0, -1],
            sybyl_types: vec!["C.2".into(), "N.am".into()],
            ..Default::default()
        };
        let json = |s: &Structure| {
            serde_json::from_slice::<serde_json::Value>(&encode(s, Input::Json).unwrap()).unwrap()
        };
        assert!(json(&s)["bond_orders"].is_null());
        s.bond_orders = Some(vec![BondOrder::Amide]);
        let v = json(&s);
        assert_eq!(v["bond_orders"][0], "am");
        assert_eq!(v["names"][1], "N1");
        assert_eq!(v["formal_charges"][1], -1);
        assert_eq!(v["sybyl_types"][1], "N.am");
        s.bonds.clear();
        s.bond_orders = Some(vec![]);
        assert_eq!(json(&s)["bond_orders"], serde_json::json!([]));
    }

    #[test]
    fn lifecycle_and_lazy_loading() {
        let dir = std::env::temp_dir().join(format!("molviz-extension-{}", std::process::id()));
        let mut v = Viewer::new();
        v.use_storage(&dir);
        let bytes = echo(1);
        let info = inspect(&bytes).unwrap();
        v.install_extension(&info, &bytes).unwrap();
        let mut v = Viewer::new();
        v.use_storage(&dir);
        v.open_demo();
        assert_eq!(
            v.active_extensions(Kind::Transform),
            std::slice::from_ref(&info)
        );
        let snapshot = v.export_structure().unwrap();
        let output = v.run_extension(&info, &snapshot).unwrap();
        let transformed = v.extension_document(&info, output).unwrap();
        assert_eq!(v.num_atoms(), transformed.num_atoms());
        let json: serde_json::Value =
            serde_json::from_slice(&encode(&snapshot, Input::Json).unwrap()).unwrap();
        assert_eq!(json["bonds"].as_array().unwrap().len(), v.num_bonds());
        let mut disabled = v.modules().clone();
        disabled.set_extension("test", false);
        v.set_modules(disabled).unwrap();
        let bytes = echo(2);
        assert!(v.install_extension(&info, &bytes).is_err());
        let newer = inspect(&bytes).unwrap();
        v.install_extension(&newer, &bytes).unwrap();
        assert_eq!(std::fs::read_dir(dir.join("modules")).unwrap().count(), 1);
        assert!(v.active_extensions(Kind::Transform).is_empty());
        let rec = v.extension("test").unwrap();
        rec.remove(v.storage_for_extensions().unwrap()).unwrap();
        assert_eq!(v.installed_extensions(), std::slice::from_ref(&newer));
        assert!(
            v.run_extension(&newer, &snapshot)
                .unwrap_err()
                .contains("disabled")
        );
        v.uninstall_extension("test").unwrap();
        assert!(v.installed_extensions().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reader_tool_and_view_take_only_their_selected_inputs() {
        let dir = std::env::temp_dir().join(format!("molviz-api-{}", std::process::id()));
        let mut v = Viewer::new();
        v.use_storage(&dir);
        v.open_demo();
        let geometry = v.export_structure().unwrap();
        for (kind, result) in [
            ("import", "1\nfirst\nH 0 0 0\n1\nsecond\nH 0 0 1\n"),
            ("tool", "analysis result"),
            ("view", include_str!("view/night.toml")),
        ] {
            let manifest = format!(
                r#"{{"id":"{kind}","name":"Example","version":"1","kind":"{kind}","extension":"txt","input":"json"}}"#
            );
            let packed = (1024_u64 << 32) | result.len() as u64;
            let bytes = wat::parse_str(format!(
                r#"(module
                (memory (export "memory") 1)
                (data (i32.const 0) {manifest:?})
                (data (i32.const 1024) {result:?})
                (func (export "molviz_api_version") (result i32) i32.const 1)
                (func (export "molviz_manifest") (result i64) i64.const {len})
                (func (export "molviz_alloc") (param i32) (result i32) i32.const 8192)
                (func (export "molviz_run") (param i32 i32) (result i64)
                    local.get 0 i32.load8_u i32.const {first} i32.ne if unreachable end
                    i64.const {packed})
            )"#,
                len = manifest.len(),
                first = if kind == "import" { 255 } else { b'{' as i32 }
            ))
            .unwrap();
            let m = inspect(&bytes).unwrap();
            v.install_extension(&m, &bytes).unwrap();
            if kind == "import" {
                assert!(v.run_extension(&m, &geometry).is_err());
                let mut next = v.import_with_extension(&m.id, &[255, 0, 1]).unwrap();
                assert_eq!(next.num_frames(), 2);
                next.set_frame(1);
                assert_eq!(next.export_structure().unwrap().positions, [[0., 0., 1.]]);
                assert_eq!(v.name(), Some("benzene"));
            } else {
                assert!(v.import_with_extension(&m.id, b"wrong").is_err());
                let text = v.run_extension(&m, &geometry).unwrap();
                assert_eq!(text, result);
                if kind == "view" {
                    assert!(crate::ViewPreset::from_toml(&text).is_ok());
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reject_unsafe_or_incomplete_geometry_before_opening() {
        for bad in [
            "$orca_hessian_file\n",
            "2\n\nC 0 0 0\n",
            "1\n\nC NaN 0 0\n",
            "1\n\nH 0 0 1\nX",
        ] {
            assert!(validate_xyz(bad).is_err());
        }
        assert!(validate_xyz(&format!("129\n\n{}", "H 0 0 0\n".repeat(129))).is_err());
        assert!(validate_xyz("1\n\nH 0 0 1\n1\n\nH 0 0 2\n").is_ok());
        assert!(validate_xyz("1\n\nH 0 0 1\n1\n\nC 0 0 2\n").is_err());
        assert!(validate_xyz("2\n\nH 0 0 1\n??? 0 0 2\n").is_err());
        assert!(validate_xyz("1\n\n1 0 0 1\n1\n\nH 0 0 2\n").is_ok());
    }
}
