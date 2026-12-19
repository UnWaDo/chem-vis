//! Portable appearance presets. Camera offsets use units of molecular radius so a
//! saved view can also be used for a translated or differently sized structure.
use super::*;
use glam::Quat;
use molviz_render::Lighting;
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeSet};

const VERSION: u32 = 1;
pub const MAX_PRESET_BYTES: usize = 64 * 1024;
pub const BUILTIN_VIEWS: [(&str, &str, &str); 3] = [
    (
        "Print",
        include_str!("view/print.toml"),
        "White paper, parallel projection, fine bonds",
    ),
    (
        "Night",
        include_str!("view/night.toml"),
        "Dark background, brighter atoms and highlights",
    ),
    (
        "Orbitals",
        include_str!("view/orbitals.toml"),
        "Thin sticks and translucent blue and orange surfaces",
    ),
];

pub fn builtin_view(name: &str) -> Result<ViewPreset, String> {
    let (_, data, _) = BUILTIN_VIEWS
        .iter()
        .find(|(title, _, _)| *title == name)
        .ok_or("Unknown built-in view")?;
    ViewPreset::from_toml(data)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub atom_scale: f32,
    pub bond_scale: f32,
    pub label_scale: f32,
    pub show_bonds: bool,
    pub axes: bool,
    pub orthographic: bool,
    pub lighting: Lighting,
    pub background: Option<[u8; 3]>,
    pub bond_color: Option<[u8; 3]>,
    pub element_colors: BTreeMap<String, [u8; 3]>,
    pub element_scales: BTreeMap<String, f32>,
    pub element_styles: BTreeMap<String, AtomStyle>,
    pub hidden_elements: BTreeSet<String>,
    pub unbonded_elements: BTreeSet<String>,
    /// Scale factors for inferring connectivity. A local value replaces the global value.
    pub covalent_scale: f32,
    pub covalent_scales: BTreeMap<String, f32>,
    pub surface: Option<SurfaceStyle>,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            atom_scale: 1.,
            bond_scale: 1.,
            label_scale: 1.,
            show_bonds: true,
            axes: false,
            orthographic: false,
            lighting: Lighting::default(),
            background: None,
            bond_color: None,
            element_colors: BTreeMap::new(),
            element_scales: BTreeMap::new(),
            element_styles: BTreeMap::new(),
            hidden_elements: BTreeSet::new(),
            unbonded_elements: BTreeSet::new(),
            covalent_scale: 1.,
            covalent_scales: BTreeMap::new(),
            surface: None,
        }
    }
}

impl Appearance {
    pub fn radius_factor(&self, element: Element) -> f32 {
        if self.hidden_elements.contains(element.symbol()) {
            return 0.;
        }
        self.atom_scale
            * self
                .element_scales
                .get(element.symbol())
                .copied()
                .unwrap_or(1.)
    }

    pub fn style_for(&self, element: Element, fallback: AtomStyle) -> AtomStyle {
        self.element_styles
            .get(element.symbol())
            .copied()
            .unwrap_or(fallback)
    }

    pub fn covalent_factor(&self, element: Element) -> f32 {
        self.covalent_scales
            .get(element.symbol())
            .copied()
            .unwrap_or(self.covalent_scale)
    }

    pub fn custom_limits(&self) -> bool {
        self.covalent_scale != 1. || !self.covalent_scales.is_empty()
    }

    pub(super) fn find_bonds(&self, elements: &[Element], positions: &[[f32; 3]]) -> Vec<[u32; 2]> {
        molviz_core::detect_bonds_with(elements, positions, |e| self.covalent_factor(e))
    }

    pub fn reset_element(&mut self, symbol: &str) {
        self.element_styles.remove(symbol);
        self.hidden_elements.remove(symbol);
        self.unbonded_elements.remove(symbol);
        self.element_scales.remove(symbol);
        self.element_colors.remove(symbol);
        self.covalent_scales.remove(symbol);
    }

