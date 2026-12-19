//! Run with MOLVIZ_EXAMPLE_WASM pointing to the compiled modules/atom_table.rs.
#[test]
#[ignore = "requires a wasm32-unknown-unknown guest binary"]
fn example_csv_exporter() {
    let path =
        std::env::var_os("MOLVIZ_EXAMPLE_WASM").expect("compile modules/atom_table.rs first");
    let bytes = std::fs::read(path).unwrap();
    let m = molviz_modules::inspect(&bytes).unwrap();
    assert_eq!(m.kind, molviz_modules::Kind::Export);
    assert_eq!(m.extension, "csv");
    assert_eq!(
        molviz_modules::invoke(&bytes, &m, b"2\nH2\nH 0 0 0\nH 0 0 0.74\n").unwrap(),
        "atom,element,x_A,y_A,z_A\n1,H,0,0,0\n2,H,0,0,0.74\n"
    );
}
