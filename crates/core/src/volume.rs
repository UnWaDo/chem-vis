use std::borrow::Cow;

/// Grid axes and origin are in angstroms. The last index varies fastest.
#[derive(Clone, Debug)]
pub struct Grid {
    pub origin: [f32; 3],
    pub axes: [[f32; 3]; 3],
    pub size: [usize; 3],
    pub values: Vec<f32>,
}
impl Grid {
    pub fn point(&self, index: [usize; 3]) -> [f32; 3] {
        std::array::from_fn(|i| {
            self.origin[i]
                + (0..3)
                    .map(|j| self.axes[j][i] * index[j] as f32)
                    .sum::<f32>()
        })
    }
}
pub trait VolumeSource: Send {
    fn is_cube(&self) -> bool {
        false
    }
    fn labels(&self) -> &[String];
    fn default_field(&self) -> usize {
        0
    }
    fn default_level(&self) -> f32 {
        0.03
    }
    fn grid(&self, field: usize) -> Result<Cow<'_, Grid>, String>;
}