    pub fn clear_element_overrides(&mut self) {
        self.element_styles.clear();
        self.hidden_elements.clear();
        self.unbonded_elements.clear();
        self.element_scales.clear();
        self.element_colors.clear();
        self.covalent_scales.clear();
    }

    fn validate(&self) -> Result<(), String> {
        if !self.lighting.valid() {
            return Err("Invalid light direction or intensity".into());
        }
        if self
            .surface
            .is_some_and(|s| !(0.0..=1.0).contains(&s.opacity))
        {
            return Err("Invalid surface opacity".into());
        }
        if !(0.2..=2.5).contains(&self.atom_scale)
            || self
                .element_scales
                .values()
                .any(|v| !(0.2..=2.5).contains(v))
            || !(0.1..=3.).contains(&self.bond_scale)
            || !(0.1..=3.).contains(&self.covalent_scale)
            || self
                .covalent_scales
                .values()
                .any(|v| !(0.1..=3.).contains(v))
            || !(0.6..=2.).contains(&self.label_scale)
        {
            return Err("View size is out of range".into());
        }
        for key in self
            .element_colors
            .keys()
            .chain(self.element_scales.keys())
            .chain(self.element_styles.keys())
            .chain(&self.hidden_elements)
            .chain(&self.unbonded_elements)
            .chain(self.covalent_scales.keys())
        {
            if key != Element::UNKNOWN.symbol()
                && !Element::from_symbol(key).is_some_and(|e| e.symbol() == key)
            {
                return Err(format!("Unknown element in palette: {key}"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pose {
    rotation: [f32; 4],
    offset: [f32; 3],
    distance: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewPreset {
    version: u32,
    style: AtomStyle,
    labels: Labels,
    show_cell: bool,
    show_arrows: bool,
    charge_scheme: Option<String>,
    appearance: Appearance,
    camera: Option<Pose>,
}

impl ViewPreset {
    fn validate(&self) -> Result<(), String> {
        if self.version != VERSION {
            return Err(format!("Unsupported view version {}", self.version));
        }
        if let Some(p) = &self.camera {
            let norm = Quat::from_array(p.rotation).length();
            if !(0.99..=1.01).contains(&norm)
                || !(0.0001..=10000.).contains(&p.distance)
                || !p.offset.iter().all(|c| c.abs() < 10000.)
            {
                return Err("Invalid view camera".into());
            }
        }
        self.appearance.validate()
    }

    pub fn includes_camera(&self) -> bool {
        self.camera.is_some()
    }

    pub fn matches_appearance(&self, viewer: &Viewer) -> bool {
        let scheme = match viewer.coloring {
            Coloring::Element => None,
            Coloring::Charge(i) => viewer.charge_sets().get(i).map(|s| s.scheme.as_str()),
        };
        self.style == viewer.style
            && self.labels == viewer.labels
            && self.show_cell == viewer.show_cell
            && self.show_arrows == viewer.show_arrows
            && self.charge_scheme.as_deref() == scheme
            && self.appearance == viewer.appearance
    }

    pub fn from_toml(data: &str) -> Result<Self, String> {
        if data.len() > MAX_PRESET_BYTES {
            return Err("View file is too large".into());
        }
        let preset: Self = toml::from_str(data).map_err(|e| format!("Invalid view: {e}"))?;
        preset.validate()?;
        Ok(preset)
    }

    pub fn to_toml(&self) -> Result<String, String> {
        self.validate()?;
        toml::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

impl Viewer {
    pub fn appearance(&self) -> &Appearance {
        &self.appearance
    }

    pub fn set_appearance(&mut self, appearance: Appearance) {
        if self.appearance == appearance {
            return;
        }
        if let Err(message) = appearance.validate() {
            self.error = Some(message);
            return;
        }
        let old = &self.appearance;
        let limits_changed = old.covalent_scale != appearance.covalent_scale
            || old.covalent_scales != appearance.covalent_scales;
        let resized = old.atom_scale != appearance.atom_scale
            || old.element_styles != appearance.element_styles
            || old.hidden_elements != appearance.hidden_elements
            || old.element_scales != appearance.element_scales;
        if (resized || old.orthographic != appearance.orthographic)
            && self
                .fitted
                .as_ref()
                .is_some_and(|s| s.camera == self.camera)
        {
            self.fit_pending = true;
        }
        if resized
            || old.bond_scale != appearance.bond_scale
            || old.show_bonds != appearance.show_bonds
            || old.unbonded_elements != appearance.unbonded_elements
            || old.bond_color != appearance.bond_color
            || old.element_colors != appearance.element_colors
        {
            self.stale = Stale::Scene;
        }
        if old.surface != appearance.surface && !self.volume_fields().is_empty() {
            let mut options = self.volume_options();
            options.style = appearance.surface.unwrap_or_default();
            self.volume_display.configure(options);
        }
        self.camera.orthographic = appearance.orthographic;
        self.appearance = appearance;
        if limits_changed {
            self.rebond();
        }
    }

    pub fn background(&self) -> Option<[u8; 3]> {
        self.appearance
            .background
            .or_else(|| self.style.background())
    }

    pub fn element_color(&self, element: Element) -> [u8; 3] {
        self.appearance
            .element_colors
            .get(element.symbol())
            .copied()
            .unwrap_or_else(|| {
                if self.appearance.style_for(element, self.style) == AtomStyle::GaussView {
                    gaussview_color(element)
                } else {
                    element.color()
                }
            })
    }

    pub(super) fn bond_color(&self) -> Option<[u8; 4]> {
        self.appearance
            .bond_color
            .map(|[r, g, b]| [r, g, b, 255])
            .or_else(|| self.style.bond_color())
    }

    pub(super) fn displayed_radius(&self, element: Element, typed: bool) -> f32 {
        let style = self.appearance.style_for(element, self.style);
        let radius = if element == Element::UNKNOWN && typed {
            untyped_radius(style)
        } else if element == Element::UNKNOWN
            && !self
                .appearance
                .element_styles
                .contains_key(element.symbol())
        {
            style.atom_radius(element).min(UNKNOWN_RADIUS)
        } else {
            style.atom_radius(element)
        };
        radius * self.appearance.radius_factor(element)
    }

    pub(super) fn styled_atoms(
        &self,
        topology: &Topology,
        charges: Option<&[f32]>,
    ) -> (Vec<f32>, Vec<[u8; 4]>) {
        let typed = !topology.types.is_empty() && topology.types.len() == topology.elements.len();
        let radii = topology
            .elements
            .iter()
            .map(|&e| self.displayed_radius(e, typed))
            .collect();
        let scale = charges.map(|q| q.iter().fold(0.1_f32, |m, c| m.max(c.abs())));
        let colors = topology
            .elements
            .iter()
            .enumerate()
            .map(|(i, &e)| {
                let [r, g, b] =
                    if let Some((q, scale)) = charges.and_then(|qs| qs.get(i)).zip(scale) {
                        charge_color(*q, scale)
                    } else if e == Element::UNKNOWN
                        && typed
                        && !self.appearance.element_colors.contains_key(e.symbol())
                    {
                        TYPE_COLORS[topology.types[i] as usize % TYPE_COLORS.len()]
                    } else {
                        self.element_color(e)
                    };
                [r, g, b, 255]
            })
            .collect();
        (radii, colors)
    }

    pub(super) fn draws_bond(&self, elements: &[Element], bond: [u32; 2]) -> bool {
        let a = &self.appearance;
        a.show_bonds
            && bond.into_iter().all(|i| {
                let e = elements[i as usize];
                a.style_for(e, self.style) != AtomStyle::Spacefill
                    && !a.hidden_elements.contains(e.symbol())
                    && !a.unbonded_elements.contains(e.symbol())
            })
    }

    /// Keep connection table indices aligned with orders even if only a subset is drawn.
    pub(super) fn styled_bonds<'a>(
        &self,
        t: &'a Topology,
        positions: &[[f32; 3]],
    ) -> (Cow<'a, [[u32; 2]]>, Vec<f32>) {
        let a = &self.appearance;
        if !a.show_bonds
            || t.bonds.is_empty()
            || (self.style == AtomStyle::Spacefill && a.element_styles.is_empty())
        {
            return (Cow::Borrowed(&[]), Vec::new());
        }
        let filter = !a.element_styles.is_empty()
            || !a.hidden_elements.is_empty()
            || !a.unbonded_elements.is_empty();
        let by_order = self.style.shows_bond_orders()
            || a.element_styles.values().any(|s| s.shows_bond_orders());
        if !filter && !by_order {
            return (Cow::Borrowed(&t.bonds), Vec::new());
        }
        let orders = by_order.then(|| {
            t.bond_orders
                .as_deref()
                .map(Cow::Borrowed)
                .unwrap_or_else(|| Cow::Owned(bond_orders(&t.elements, positions, &t.bonds)))
        });
        let mut radii = Vec::new();
        let mut bonds = Vec::new();
        for (i, &bond) in t.bonds.iter().enumerate() {
            if filter {
                if !self.draws_bond(&t.elements, bond) {
                    continue;
                }
                bonds.push(bond);
            }
            if let Some(orders) = &orders {
                let gv = bond.into_iter().any(|j| {
                    a.style_for(t.elements[j as usize], self.style)
                        .shows_bond_orders()
                });
                let r = if gv {
                    AtomStyle::GaussView.bond_radius() * gaussview_thickness(orders[i])
                } else {
                    BOND_RADIUS
                };
                radii.push(r * a.bond_scale);
            }
        }
        let bonds = if filter {
            Cow::Owned(bonds)
        } else {
            Cow::Borrowed(t.bonds.as_slice())
        };
        (bonds, radii)
    }

    fn reference_frame(&self) -> (Vec3, f32) {
        if let Some(m) = &self.molecule
            && !m.positions.is_empty()
        {
            let center = center_of_mass(&m.positions, &m.topology);
            let radius = m
                .positions
                .iter()
                .map(|&xyz| center.distance(Vec3::from(xyz)))
                .fold(0.5, f32::max);
            return (center, radius);
        }
        if let [a, .., b] = self.surface_bounds.as_slice() {
            let (a, b) = (Vec3::from(*a), Vec3::from(*b));
            return ((a + b) * 0.5, (a.distance(b) * 0.5).max(0.5));
        }
        (Vec3::ZERO, 1.)
    }

    pub fn capture_view(&self, include_camera: bool) -> ViewPreset {
        ViewPreset {
            version: VERSION,
            style: self.style,
            labels: self.labels,
            show_cell: self.show_cell,
            show_arrows: self.show_arrows,
            charge_scheme: match self.coloring {
                Coloring::Element => None,
                Coloring::Charge(i) => self.charge_sets().get(i).map(|s| s.scheme.clone()),
            },
            appearance: self.appearance.clone(),
            camera: include_camera.then(|| {
                let (center, r) = self.reference_frame();
                Pose {
                    rotation: self.camera.rotation.to_array(),
                    offset: ((self.camera.target - center) / r).to_array(),
                    distance: self.camera.distance / r,
                }
            }),
        }
    }

    pub fn apply_view(&mut self, view: &ViewPreset) {
        self.set_style(view.style);
        self.set_appearance(view.appearance.clone());
        self.labels = view.labels;
        self.show_cell = view.show_cell;
        self.show_arrows = view.show_arrows;
        let scheme = view.charge_scheme.as_ref().and_then(|name| {
            self.charge_sets()
                .iter()
                .position(|set| &set.scheme == name)
        });
        self.set_coloring(scheme.map_or(Coloring::Element, Coloring::Charge));
        if let Some(p) = &view.camera {
            let (center, r) = self.reference_frame();
            self.camera.rotation = Quat::from_array(p.rotation).normalize();
            self.camera.target = center + Vec3::from(p.offset) * r;
            self.camera.distance = p.distance * r;
            self.fit_pending = false;
            self.fitted = None;
            self.stale = Stale::Scene;
        }
    }

    pub fn view_names(&self) -> Vec<String> {
        self.settings.view_presets.keys().cloned().collect()
    }

    pub fn default_view(&self) -> Option<&str> {
        self.settings.default_view.as_deref()
    }

    pub fn view_preset(&self, name: &str) -> Result<ViewPreset, String> {
        let data = self
            .settings
            .view_presets
            .get(name)
            .ok_or("View not found")?;
        ViewPreset::from_toml(data)
    }

    /// Keep a failed write from changing what appears in the list of saved presets.
    fn commit_views(&mut self, settings: Settings) -> Result<(), String> {
        if let Some(storage) = &self.storage {
            storage
                .save_settings(&settings)
                .map_err(|e| format!("Cannot save view: {e}"))?;
        }
        self.settings = settings;
        Ok(())
    }

    pub fn save_view(&mut self, name: &str, include_camera: bool) -> Result<(), String> {
        self.save_view_preset(name, &self.capture_view(include_camera))
    }

    pub fn save_view_preset(&mut self, name: &str, view: &ViewPreset) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("Use a view name of 1–64 characters".into());
        }
        let data = view.to_toml()?;
        let mut settings = self.settings.clone();
        settings.view_presets.insert(name.to_owned(), data);
        self.commit_views(settings)
    }

    pub fn delete_view(&mut self, name: &str) -> Result<(), String> {
        let mut settings = self.settings.clone();
        settings.view_presets.remove(name);
        if self.default_view() == Some(name) {
            settings.default_view = None;
        }
        self.commit_views(settings)
    }

    pub fn set_default_view(&mut self, name: Option<&str>) -> Result<(), String> {
        if let Some(name) = name {
            self.view_preset(name)?;
        }
        let mut settings = self.settings.clone();
        settings.default_view = name.map(str::to_owned);
        settings.default_builtin_view = None;
        self.commit_views(settings)
    }

    pub fn default_builtin_view(&self) -> Option<&str> {
        self.settings.default_builtin_view.as_deref()
    }

    pub fn set_default_builtin_view(&mut self, name: Option<&str>) -> Result<(), String> {
        if let Some(name) = name {
            builtin_view(name)?;
        }
        let mut settings = self.settings.clone();
        settings.default_builtin_view = name.map(str::to_owned);
        settings.default_view = None;
        self.commit_views(settings)
    }

    pub(super) fn restore_default_view(&mut self) {
        if let Some(name) = self.default_builtin_view() {
            match builtin_view(name) {
                Ok(view) => self.apply_view(&view),
                Err(message) => self.error = Some(message),
            }
            return;
        }
        if let Some(name) = self.default_view() {
            match self.view_preset(name) {
                Ok(mut view) => {
                    // Startup precedes loading the molecule. Fit that file normally.
                    view.camera = None;
                    self.apply_view(&view);
                }
                Err(message) => self.error = Some(message),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair(x: f32, radius: f32) -> Viewer {
        let mut v = Viewer::new();
        let data = format!("2\n\nC {} 0 0\nC {} 0 0\n", x - radius, x + radius);
        v.open("pair.xyz", Box::new(Cursor::new(data.into_bytes())));
        v.update_camera(1.0);
        v
    }

    #[test]
    fn style_only_leaves_manual_camera_untouched_and_pose_scales_to_the_new_structure() {
        let mut a = pair(1., 1.);
        a.camera.target += Vec3::Y;
        a.camera.rotate(0.9, 1.3);
        a.camera.zoom(1.4);
        a.set_style(AtomStyle::Sticks);
        let mut b = pair(9., 2.);
        b.camera.roll(0.2);
        let before = b.camera.clone();
        b.apply_view(&a.capture_view(false));
        b.update_camera(1.);
        assert_eq!(b.camera, before);
        assert_eq!(b.style(), AtomStyle::Sticks);
        let file = a.capture_view(true).to_toml().unwrap();
        b.apply_view(&ViewPreset::from_toml(&file).unwrap());
        b.update_camera(1.);
        assert!(b.camera.rotation.abs_diff_eq(a.camera.rotation, 0.00001));
        assert!(b.camera.target.abs_diff_eq(Vec3::new(9., 2., 0.), 0.0001));
        assert!((b.camera.distance - a.camera.distance * 2.).abs() < 1e-5);
    }

    #[test]
    fn startup_builtin_and_same_named_custom_view_are_independent() {
        let mut v = Viewer::new();
        let mut appearance = Appearance::default();
        appearance.element_colors.insert("Og".into(), [1, 2, 3]);
        appearance.element_scales.insert("Og".into(), 1.65);
        v.set_appearance(appearance);
        v.save_view("Print", false).unwrap();
        v.set_default_builtin_view(Some("Print")).unwrap();
        v.restore_default_view();
        assert!(builtin_view("Print").unwrap().matches_appearance(&v));
        assert!(v.default_view().is_none());
        v.set_default_view(Some("Print")).unwrap();
        v.restore_default_view();
        assert!(v.default_builtin_view().is_none());
        assert_eq!(v.element_color(Element(118)), [1, 2, 3]);
        assert_eq!(v.appearance().element_scales["Og"], 1.65);
    }

    #[cfg(feature = "view")]
    #[test]
    fn saved_views_survive_restart_and_deleting_the_default_is_persistent() {
        let dir = std::env::temp_dir().join(format!(
            "molviz-view-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let mut a = pair(1., 1.);
        a.use_storage(&dir);
        a.set_preference("energy_unit", "eV");
        a.set_style(AtomStyle::GaussView);
        a.labels = Labels::Both;
        a.appearance = Appearance {
            atom_scale: 1.5,
            bond_scale: 0.6,
            label_scale: 1.4,
            axes: true,
            orthographic: true,
            lighting: Lighting {
                direction: [0.2, -0.5],
                ambient: 0.6,
                gloss: 0.15,
            },
            show_bonds: false,
            background: Some([10, 14, 24]),
            bond_color: Some([0, 5, 85]),
            element_colors: BTreeMap::from([("C".into(), [33, 88, 111])]),
            element_scales: BTreeMap::from([("C".into(), 1.15)]),
            element_styles: BTreeMap::from([("X".into(), AtomStyle::Sticks)]),
            hidden_elements: BTreeSet::from(["H".into()]),
            unbonded_elements: BTreeSet::from(["O".into()]),
            covalent_scale: 0.9,
            covalent_scales: BTreeMap::from([("Fe".into(), 1.12)]),
            surface: Some(SurfaceStyle {
                opacity: 0.65,
                ..Default::default()
            }),
        };
        a.camera.rotate(-1., 1.);
        a.save_view(" Тёмный макет ", true).unwrap();
        a.set_default_view(Some("Тёмный макет")).unwrap();
        let mut b = Viewer::new();
        b.use_storage(&dir);
        assert_eq!(b.view_names(), ["Тёмный макет"]);
        assert_eq!(b.capture_view(false), a.capture_view(false));
        assert_eq!(b.camera.rotation, Quat::IDENTITY);
        assert!(b.camera.orthographic);
        assert_eq!(b.view_preset("Тёмный макет").unwrap(), a.capture_view(true));
        b.delete_view("Тёмный макет").unwrap();
        let mut c = Viewer::new();
        c.use_storage(&dir);
        assert_eq!(c.default_view(), None);
        assert!(c.view_names().is_empty());
        assert_eq!(c.preference("energy_unit"), Some("eV"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn malformed_views_are_rejected_before_application() {
        let mut v = pair(1., 1.);
        assert!(v.save_view(" ", false).is_err());
        let file = v.capture_view(true).to_toml().unwrap();
        let mut invalid_light = v.capture_view(true);
        invalid_light.appearance.lighting.direction = [1., 1.];
        for bad in [
            file.replace("version = 1", "version = 2"),
            file.replace("atom_scale = 1.0", "atom_scale = nan"),
            file.replace("bond_scale = 1.0", "bond_scale = -1"),
            file.replace("ambient = 0.28", "ambient = nan"),
            toml::to_string(&invalid_light).unwrap(),
            "junk".into(),
            " ".repeat(MAX_PRESET_BYTES + 1),
        ] {
            assert!(ViewPreset::from_toml(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn individual_model_visibility_and_limits_survive_view_export() {
        let mut v = Viewer::new();
        v.open(
            "x.xyz",
            Box::new(Cursor::new(
                b"4\n\nX 0 0 0\nC 0 0 1\nO 0 0 3.2\nH 0 0 4.2\n",
            )),
        );
        assert_eq!(v.num_bonds(), 1);
        let mut a = Appearance::default();
        a.element_colors.insert("X".into(), [1, 2, 3]);
        a.element_scales.insert("X".into(), 1.8);
        a.element_styles.insert("C".into(), AtomStyle::Spacefill);
        a.covalent_scales.insert("C".into(), 1.6);
        a.unbonded_elements.insert("H".into());
        v.set_appearance(a);
        assert_eq!(v.num_bonds(), 2);
        let data = v.capture_view(false).to_toml().unwrap();
        let preset = ViewPreset::from_toml(&data).unwrap();
        v.apply_view(&preset);
        let m = v.molecule.as_ref().unwrap();
        let (radii, colors) = v.styled_atoms(&m.topology, None);
        assert_eq!(radii[0], UNKNOWN_RADIUS * 1.8);
        assert_eq!(colors[0], [1, 2, 3, 255]);
        assert_eq!(radii[1], Element(6).vdw_radius());
        assert!(v.styled_bonds(&m.topology, &m.positions).0.is_empty());
        assert_eq!(v.export_structure().unwrap().bonds.len(), 2);
        let mut a = v.appearance.clone();
        a.clear_element_overrides();
        a.hidden_elements.insert("X".into());
        v.set_appearance(a);
        assert_eq!(v.num_bonds(), 1);
        assert_eq!(v.displayed_radius(Element::UNKNOWN, false), 0.);
        assert_eq!(pick_atom(&[[0.; 3]], &[0.], Vec3::Z, -Vec3::Z), None);
    }

    #[test]
    fn filtering_bonds_keeps_original_order_indices() {
        let mut t = Topology::new(
            vec![Element(1), Element(6), Element(7)],
            vec![[0, 1], [1, 2]],
        );
        t.bond_orders = Some(vec![
            molviz_core::BondOrder::Single,
            molviz_core::BondOrder::Triple,
        ]);
        let mut v = Viewer::new();
        v.set_style(AtomStyle::GaussView);
        v.appearance.unbonded_elements.insert("H".into());
        let (bonds, widths) = v.styled_bonds(&t, &[[0.; 3]; 3]);
        assert_eq!(&*bonds, &[[1, 2]]);
        assert_eq!(
            widths,
            [AtomStyle::GaussView.bond_radius()
                * gaussview_thickness(molviz_core::BondOrder::Triple)]
        );
    }

    #[test]
    fn view_changes_drawn_bonds_and_palette_without_mutating_topology_or_charge_colors() {
        let mut v = pair(0., 0.7);
        let t = v.molecule.as_ref().unwrap().topology.clone();
        let before = v.styled_atoms(&t, None);
        assert_eq!(v.styled_bonds(&t, &[[0.; 3]; 2]).0.len(), 1);
        let mut a = Appearance {
            atom_scale: 1.75,
            show_bonds: false,
            ..Default::default()
        };
        a.element_colors.insert("C".into(), [1, 2, 3]);
        a.element_scales.insert("C".into(), 0.75);
        v.set_appearance(a);
        let (radii, colors) = v.styled_atoms(&t, None);
        let (bonds, _) = v.styled_bonds(&t, &[[0.; 3]; 2]);
        assert_eq!(radii[0], before.0[0] * (1.75 * 0.75));
        assert_eq!(colors[0], [1, 2, 3, 255]);
        assert!(bonds.is_empty());
        assert_eq!(v.num_bonds(), 1);
        assert_ne!(v.styled_atoms(&t, Some(&[1., -1.])).1[0], colors[0]);
    }
}
