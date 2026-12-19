use super::*;

fn chain() -> StructureEditor {
    let mut e = StructureEditor::new(None);
    e.geometry.positions = vec![
        [0., 1., 0.],
        [0., 0., 0.],
        [1.4, 0., 0.],
        [1.4, 1., 1.],
        [-0.8, 1.4, 0.],
        [1.4, 1.5, 1.8],
        [9., 9., 9.],
    ];
    e.geometry.topology.elements = vec![Element(6); 7];
    e.geometry.groups = vec![0; 7];
    e.geometry.topology.bonds = vec![[0, 1], [1, 2], [2, 3], [0, 4], [3, 5]];
    e
}
fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-3, "{a} != {b}");
}

#[test]
fn picking_a_bond_prefers_the_near_endpoint_and_nearest_visible_segment() {
    let mut e = chain();
    assert_eq!(e.pick_bond(Vec3::new(0.45, 0., 4.), -Vec3::Z), Some([2, 1]));
    assert_eq!(e.pick_bond(Vec3::new(1., 0., 4.), -Vec3::Z), Some([1, 2]));
    assert_eq!(e.pick_bond(Vec3::new(1., -0.5, 4.), -Vec3::Z), None);
    assert_eq!(e.pick_bond(Vec3::new(1., 0., 4.), Vec3::Z), None);
    e.geometry.positions[0] = [0., 0., 1.];
    e.geometry.positions[3] = [1.4, 0., 1.];
    e.geometry.topology.bonds.push([0, 3]);
    assert_eq!(e.pick_bond(Vec3::new(1., 0., 4.), -Vec3::Z), Some([0, 3]));
}

