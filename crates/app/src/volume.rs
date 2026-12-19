use std::{borrow::Cow, collections::HashMap, sync::Arc};
use glam::{Mat3, Vec3};
use molviz_core::{Grid, VolumeSource};
use molviz_render::SurfaceVertex;
use crate::{MapStyle, SurfaceValues, surface};

pub(crate) struct Fields {
    sources: Vec<Box<dyn VolumeSource>>,
    lookup: Vec<(usize, usize)>,
    pub labels: Vec<String>,
}
impl Fields {
    pub fn new(name: &str, source: Box<dyn VolumeSource>) -> Self {
        let mut set = Self {
            sources: vec![],
            lookup: vec![],
            labels: vec![],
        };
        set.add(name, source);
        set
    }
    pub fn add(&mut self, name: &str, source: Box<dyn VolumeSource>) -> usize {
        let first = self.labels.len();
        for (channel, label) in source.labels().iter().enumerate() {
            self.lookup.push((self.sources.len(), channel));
            self.labels.push(if source.is_cube() {
                format!("{name} · {label}")
            } else {
                label.clone()
            });
        }
        self.sources.push(source);
        first
    }
    pub fn base(&self) -> &dyn VolumeSource {
        self.sources[0].as_ref()
    }
    fn grid(&self, index: usize) -> Result<Cow<'_, Grid>, String> {
        let &(source, channel) = self.lookup.get(index).ok_or("Unknown field")?;
        self.sources[source].grid(channel)
    }
    pub fn is_cube(&self, index: usize) -> bool {
        self.lookup
            .get(index)
            .is_some_and(|&(source, _)| self.sources[source].is_cube())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurfaceStyle {
    pub positive: [u8; 3],
    pub negative: [u8; 3],
    pub opacity: f32,
}
impl Default for SurfaceStyle {
    fn default() -> Self {
        Self {
            positive: [64, 166, 235],
            negative: [240, 107, 59],
            opacity: 1.,
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
pub struct VolumeOptions {
    pub field: usize,
    pub level: f32,
    pub visible: bool,
    pub style: SurfaceStyle,
    pub map: Option<usize>,
    pub map_style: MapStyle,
}
impl Default for VolumeOptions {
    fn default() -> Self {
        Self {
            field: 0,
            level: 0.03,
            visible: true,
            style: SurfaceStyle::default(),
            map: None,
            map_style: MapStyle::default(),
        }
    }
}
struct Held {
    field: usize,
    pub label: String,
    mesh: Arc<Vec<SurfaceVertex>>,
}
pub(crate) struct Display {
    pub options: VolumeOptions,
    grid: Option<Grid>,
    pub range: Option<[f32; 2]>,
    pub mapped_values: Option<SurfaceValues>,
    pub outside: usize,
    pub dirty: bool,
    geometry_dirty: bool,
    samples_dirty: bool,
    color_dirty: bool,
    samples: Vec<Option<f32>>,
    active: Arc<Vec<SurfaceVertex>>,
    held: Vec<Held>,
    previous: HashMap<usize, VolumeOptions>,
}
impl Default for Display {
    fn default() -> Self {
        Self {
            options: Default::default(),
            grid: None,
            range: None,
            mapped_values: None,
            outside: 0,
            dirty: true,
            geometry_dirty: true,
            samples_dirty: true,
            color_dirty: true,
            samples: vec![],
            active: Default::default(),
            held: vec![],
            previous: HashMap::new(),
        }
    }
}
impl Display {
    pub fn reset(&mut self, fields: Option<&Fields>) {
        *self = Self::default();
        if let Some(fields) = fields {
            self.options.field = fields.base().default_field();
            self.options.level = fields.base().default_level();
        }
    }
    pub fn configure(&mut self, mut options: VolumeOptions) {
        let old = self.options;
        if options == old {
            return;
        }
        if old.field != options.field {
            self.previous.insert(old.field, old);
            if let Some(saved) = self.previous.get(&options.field) {
                options = *saved;
            } else if options.map == Some(options.field) {
                options.map = None;
                options.map_style.custom = None;
            }
            self.grid = None;
            self.range = None;
        } else if old.map != options.map {
            options.map_style.custom = None;
        }
        self.geometry_dirty |= old.field != options.field || old.level != options.level;
        self.samples_dirty |= self.geometry_dirty || old.map != options.map;
        self.color_dirty |=
            self.samples_dirty || old.style != options.style || old.map_style != options.map_style;
        self.options = options;
        self.dirty = true;
    }
    pub fn held_labels(&self) -> impl Iterator<Item = &str> {
        self.held.iter().map(|h| h.label.as_str())
    }
    pub fn hold(&mut self, name: &str) {
        if self.dirty || self.active.is_empty() || !self.options.visible {
            return;
        }
        self.held.retain(|h| h.field != self.options.field);
        self.held.push(Held {
            field: self.options.field,
            label: format!("{}  ({:.4e})", name, self.options.level),
            mesh: self.active.clone(),
        });
        self.dirty = true;
    }
    pub fn remove(&mut self, i: usize) {
        if i < self.held.len() {
            self.held.remove(i);
            self.dirty = true;
        }
    }
    pub fn can_hold(&self) -> bool {
        !self.dirty && self.options.visible && !self.active.is_empty()
    }

    pub fn update(&mut self, fields: &Fields) -> Result<(), String> {
        let options = self.options;
        if self.geometry_dirty {
            self.active = Default::default();
            let grid = match &self.grid {
                Some(g) => Cow::Borrowed(g),
                None => fields.grid(options.field)?,
            };
            if self.range.is_none() {
                self.range = range(grid.values.iter().copied());
            }
            let mesh = surface::mesh(&grid, options.level)?;
            if let Cow::Owned(grid) = grid {
                self.grid = Some(grid);
            }
            self.active = Arc::new(mesh);
            self.geometry_dirty = false;
        }
        if self.samples_dirty {
            self.samples.clear();
            self.outside = 0;
            self.mapped_values = None;
            if let Some(index) = options.map {
                let grid = fields.grid(index)?;
                let sampler = Sampler::new(&grid)?;
                self.samples = self.active.iter().map(|v| sampler.at(v.position)).collect();
                self.mapped_values =
                    SurfaceValues::from_samples(self.samples.iter().flatten().copied());
                self.outside = self.samples.iter().filter(|s| s.is_none()).count();
            }
            self.samples_dirty = false;
        }
        if !self.color_dirty {
            return Ok(());
        }
        let scale = self
            .mapped_values
            .map(|values| options.map_style.scale(values));
        for (i, v) in Arc::make_mut(&mut self.active).iter_mut().enumerate() {
            let rgb = if options.map.is_some() {
                match (&scale, self.samples[i]) {
                    (Some(scale), Some(value)) => scale.color(value),
                    _ => [128; 3],
                }
            } else if v.sign > 0. {
                options.style.positive
            } else {
                options.style.negative
            };
            v.color = [
                rgb[0],
                rgb[1],
                rgb[2],
                (options.style.opacity.clamp(0., 1.) * 255.).round() as u8,
            ];
        }
        self.color_dirty = false;
        Ok(())
    }
    pub fn vertices(
        &self,
        show_active: bool,
        max_vertices: usize,
    ) -> Result<Cow<'_, [SurfaceVertex]>, String> {
        let active = (show_active && self.options.visible).then_some(self.active.as_slice());
        let mut layers = self
            .held
            .iter()
            .filter(|h| h.field != self.options.field)
            .map(|h| h.mesh.as_slice())
            .chain(active)
            .filter(|v| v.first().is_some_and(|p| p.color[3] > 0));
        let first = layers.next().unwrap_or_default();
        let count = layers
            .clone()
            .fold(first.len(), |n, v| n.saturating_add(v.len()));
        if count > max_vertices {
            return Err("Surfaces exceed the GPU buffer limit. Release a held surface or change the isovalue.".into());
        }
        if count == first.len() {
            return Ok(Cow::Borrowed(first));
        }
        let mut vertices = Vec::with_capacity(count);
        vertices.extend_from_slice(first);
        for layer in layers {
            vertices.extend_from_slice(layer);
        }
        Ok(Cow::Owned(vertices))
    }
}
fn range(iter: impl Iterator<Item = f32>) -> Option<[f32; 2]> {
    iter.filter(|v| v.is_finite()).fold(None, |range, v| {
        Some(range.map_or([v, v], |[a, b]: [f32; 2]| [a.min(v), b.max(v)]))
    })
}
/// Interpolate in the map's lattice, including non-orthogonal and reversed axes.
struct Sampler<'a> {
    grid: &'a Grid,
    inverse: Mat3,
}
impl<'a> Sampler<'a> {
    fn new(grid: &'a Grid) -> Result<Self, String> {
        let axes = Mat3::from_cols_array_2d(&grid.axes);
        if axes.determinant().abs() < 1e-15 {
            return Err("The color grid has singular axes".into());
        }
        Ok(Self {
            grid,
            inverse: axes.inverse(),
        })
    }
    fn at(&self, position: [f32; 3]) -> Option<f32> {
        let g = self.grid;
        let p = self.inverse * (Vec3::from(position) - Vec3::from(g.origin));
        let mut base = [0; 3];
        let mut next = [0; 3];
        let mut frac = [0.; 3];
        for d in 0..3 {
            let end = g.size[d].checked_sub(1)?;
            if !p[d].is_finite() || p[d] < -1e-4 || p[d] > end as f32 + 1e-4 {
                return None;
            }
            let v = p[d].clamp(0., end as f32);
            base[d] = v.floor() as usize;
            next[d] = (base[d] + 1).min(end);
            frac[d] = v - base[d] as f32;
        }
        let mut value = 0.;
        for corner in 0..8 {
            let mut weight = 1.;
            let mut index = 0;
            for d in 0..3 {
                index *= g.size[d];
                if corner & (1 << d) == 0 {
                    index += base[d];
                    weight *= 1. - frac[d];
                } else {
                    index += next[d];
                    weight *= frac[d];
                }
            }
            value += weight * g.values[index];
        }
        value.is_finite().then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linear_field_is_sampled_in_world_space() {
        let mut grid = Grid {
            origin: [0.4, -1.5, 5.],
            axes: [[0., 1., 0.], [-2., 0.1, 0.], [0., 0.3, -1.5]],
            size: [3, 4, 2],
            values: vec![],
        };
        let f = |p: [f32; 3]| 2. * p[0] + 0.5 * p[1] - 0.3 * p[2];
        for i in 0..3 {
            for j in 0..4 {
                for k in 0..2 {
                    grid.values.push(f(grid.point([i, j, k])));
                }
            }
        }
        let sample = Sampler::new(&grid).unwrap();
        let p = Vec3::from(grid.origin)
            + Mat3::from_cols_array_2d(&grid.axes) * Vec3::new(0.4, 1.6, 0.7);
        assert!((sample.at(p.to_array()).unwrap() - f(p.to_array())).abs() < 2e-6);
        assert!(sample.at([100., 0., 0.]).is_none());
        assert_eq!(
            sample.at(grid.point([2, 3, 1])).unwrap(),
            f(grid.point([2, 3, 1]))
        );
    }
    #[cfg(feature = "orbitals")]
    #[test]
    fn held_snapshot_keeps_its_color_and_is_not_drawn_twice() {
        let data = "grid\nfields\n1 0 0 0 2\n-2 1 0 0\n-2 0 1 0\n-2 0 0 1\n1 1 0 0 0\n-1 0 -1 0 -1 1 -1 1 1 0 1 0 1 1 1 1";
        let r = molviz_io::open(Box::new(std::io::Cursor::new(data.as_bytes().to_vec()))).unwrap();
        let fields = Fields::new("both", r.volume.unwrap());
        let mut d = Display::default();
        d.options.level = 0.5;
        d.options.map = Some(1);
        d.update(&fields).unwrap();
        d.dirty = false;
        let mut styled = d.options;
        styled.map_style.custom = Some([0., 0.5, 1.]);
        styled.map_style.high = [40, 200, 30];
        d.configure(styled);
        assert!(!d.geometry_dirty && !d.samples_dirty);
        d.update(&fields).unwrap();
        let scale = styled.map_style.scale(d.mapped_values.unwrap());
        assert!(
            d.active
                .iter()
                .zip(&d.samples)
                .all(|(vertex, value)| vertex.color[..3] == scale.color(value.unwrap()))
        );
        assert!(d.active.iter().any(|v| v.color[..3] == [40, 200, 30]));
        d.dirty = false;
        let first = d.vertices(true, usize::MAX).unwrap().into_owned();
        assert!(!first.is_empty());
        assert_eq!(d.mapped_values.unwrap().limits, [0., 1.]);
        d.hold("A");
        assert_eq!(d.vertices(true, usize::MAX).unwrap().len(), first.len());
        let mut options = d.options;
        options.field = 1;
        options.style.opacity = 0.4;
        d.configure(options);
        d.update(&fields).unwrap();
        assert!(d.vertices(true, first.len()).is_err());
        let both = d.vertices(true, usize::MAX).unwrap();
        assert!(both.len() > first.len());
        assert!(both[first.len()..].iter().all(|v| v.color[3] == 102));
        assert!(both.iter().zip(first).all(|(a, b)| a.color == b.color));
        options.field = 0;
        d.configure(options);
        assert_eq!(d.options.style.opacity, 1.);
        assert_eq!(d.options.map, Some(1));
        d.remove(0);
        assert!(d.held.is_empty());
    }
}
