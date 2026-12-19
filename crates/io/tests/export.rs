use molviz_core::Element;
use molviz_io::export::{Format, Options, Structure, Template};
use std::io::Cursor;

fn geometry() -> Structure {
    Structure {
        name: "test".into(),
        elements: vec![Element(6), Element(8)],
        positions: vec![[0., 0., 0.], [1.21, 0., 0.]],
        bonds: vec![[0, 1]],
        charges: vec![0.4, -0.4],
        energy: Some(-1.5),
        ..Default::default()
    }
}

fn output(format: Format) -> String {
    geometry()
        .write(&Options {
            format,
            ..Default::default()
        })
        .unwrap()
}

#[test]
fn xyz_and_pdb_round_trip() {
    for f in [Format::Xyz, Format::Pdb] {
        let text = output(f);
        if f == Format::Pdb {
            let atom = text.lines().next().unwrap();
            assert_eq!(atom.len(), 80);
            assert_eq!(&atom[76..78], " C");
            assert!(text.contains("CONECT    1    2"));
            if !cfg!(feature = "md") {
                assert!(molviz_io::detect_format(text.as_bytes()).is_none());
                continue;
            }
        }
        let mut r = molviz_io::open(Box::new(Cursor::new(text.into_bytes()))).unwrap();
        assert_eq!(r.topology.elements, geometry().elements);
        assert_eq!(r.topology.bonds, geometry().bonds);
        assert_eq!(
            r.trajectory.read_frame(0).unwrap().positions,
            geometry().positions
        );
    }
}

#[test]
fn mdl_fixed_fields_orders_and_large_structures() {
    let mol = output(Format::Mol);
    assert!(mol.ends_with("M  END\n"));
    assert_eq!(&mol.lines().nth(3).unwrap()[..6], "  2  1");
    assert_eq!(&mol.lines().nth(5).unwrap()[..10], "    1.2100");
    assert_eq!(&mol.lines().nth(6).unwrap()[..9], "  1  2  2");
    let sdf = output(Format::Sdf);
    assert!(sdf.starts_with(&mol) && sdf.ends_with("$$$$\n") && sdf.contains("<Energy_Eh>\n-1.5"));
    let mut large = geometry();
    large.elements.resize(1000, Element(1));
    large.positions.resize(1000, [0.; 3]);
    let v3 = large
        .write(&Options {
            format: Format::Mol,
            ..Default::default()
        })
        .unwrap();
    assert!(v3.contains("V3000") && v3.contains("M  V30 COUNTS 1000 1"));
    assert!(v3.contains("M  V30 1 2 1 2\nM  V30 END BOND"));
}

#[test]
fn arbitrary_layout_units_precision_and_connectivity() {
    let options = Options {
        format: Format::Custom, charge: -1, multiplicity: 2,
        template: "q={{charge}} m={{multiplicity}}\n{{#bonds}}{{a0}}-{{b0}} {{order}} {{length:.1}}\n{{/bonds}}XYZ\n{{#atoms}}{{symbol:<2}} {{x:5.2}} {{q:.1}}\n{{/atoms}}".into(),
        ..Default::default()
    };
    assert_eq!(
        geometry().write(&options).unwrap(),
        "q=-1 m=2\n0-1 2.0 1.2\nXYZ\nC   0.00 0.4\nO   1.21 -0.4\n"
    );
    let bohr = Options {
        bohr: true,
        template: "{{units}} {{#atoms}}{{x:.2}} {{/atoms}}".into(),
        ..options
    };
    assert_eq!(geometry().write(&bohr).unwrap(), "bohr 0.00 2.29 ");
    assert!(output(Format::Orca).contains("* xyz 0 1\nC"));
    assert!(output(Format::Gaussian).ends_with("\n\n1 2 2.0\n2\n\n"));
    let mut structure = geometry();
    structure.atom_ids = vec![47, 19];
    let template = Template::parse(
        "{{frame0}} {{#bonds}}{{a_symbol}}{{a_id}}-{{b_symbol}}{{b_id}} {{order:.2e}}{{/bonds}}",
    )
    .unwrap();
    assert_eq!(
        template.render(&structure, &Options::default()).unwrap(),
        format!("{} C47-O19 2.00e0", structure.frame)
    );
}

#[test]
fn reject_bad_templates_and_inconsistent_data() {
    for text in [
        "",
        "{{bad}}",
        "{{#atoms}}",
        "{{#bonds}}{{symbol}}{{/bonds}}",
        "{{x}}",
        "{{#atoms}}{{x:.900}}{{/atoms}}",
        "{{#atoms}}{{i:.2e}}{{/atoms}}",
        "{{name:.3}}",
        "{{#atoms}}{{#bonds}}",
        "{{name",
    ] {
        assert!(Template::parse(text).is_err(), "{text}");
    }
    let mut s = geometry();
    s.charges.clear();
    assert!(
        Template::parse("{{#atoms}}{{q}}{{/atoms}}")
            .unwrap()
            .render(&s, &Options::default())
            .is_err()
    );
    s.bonds[0][1] = 3;
    assert!(s.write(&Options::default()).is_err());
}

/// Optional cross-check against an independent CTfile / PDB implementation.
#[test]
#[ignore = "requires Python with RDKit"]
fn rdkit_reads_structure_exports() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut large = geometry();
    large.elements.resize(1000, Element(1));
    large
        .positions
        .extend((2..1000).map(|i| [3.0 * i as f32, 0., 0.]));
    let records = [
        output(Format::Mol),
        output(Format::Sdf).repeat(2),
        large
            .write(&Options {
                format: Format::Mol,
                ..Default::default()
            })
            .unwrap(),
        output(Format::Pdb),
        output(Format::Xyz),
        output(Format::Mol2),
    ];
    let mut child =
        Command::new(std::env::var_os("MOLVIZ_PYTHON").unwrap_or_else(|| "python".into()))
            .args([
                "-c",
                r#"
import io, sys
from rdkit import Chem
mol, sdf, large, pdb, xyz, mol2 = sys.stdin.buffer.read().decode().split('\0')
def check(m, n=2, order=True):
    assert m is not None and m.GetNumAtoms() == n
    assert m.GetAtomWithIdx(1).GetSymbol() == 'O'
    assert abs(m.GetConformer().GetAtomPosition(1).x - 1.21) < 1e-5
    if order:
        assert m.GetNumBonds() == 1
        assert m.GetBondBetweenAtoms(0, 1).GetBondTypeAsDouble() == 2.0
check(Chem.MolFromMolBlock(mol, removeHs=False))
records = list(Chem.ForwardSDMolSupplier(io.BytesIO(sdf.encode()), removeHs=False))
assert len(records) == 2
for m in records:
    check(m)
    assert float(m.GetProp('Energy_Eh')) == -1.5
check(Chem.MolFromMolBlock(large, removeHs=False), 1000)
p = Chem.MolFromPDBBlock(pdb, removeHs=False, proximityBonding=False)
check(p, order=False)
assert p.GetNumBonds() == 1
check(Chem.MolFromXYZBlock(xyz), order=False)
check(Chem.MolFromMol2Block(mol2, sanitize=False, removeHs=False))
"#,
            ])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(records.join("\0").as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}
