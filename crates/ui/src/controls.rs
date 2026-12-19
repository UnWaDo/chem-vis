//! User bindings are stored using stable egui key names. Matching is exact:
//! a more specific shortcut must never trigger the unmodified action too.
use super::*;
use egui::{Key, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod preferences;
pub(super) use preferences::Preferences;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub(super) enum Action {
    Open,
    Folder,
    Link,
    New,
    Export,
    Settings,
    Edit,
    Source,
    Find,
    View,
    Fit,
    Calculate,
    Play,
    Next,
    Previous,
    Frequencies,
    Rebond,
    Clear,
    Measure,
    Undo,
    Redo,
    SelectAll,
    Delete,
    RotateLeft,
    RotateRight,
    RotateUp,
    RotateDown,
    PanLeft,
    PanRight,
    PanUp,
    PanDown,
    ZoomIn,
    ZoomOut,
    RollLeft,
    RollRight,
}

use Action::*;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_fonts_cover_shortcuts_and_interface_text() {
        use std::{collections::BTreeSet, fs, path::Path};
        fn collect(path: &Path, chars: &mut BTreeSet<char>) {
            for entry in fs::read_dir(path).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    collect(&path, chars);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let source = fs::read_to_string(path).unwrap();
                    for line in source.lines().filter(|l| !l.trim_start().starts_with("//")) {
                        chars.extend(line.chars().filter(|ch| !ch.is_ascii()));
                    }
                }
            }
        }
        let mut chars = BTreeSet::new();
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        for dir in ["ui", "app", "io", "core", "vfs", "modules", "render"] {
            collect(&crates.join(dir).join("src"), &mut chars);
        }
        for &key in Key::ALL {
            chars.extend(Chord::new(key, Modifiers::CTRL).label(true).chars());
        }
        chars.extend('А'..='я');
        chars.extend(['ё', 'Ё']);
        egui::Context::default()
            .run_ui(Default::default(), |ui| {
                for font in [FontId::proportional(14.), FontId::monospace(14.)] {
                    let missing: String = ui.fonts_mut(|fonts| {
                        chars
                            .iter()
                            .copied()
                            .filter(|&ch| !fonts.has_glyph(&font, ch))
                            .collect()
                    });
                    assert!(missing.is_empty(), "Missing glyphs in {font:?}: {missing}");
                }
            })
            .drop_without_applying_deltas();
    }

    #[test]
    fn bindings_are_unique_reassignable_and_persistent() {
        let mut c = Controls::default();
        assert_eq!(
            Chord::new(Key::Plus, Modifiers::SHIFT),
            Chord::new(Key::Plus, Modifiers::NONE)
        );
        let mut all = Vec::new();
        for keys in c.bindings.values() {
            for key in keys {
                assert!(!all.contains(key));
                all.push(*key);
                assert_eq!(*key, Chord::try_from(key.label(false)).unwrap());
            }
        }
        let space = Chord::new(Key::Space, Modifiers::NONE);
        c.bind(Play, 0, space);
        assert_eq!(c.assigned(space), Some(Play));
        assert!(c.bindings[&Fit].is_empty());
        c.drag = [Drag::Pan, Drag::Roll, Drag::Off];
        c.wheel = Wheel::Steps;
        c.zoom_speed = 2.5;
        let mut viewer = Viewer::new();
        viewer.set_preference("controls", &toml::to_string(&c).unwrap());
        assert_eq!(Controls::load(&viewer), c);
        viewer.set_preference("controls", "not valid");
        assert_eq!(Controls::load(&viewer), Controls::default());
    }

    #[test]
    fn configured_drags_wheel_and_disabled_buttons_drive_the_viewport() {
        fn run(controls: &Controls, button: PointerButton, primary: bool) -> (OrbitCamera, i32) {
            let ctx = egui::Context::default();
            let mut camera = OrbitCamera::default();
            let mut steps = 0;
            let mut frame = |events| {
                let raw = egui::RawInput {
                    events,
                    ..Default::default()
                };
                ctx.run_ui(raw, |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(300., 200.), egui::Sense::click_and_drag());
                    steps += controls.navigate(ui, &response, rect, &mut camera, primary);
                })
                .drop_without_applying_deltas();
            };
            let press = |pos, pressed| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let from = pos2(100., 100.);
            let to = pos2(150., 120.);
            frame(vec![]);
            frame(vec![egui::Event::PointerMoved(from), press(from, true)]);
            frame(vec![egui::Event::PointerMoved(to)]);
            frame(vec![press(to, false)]);
            frame(vec![egui::Event::MouseWheel {
                delta: vec2(0., -1.),
                unit: egui::MouseWheelUnit::Line,
                source: egui::MouseWheelSource::Unknown,
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
            }]);
            (camera, steps)
        }
        let mut controls = Controls {
            drag: [Drag::Pan, Drag::Roll, Drag::Off],
            wheel: Wheel::Steps,
            ..Default::default()
        };
        let original = OrbitCamera::default();
        let (panned, steps) = run(&controls, PointerButton::Primary, true);
        assert_eq!(steps, 1);
        assert_ne!(panned.target, original.target);
        assert_eq!(panned.rotation, original.rotation);
        assert_eq!(panned.distance, original.distance);
        controls.reverse_wheel = true;
        controls.reverse_x = true;
        let (reverse, steps) = run(&controls, PointerButton::Primary, true);
        assert_eq!(steps, -1);
        assert_eq!(reverse.target.x, -panned.target.x);
        assert_eq!(run(&controls, PointerButton::Primary, false).0, original);
        assert_ne!(
            run(&controls, PointerButton::Secondary, true).0.rotation,
            original.rotation
        );
        assert_eq!(run(&controls, PointerButton::Middle, true).0, original);
        controls.wheel = Wheel::Off;
        assert_eq!(run(&controls, PointerButton::Middle, true), (original, 0));
    }

    #[test]
    fn modifiers_and_text_focus_keep_actions_separate() {
        let mut controls = Controls::default();
        let context = egui::Context::default();
        controls.bind(Next, 0, Chord::new(Key::A, Modifiers::ALT));
        for (modifiers, focus, expected) in [
            (Modifiers::NONE, false, 0),
            (Modifiers::ALT, false, 1),
            (Modifiers::ALT | Modifiers::SHIFT, false, 0),
            (Modifiers::ALT, true, 0),
        ] {
            let input = egui::RawInput {
                events: vec![
                    egui::Event::ModifiersChanged(modifiers),
                    egui::Event::Key {
                        key: Key::A,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    },
                ],
                ..Default::default()
            };
            context
                .run_ui(input, |ui| {
                    if focus {
                        ui.text_edit_singleline(&mut String::new()).request_focus();
                    }
                    assert_eq!(controls.steps(ui), expected);
                })
                .drop_without_applying_deltas();
        }
    }
}
const ACTIONS: &[(Action, &str, &[&str])] = &[
    (Open, "Open file", &["Ctrl+O"]),
    (Folder, "Open folder", &["Ctrl+Shift+O"]),
    (Link, "Open link", &[]),
    (New, "New structure", &["Ctrl+N"]),
    (Export, "Export structure", &["Ctrl+S"]),
    (Settings, "Settings", &["Ctrl+Comma"]),
    (Edit, "Edit structure", &["E"]),
    (Source, "Source / molecule", &["S"]),
    (Find, "Find in source", &["Ctrl+F"]),
    (View, "View panel", &["V"]),
    (Fit, "Fit to window", &["Space"]),
    (Calculate, "Calculate", &[]),
    (Play, "Play / pause frames or mode", &["P"]),
    (Next, "Next frame or mode", &["ArrowRight", "ArrowDown"]),
    (
        Previous,
        "Previous frame or mode",
        &["ArrowLeft", "ArrowUp"],
    ),
    (Frequencies, "Vibrational spectra", &[]),
    (Rebond, "Rebuild bonds", &[]),
    (Clear, "Clear selection", &[]),
    (Measure, "Keep measurement", &[]),
    (Undo, "Undo edit", &["Ctrl+Z"]),
    (Redo, "Redo edit", &["Ctrl+Shift+Z", "Ctrl+Y"]),
    (SelectAll, "Select all atoms", &["Ctrl+A"]),
    (Delete, "Delete selection", &["Delete"]),
    (RotateLeft, "Rotate left", &["Shift+ArrowLeft"]),
    (RotateRight, "Rotate right", &["Shift+ArrowRight"]),
    (RotateUp, "Rotate up", &["Shift+ArrowUp"]),
    (RotateDown, "Rotate down", &["Shift+ArrowDown"]),
    (PanLeft, "Pan left", &["Ctrl+ArrowLeft"]),
    (PanRight, "Pan right", &["Ctrl+ArrowRight"]),
    (PanUp, "Pan up", &["Ctrl+ArrowUp"]),
    (PanDown, "Pan down", &["Ctrl+ArrowDown"]),
    (ZoomIn, "Zoom in", &["Plus", "Equals"]),
    (ZoomOut, "Zoom out", &["Minus"]),
    (RollLeft, "Roll left", &[]),
    (RollRight, "Roll right", &[]),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
struct Chord {
    key: Key,
    command: bool,
    alt: bool,
    shift: bool,
}

impl Chord {
    fn new(key: Key, mods: Modifiers) -> Self {
        Self {
            key,
            command: mods.command || mods.ctrl || mods.mac_cmd,
            alt: mods.alt,
            // Some layouts deliver Shift and the logical '+' together,
            // others (and the number pad) deliver just the '+'.
            shift: mods.shift && key != Key::Plus,
        }
    }

    fn label(self, pretty: bool) -> String {
        let mut text = String::new();
        if self.command {
            text.push_str(if pretty && cfg!(target_os = "macos") {
                "Cmd+"
            } else {
                "Ctrl+"
            });
        }
        if self.alt {
            text.push_str("Alt+");
        }
        if self.shift {
            text.push_str("Shift+");
        }
        // The small triangular arrow glyphs used by egui aren't in the
        // bundled fonts. Keep key labels legible on every platform.
        text.push_str(
            if pretty
                && !matches!(
                    self.key,
                    Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
                )
            {
                self.key.symbol_or_name()
            } else {
                self.key.name()
            },
        );
        text
    }
}

impl TryFrom<String> for Chord {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        let mut mods = Modifiers::NONE;
        let mut fields = value.split('+');
        let name = fields.next_back().ok_or("Missing shortcut key")?;
        for m in fields {
            match m {
                "Ctrl" => mods.command = true,
                "Alt" => mods.alt = true,
                "Shift" => mods.shift = true,
                _ => return Err(format!("Unknown modifier {m}")),
            }
        }
        let key = Key::from_name(name)
            .filter(|k| *k != Key::Escape)
            .ok_or("Unsupported shortcut key")?;
        Ok(Self::new(key, mods))
    }
}
impl From<Chord> for String {
    fn from(value: Chord) -> Self {
        value.label(false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Drag {
    Rotate,
    Pan,
    Zoom,
    Roll,
    Off,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Wheel {
    Zoom,
    Roll,
    Steps,
    Off,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Controls {
    bindings: BTreeMap<Action, Vec<Chord>>,
    drag: [Drag; 3],
    wheel: Wheel,
    pub click_selects: bool,
    pub double_click_fits: bool,
    pub hover_atoms: bool,
    reverse_wheel: bool,
    reverse_x: bool,
    reverse_y: bool,
    orbit_speed: f32,
    pan_speed: f32,
    zoom_speed: f32,
    key_speed: f32,
    touch_pan: bool,
    touch_roll: bool,
    touch_zoom: bool,
}

impl Default for Controls {
    fn default() -> Self {
        let bindings = ACTIONS
            .iter()
            .map(|&(action, _, keys)| {
                (
                    action,
                    keys.iter()
                        .map(|s| Chord::try_from(s.to_string()).expect("valid default shortcut"))
                        .collect(),
                )
            })
            .collect();
        Self {
            bindings,
            drag: [Drag::Rotate, Drag::Pan, Drag::Pan],
            wheel: Wheel::Zoom,
            click_selects: true,
            double_click_fits: true,
            hover_atoms: false,
            reverse_wheel: false,
            reverse_x: false,
            reverse_y: false,
            orbit_speed: 1.,
            pan_speed: 1.,
            zoom_speed: 1.,
            key_speed: 1.,
            touch_pan: true,
            touch_roll: true,
            touch_zoom: true,
        }
    }
}

impl Controls {
    pub fn load(viewer: &Viewer) -> Self {
        let Some(mut out) = viewer
            .preference("controls")
            .and_then(|s| toml::from_str::<Self>(s).ok())
        else {
            return Self::default();
        };
        let mut seen = Vec::new();
        for keys in out.bindings.values_mut() {
            keys.truncate(2);
            keys.retain(|key| {
                if seen.contains(key) {
                    false
                } else {
                    seen.push(*key);
                    true
                }
            });
        }
        for (action, mut keys) in Self::default().bindings {
            keys.retain(|key| !seen.contains(key));
            out.bindings.entry(action).or_insert(keys);
        }
        for speed in [
            &mut out.orbit_speed,
            &mut out.pan_speed,
            &mut out.zoom_speed,
            &mut out.key_speed,
        ] {
            if !(0.1..=4.).contains(speed) {
                *speed = 1.;
            }
        }
        out
    }

    fn assigned(&self, chord: Chord) -> Option<Action> {
        self.bindings
            .iter()
            .find_map(|(&a, keys)| keys.contains(&chord).then_some(a))
    }

    fn bind(&mut self, action: Action, slot: usize, chord: Chord) {
        if let Some(old) = self.assigned(chord) {
            if old == action {
                return;
            }
            self.bindings
                .get_mut(&old)
                .unwrap()
                .retain(|&key| key != chord);
        }
        let keys = self.bindings.entry(action).or_default();
        if slot < keys.len() {
            keys[slot] = chord;
        } else if keys.len() < 2 {
            keys.push(chord);
        }
    }

    pub fn hint(&self, action: Action, label: &str) -> String {
        match self.bindings.get(&action).and_then(|v| v.first()) {
            Some(key) => format!("{label} · {}", key.label(true)),
            None => label.to_owned(),
        }
    }

    fn count(&self, ui: &egui::Ui, action: Action, repeat: bool) -> usize {
        let keys = &self.bindings[&action];
        ui.input(|input| {
            input
                .events
                .iter()
                .filter(|event| {
                    matches!(event,
                        egui::Event::Key { key, pressed:true, repeat:r,modifiers,.. }
                        if (repeat || !*r) && keys.contains(&Chord::new(*key,*modifiers))
                    )
                })
                .count()
        })
    }

    pub fn pressed(&self, ui: &egui::Ui, action: Action) -> bool {
        self.count(ui, action, false) > 0
    }

    pub fn steps(&self, ui: &egui::Ui) -> i32 {
        if !free_keys(ui) {
            return 0;
        }
        self.count(ui, Next, true) as i32 - self.count(ui, Previous, true) as i32
    }

    pub fn move_camera(&self, ui: &egui::Ui, camera: &mut OrbitCamera, height: f32) -> bool {
        if !free_keys(ui) || height <= 0. {
            return false;
        }
        ui.input(|input| {
            let held = |action| {
                self.bindings[&action]
                    .iter()
                    .any(|k| input.key_down(k.key) && *k == Chord::new(k.key, input.modifiers))
            };
            let axis = |minus, plus| f32::from(held(plus)) - f32::from(held(minus));
            let dt = input.stable_dt.min(0.1) * self.key_speed;
            let turn = vec2(axis(RotateLeft, RotateRight), axis(RotateUp, RotateDown))
                * (KEY_ROTATE_SPEED * dt);
            let pan =
                vec2(axis(PanLeft, PanRight), axis(PanUp, PanDown)) * (height * KEY_PAN_SPEED * dt);
            let zoom = axis(ZoomOut, ZoomIn) * KEY_ZOOM_SPEED * dt;
            let roll = axis(RollLeft, RollRight) * KEY_ROTATE_SPEED * dt;
            if turn != Vec2::ZERO {
                camera.rotate(turn.x, turn.y);
            }
            if pan != Vec2::ZERO {
                camera.pan(pan.x, pan.y, height);
            }
            if zoom != 0. {
                camera.zoom(zoom.exp());
            }
            if roll != 0. {
                camera.roll(roll);
            }
            turn != Vec2::ZERO || pan != Vec2::ZERO || zoom != 0. || roll != 0.
        })
    }

    /// The editor reserves left drags on editable targets. Empty space and
    /// the other buttons use the same camera bindings as the viewer.
    pub fn navigate(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: Rect,
        camera: &mut OrbitCamera,
        primary: bool,
    ) -> i32 {
        if !rect.is_positive() || egui::Popup::is_any_open(ui.ctx()) {
            return 0;
        }
        let dir = |rev| if rev { -1. } else { 1. };
        if let Some(touch) = ui
            .input(|input| input.multi_touch())
            .filter(|_| response.contains_pointer() || response.dragged())
        {
            if self.touch_zoom {
                camera.zoom(touch.zoom_delta.powf(self.zoom_speed));
            }
            if self.touch_roll {
                camera.roll(touch.rotation_delta * self.orbit_speed);
            }
            if self.touch_pan {
                let t = touch.translation_delta * self.pan_speed;
                camera.pan(t.x, t.y, rect.height());
            }
            return 0;
        }
        for (button, action) in [
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
        ]
        .into_iter()
        .zip(self.drag)
        {
            if (!primary && button == PointerButton::Primary) || !response.dragged_by(button) {
                continue;
            }
            let delta = response.drag_delta() * vec2(dir(self.reverse_x), dir(self.reverse_y));
            let orbit = delta * (ROTATE_SPEED * self.orbit_speed);
            match action {
                Drag::Rotate => camera.rotate(orbit.x, orbit.y),
                Drag::Pan => camera.pan(
                    delta.x * self.pan_speed,
                    delta.y * self.pan_speed,
                    rect.height(),
                ),
                Drag::Zoom => camera.zoom((-delta.y * 0.01 * self.zoom_speed).exp()),
                Drag::Roll => camera.roll(orbit.x),
                Drag::Off => {}
            }
            break;
        }
        if !response.hovered() {
            return 0;
        }
        let (scroll, raw, pinch) = ui.input(|input| {
            let raw = input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::MouseWheel {
                        delta, modifiers, ..
                    } if !modifiers.command => Some(delta.y),
                    _ => None,
                })
                .sum::<f32>();
            (input.smooth_scroll_delta.y, raw, input.zoom_delta())
        });
        let sign = dir(self.reverse_wheel);
        if self.touch_zoom && pinch != 1. {
            camera.zoom(pinch.powf(self.zoom_speed));
        }
        match self.wheel {
            Wheel::Zoom if scroll != 0. => {
                camera.zoom((sign * scroll * SCROLL_ZOOM_SPEED * self.zoom_speed).exp())
            }
            Wheel::Roll if scroll != 0. => camera.roll(sign * scroll * 0.004 * self.orbit_speed),
            Wheel::Steps if raw != 0. => return -(sign * raw).signum() as i32,
            _ => {}
        }
        0
    }
}

pub(super) fn free_keys(ui: &egui::Ui) -> bool {
    !ui.ctx().egui_wants_keyboard_input()
        && !egui::Popup::is_any_open(ui.ctx())
        && ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none())
}

impl MolvizApp {
    pub(super) fn input_blocked(&self) -> bool {
        #[cfg(feature = "plugins")]
        if self.extensions.has_result() {
            return true;
        }
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if self.calculation.open {
            return true;
        }
        self.preferences.is_some()
            || self.xyz_energy.is_some()
            || self.export.is_some()
            || self.link_form.is_some()
            || self.drawer
    }

    pub(super) fn select_frequencies(&mut self) {
        if self.spectrum
            && self.viewer.vibrations().is_none()
            && let Some(index) = self.viewer.nearest_frequencies()
        {
            self.choose_section(index);
            self.panel_tab = PanelTab::Sections;
        }
    }

    pub(super) fn dispatch_shortcuts(&mut self, ui: &egui::Ui) {
        if self.input_blocked() || !free_keys(ui) || ui.input(|i| i.pointer.any_down()) {
            return;
        }
        let pressed = |action| self.controls.pressed(ui, action);
        if pressed(Settings) {
            self.open_preferences();
            return;
        }
        if pressed(Export) {
            self.open_export();
            return;
        }
        #[cfg(all(
            feature = "calculation",
            not(any(target_arch = "wasm32", target_os = "android"))
        ))]
        if pressed(Calculate) && self.viewer.module_enabled(Builtin::Calculation) {
            self.calculation.request();
            return;
        }
        #[cfg(feature = "editor")]
        if let Some(editor) = &mut self.editor {
            if pressed(View) && self.viewer.module_enabled(Builtin::View) {
                editor.toggle_view();
            }
            return;
        }
        if pressed(Open) {
            if let Some(pick) = &mut self.pick_file {
                pick();
            }
        } else if pressed(Folder) {
            if let Some(pick) = &mut self.pick_folder {
                pick();
            }
        } else if pressed(Link) {
            self.link_form = Some(LinkForm::default());
        } else if pressed(New) || pressed(Edit) && self.viewer.num_atoms() > 0 {
            #[cfg(feature = "editor")]
            if self.viewer.module_enabled(Builtin::Editor) {
                self.start_editor(pressed(New));
            }
        } else if pressed(Source) && self.viewer.has_source() {
            self.toggle_source();
        } else if pressed(Find) && self.viewer.has_source() {
            if !self.source.visible {
                self.toggle_source();
            }
            self.source.focus_find = true;
        } else if pressed(View) && self.viewer.module_enabled(Builtin::View) {
            #[cfg(feature = "view")]
            {
                self.view_panel.open = !self.view_panel.open || self.source.visible;
                self.source.visible = false;
            }
        } else if pressed(Frequencies) {
            self.spectrum = !self.spectrum;
            self.select_frequencies();
        } else if !self.source.visible {
            if pressed(Play) && self.viewer.mode().is_some() {
                self.player.playing = false;
                self.viewer.toggle_vibration_pause(ui.input(|i| i.time));
            } else if pressed(Play)
                && self
                    .viewer
                    .frames_in_view()
                    .is_some_and(|s| s.frames.len() > 1)
            {
                self.player.playing = !self.player.playing;
                self.player.next_step = ui.input(|i| i.time);
            }
            if pressed(Rebond) {
                self.viewer.rebond();
            }
            if pressed(Clear) {
                self.viewer.clear_selection();
            }
            if pressed(Measure) {
                self.viewer.keep_selection();
            }
        }
    }
}
