//! Molviz v1 sample. Compile this file alone with rustc, without WASI.
//! See docs/modules.md for the build command, ABI and other module kinds.
use std::cell::RefCell;
use std::fmt::Write;

const MANIFEST: &str = r#"{"id":"atom-table","name":"Atom table (CSV)","version":"1.0","kind":"export","input":"xyz","extension":"csv"}"#;

thread_local! {
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn packed(text: &str) -> u64 {
    ((text.as_ptr() as u64) << 32) | text.len() as u64
}

#[unsafe(no_mangle)]
pub extern "C" fn molviz_api_version() -> i32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn molviz_manifest() -> u64 {
    packed(MANIFEST)
}

#[unsafe(no_mangle)]
pub extern "C" fn molviz_alloc(len: u32) -> u32 {
    INPUT.with_borrow_mut(|buf| {
        buf.resize(len as usize, 0);
        buf.as_mut_ptr() as u32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn molviz_run(ptr: u32, len: u32) -> u64 {
    INPUT.with_borrow(|buf| {
        assert_eq!(buf.as_ptr() as u32, ptr);
        assert_eq!(buf.len(), len as usize);
        let xyz = std::str::from_utf8(buf).unwrap();
        OUTPUT.with_borrow_mut(|out| {
            out.clear();
            out.push_str("atom,element,x_A,y_A,z_A\n");
            for (i, line) in xyz.lines().skip(2).enumerate() {
                let mut fields = line.split_whitespace();
                let [element, x, y, z] = std::array::from_fn(|_| fields.next().unwrap());
                writeln!(out, "{},{element},{x},{y},{z}", i + 1).unwrap();
            }
            packed(out)
        })
    })
}