#[test]
fn both_sides_and_last_side_reach_the_requested_internal_coordinate() {
    for sides in [EditSides::Both, EditSides::Last] {
        for (selection, target) in [
            (vec![1, 2], 2.9),
            (vec![0, 1, 2], 124.),
            (vec![0, 1, 2, 3], -153.),
            (vec![0, 1, 2, 3], 178.),
        ] {
            let mut e = chain();
            e.geometry.selection = selection;
            let before = e.xyz();
            let a = e.position(4);
            let b = e.position(5);
            let arm = e.position(3).distance(b);
            e.set_internal(target, sides).unwrap();
            near(e.internal_value().unwrap(), target);
            near(e.position(3).distance(e.position(5)), arm);
            near(
                e.position(0).distance(e.position(4)),
                Vec3::new(0., 1., 0.).distance(a),
            );
            assert!(e.position(5).distance(b) > 0.01);
            assert_eq!(e.position(4) == a, sides == EditSides::Last);
            assert_eq!(e.position(6), Vec3::splat(9.));
            let after = e.xyz();
            e.undo();
            assert_eq!(e.xyz(), before);
            e.redo();
            assert_eq!(e.xyz(), after);
        }
    }
}
#[test]
fn ring_and_degenerate_torsion_fail_without_mutation() {
    let mut e = chain();
    e.geometry.topology.bonds.push([0, 3]);
    e.geometry.selection = vec![0, 1, 2, 3];
    let before = e.xyz();
    assert!(e.set_internal(20., EditSides::Both).is_err());
    assert_eq!(e.xyz(), before);
    assert!(!e.can_undo());
    assert!(e.select_bond_side(1, 2).is_err());
    e.geometry.positions[0] = [-1., 0., 0.];
    assert!(e.internal_value().is_none());
}
#[test]
fn templates_have_connected_finite_geometry_and_undo_as_one_command() {
    for &f in Fragment::ORGANIC.iter().chain(Fragment::ORGANOMETALLIC) {
        let mut e = StructureEditor::new(None);
        e.add(Element(26), Vec3::ZERO);
        let preview = e.fragment_preview(f, Vec3::ZERO, Some(0)).unwrap();
        assert_eq!(e.geometry.positions.len(), 1);
        e.insert_fragment(f, Vec3::ZERO, Some(0));
        for (i, &(element, point)) in preview.atoms().iter().enumerate() {
            assert_eq!(e.element(i + 1), element);
            assert_eq!(e.position(i + 1), point);
        }
        assert_eq!(preview.bonds().count(), e.geometry.topology.bonds.len());
        let n = e.geometry.positions.len();
        assert_eq!(e.selection().len(), n - 1);
        assert!(e.geometry.positions.iter().flatten().all(|x| x.is_finite()));
        let mut seen = vec![false; n];
        let mut stack = vec![0];
        seen[0] = true;
        while let Some(i) = stack.pop() {
            for j in e.geometry.neighbors(i) {
                if !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        assert!(seen.into_iter().all(|v| v), "{f:?}");
        e.undo();
        assert_eq!(e.geometry.topology.elements, [Element(26)]);
        e.redo();
        assert_eq!(e.geometry.positions.len(), n);
    }
}
#[test]
fn substituting_hydrogen_reindexes_the_host_and_preserves_the_attachment_vector() {
    let mut e = StructureEditor::new(None);
    e.add(Element(1), Vec3::Y);
    e.add(Element(6), Vec3::ZERO);
    let original = e.xyz();
    let preview = e
        .fragment_preview(Fragment::Cyano, Vec3::Y, Some(0))
        .unwrap();
    e.insert_fragment(Fragment::Cyano, Vec3::Y, Some(0));
    assert_eq!(preview.atoms()[0].1, e.position(1));
    assert_eq!(
        e.geometry.topology.elements,
        [Element(6), Element(6), Element(7)]
    );
    assert_eq!(e.position(1).normalize(), Vec3::Y);
    assert!(e.geometry.neighbors(0).any(|i| i == 1));
    e.undo();
    assert_eq!(e.xyz(), original);
}
#[test]
fn bond_side_drag_is_rigid_and_molecular_rotations_preserve_the_mass_center() {
    let mut e = chain();
    e.select_bond_side(1, 2).unwrap();
    let a = e.position(3);
    let b = e.position(5);
    e.preview_drag(3, a + Vec3::Y);
    e.preview_drag(3, a + 2. * Vec3::Y);
    e.finish_move();
    assert_eq!(e.position(5), b + 2. * Vec3::Y);
    assert_eq!(e.position(1), Vec3::ZERO);
    e.undo();
    assert_eq!(e.position(5), b);
    e.geometry.topology.elements[0] = Element(79);
    let original_center = e.mass_center();
    let destination = Vec3::new(5., -3., 2.);
    e.set_mass_center(destination).unwrap();
    near(e.mass_center().distance(destination), 0.);
    let old = e.position(0);
    e.rotate_molecule(Vec3::Z, 90.).unwrap();
    near(e.mass_center().distance(destination), 0.);
    near(
        e.position(0).distance(
            destination
                + glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2) * (old - destination),
        ),
        0.,
    );
    e.undo();
    e.undo();
    near(e.mass_center().distance(original_center), 0.);
}

#[test]
fn live_rotation_has_no_incremental_drift_and_only_one_history_entry() {
    let mut e = chain();
    let before = e.xyz();
    let axis = Vec3::new(1., -2., 3.);
    for angle in 1..=360 {
        e.preview_rotation(axis, angle as f32).unwrap();
    }
    assert_eq!(e.xyz(), before);
    e.finish_move();
    assert!(!e.modified() && !e.can_undo());
    for angle in 1..=237 {
        e.preview_rotation(axis, angle as f32).unwrap();
    }
    e.finish_move();
    let after = e.xyz();
    let mut single = chain();
    single.rotate_molecule(axis, 237.).unwrap();
    assert_eq!(after, single.xyz());
    e.undo();
    assert_eq!(e.xyz(), before);
    assert!(!e.can_undo());
    e.preview_mass_center(Vec3::splat(1.)).unwrap();
    e.cancel_move();
    assert_eq!(e.xyz(), before);
    e.redo();
    assert_eq!(e.xyz(), after);
}

#[test]
fn internal_preview_keeps_the_same_branches_through_extreme_values() {
    for sides in [EditSides::Both, EditSides::Last] {
        for (selection, extreme, target) in [
            (vec![1, 2], 8., 1.7),
            (vec![0, 1, 2], 180., 114.2),
            (vec![0, 1, 2, 3], 179., -135.),
        ] {
            let mut e = chain();
            e.geometry.selection = selection;
            let original = e.geometry.clone();
            e.preview_internal(extreme, sides).unwrap();
            e.preview_internal(target, sides).unwrap();
            near(e.internal_value().unwrap(), target);
            e.finish_move();
            assert_eq!(original.topology.bonds, e.geometry.topology.bonds);
            assert_eq!(e.undo.len(), 1);
            e.undo();
            assert_eq!(e.geometry.positions, original.positions);
            e.preview_internal(target, sides).unwrap();
            e.cancel_move();
            assert!(e.can_redo());
            assert_eq!(e.geometry.positions, original.positions);
        }
    }
}
