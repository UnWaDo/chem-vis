#[cfg(feature = "structures")]
use molviz_app::export::Format;
use molviz_app::{Viewer, export::Options};
use molviz_core::Element;
use std::io::Cursor;

fn open(text: &str) -> Viewer {
    let mut v = Viewer::new();
    v.open("records", Box::new(Cursor::new(text.as_bytes().to_vec())));
    assert!(v.error.is_none(), "{:?}", v.error);
    v
}

#[test]
fn different_xyz_records_and_range_use_local_topology() {
    let mut v = open("2\nhydrogen\nH 0 0 0\nH 0 0 0.75\n\n1\ncarbon\nC 0 0 0\n1\ncharge\nX 0 1 0");
    assert_eq!(v.num_bonds(), 1);
    v.set_frame(1);
    assert_eq!(v.record_info(1), Some((6, "carbon")));
    assert_eq!(v.elements(), [Element(6)]);
    assert_eq!(v.num_bonds(), 0);
    v.set_frame(2);
    assert_eq!(v.elements(), [Element::UNKNOWN]);
    let xyz = v.export_frames(&Options::default(), 0, 2, 1).unwrap();
    let mut copy = open(&xyz);
    assert_eq!(copy.num_bonds(), 1);
    copy.set_frame(1);
    assert_eq!(copy.elements(), [Element(6)]);
    assert_eq!(v.frame(), 2);
    v.set_frame(0);
    assert_eq!(v.num_bonds(), 1);
    // Exporting while on the largest structure must not retain its endpoints.
    assert_eq!(v.export_frames(&Options::default(), 0, 2, 1).unwrap(), xyz);
}

#[cfg(feature = "structures")]
const SDF: &str = "Explicit
  RDKit

  3  1  0  0  0  0            999 V2000
    0.0000    0.0000    0.0000 O   0  0  0  0  0  0
    1.1000    0.0000    0.0000 H   0  0  0  0  0  0
    8.0000    0.0000    0.0000 C   0  0  0  0  0  0
  1  3  2  0
M  CHG  1   2   1
M  END
$$$$
Separate


  2  0  0  0  0  0            999 V2000
0 0 0 H
0 0 0.7 H
M  END
$$$$
";

#[cfg(feature = "structures")]
#[test]
fn explicit_and_empty_connection_tables_survive_frame_changes_and_range_exports() {
    let mut v = open(SDF);
    assert_eq!(v.num_frames(), 2);
    assert!(v.has_explicit_bonds());
    v.set_appearance(molviz_app::Appearance {
        covalent_scale: 2.,
        ..Default::default()
    });
    v.set_auto_rebond(true);
    assert!(!v.auto_rebond());
    v.rebond();
    assert_eq!(v.export_structure().unwrap().bonds, [[0, 2]]);
    assert_eq!(v.charge_sets()[0].charges, [0., 1., 0.]);
    v.set_frame(1);
    v.rebond();
    assert_eq!(v.num_bonds(), 0);
    assert!(v.charge_sets().is_empty());
    for format in [Format::Mol2, Format::Sdf] {
        let options = Options {
            format,
            infer_orders: false,
            ..Default::default()
        };
        let mut round = open(&v.export_frames(&options, 0, 1, 1).unwrap());
        assert_eq!(round.comment(), Some("Explicit"));
        assert_eq!(round.num_frames(), 2);
        let s = round.export_structure().unwrap();
        assert_eq!(s.bonds, [[0, 2]]);
        assert_eq!(s.bond_orders.unwrap(), [molviz_core::BondOrder::Double]);
        round.set_frame(1);
        assert_eq!(round.comment(), Some("Separate"));
        assert_eq!(round.num_bonds(), 0);
    }
    assert_eq!(v.frame(), 1);
}

#[cfg(all(feature = "editor", feature = "structures"))]
#[test]
fn editing_preserves_explicit_chemistry_and_remaps_deleted_atoms() {
    let mut v = open(SDF);
    let mut e = molviz_app::StructureEditor::new(Some(&v));
    e.select(Some(0));
    e.preview_move(glam::vec3(3., 0., 1.));
    e.finish_move();
    assert_eq!(e.export_structure().bonds, [[0, 2]]);
    e.select(Some(1));
    e.remove();
    let s = e.xyz_viewer().unwrap().export_structure().unwrap();
    assert_eq!(s.bonds, [[0, 1]]);
    assert_eq!(s.bond_orders.unwrap(), [molviz_core::BondOrder::Double]);
    assert_eq!(s.formal_charges, [0, 0]);
    e.undo();
    assert_eq!(e.export_structure().formal_charges, [0, 1, 0]);
    v.set_frame(1);
    let e = molviz_app::StructureEditor::new(Some(&v));
    assert!(
        e.xyz_viewer()
            .unwrap()
            .export_structure()
            .unwrap()
            .bonds
            .is_empty()
    );
}
