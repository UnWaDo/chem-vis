//! Exercise the verbatim examples distributed with the two user skills.
use molviz_app::{
    ViewPreset, Viewer,
    export::{Format, Options},
};
use std::io::Cursor;

fn example<'a>(skill: &'a str, tag: &str) -> &'a str {
    skill
        .split_once(&format!("```{tag}"))
        .unwrap()
        .1
        .trim_start_matches(['\r', '\n'])
        .split_once("```")
        .unwrap()
        .0
}

#[test]
fn template_example_preserves_order_and_precision() {
    let source = include_str!("../../../skills/molviz-use/SKILL.md");
    let template = example(source, "text").replace("\r\n", "\n");
    let mut viewer = Viewer::new();
    viewer.open(
        "H2.xyz",
        Box::new(Cursor::new(b"2\nH2\nH 0 0 0\nH 0 0 0.74\n")),
    );
    let out = viewer
        .export_structure()
        .unwrap()
        .write(&Options {
            format: Format::Custom,
            template,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        out.trim(),
        "2 1\n1 H 0.00000000 0.00000000 0.00000000\n2 H 0.00000000 0.00000000 0.74000001\n1 2 1.0"
    );
}

#[test]
fn module_view_example_loads() {
    let source = include_str!("../../../skills/molviz-module/SKILL.md");
    let preset = ViewPreset::from_toml(example(source, "toml")).unwrap();
    let mut viewer = Viewer::new();
    viewer.apply_view(&preset);
    assert_eq!(viewer.background(), Some([22, 28, 36]));
}
