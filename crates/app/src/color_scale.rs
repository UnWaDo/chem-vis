//! Transfer functions for a scalar field sampled on an isosurface.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum AutoFit {
    #[default]
    Even,
    Log,
}

#[derive(Clone, Copy, PartialEq)]
pub struct MapStyle {
    pub auto_fit: AutoFit,
    pub custom: Option<[f64; 3]>,
    pub low: [u8; 3],
    pub middle: Option<[u8; 3]>,
    pub high: [u8; 3],
}
impl Default for MapStyle {
    fn default() -> Self {
        Self {
            auto_fit: AutoFit::Even,
            custom: None,
            low: [59, 76, 192],
            middle: None,
            high: [180, 4, 38],
        }
    }
}
impl MapStyle {
    pub fn middle_color(&self) -> [u8; 3] {
        self.middle.unwrap_or(match self.auto_fit {
            AutoFit::Even => [221; 3],
            AutoFit::Log => [255; 3],
        })
    }
    pub fn scale(&self, values: SurfaceValues) -> ColorScale {
        let [min, max] = values.limits.map(f64::from);
        let (axis, stops) = if let Some(stops) = self
            .custom
            .filter(|s| s.iter().all(|v| v.is_finite()) && s[0] < s[1] && s[1] < s[2])
        {
            (Axis::Linear, stops)
        } else if self.auto_fit == AutoFit::Even {
            (Axis::Linear, [min.min(0.), 0., max.max(0.)])
        } else if min == max {
            (Axis::Linear, [min; 3])
        } else if min > 0. || max < 0. {
            let middle = (min * max).sqrt().copysign(min);
            (Axis::Log, [min, middle, max])
        } else {
            // Keep zero finite. Only the portion nearest zero is approximately linear.
            let width = f64::from(values.smallest_nonzero);
            let middle = if min < 0. && max > 0. {
                0.
            } else {
                let end = if min == 0. { max } else { min };
                (0.5 * (end.abs() / width).ln_1p()).exp_m1().copysign(end) * width
            };
            (Axis::SignedLog(width), [min, middle, max])
        };
        ColorScale {
            stops,
            coordinates: stops.map(|v| axis.coordinate(v)),
            axis,
            colors: [self.low, self.middle_color(), self.high],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SurfaceValues {
    pub limits: [f32; 2],
    smallest_nonzero: f32,
}
impl SurfaceValues {
    pub(crate) fn from_samples(values: impl Iterator<Item = f32>) -> Option<Self> {
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut smallest_nonzero = f32::INFINITY;
        for v in values.filter(|v| v.is_finite()) {
            min = min.min(v);
            max = max.max(v);
            if v != 0. {
                smallest_nonzero = smallest_nonzero.min(v.abs());
            }
        }
        (min <= max).then_some(Self {
            limits: [min, max],
            smallest_nonzero,
        })
    }
}

#[derive(Clone, Copy)]
enum Axis {
    Linear,
    Log,
    SignedLog(f64),
}
impl Axis {
    fn coordinate(self, value: f64) -> f64 {
        match self {
            Self::Linear => value,
            Self::Log if value > 0. => value.ln(),
            Self::Log => -(-value).ln(),
            Self::SignedLog(width) => (value.abs() / width).ln_1p().copysign(value),
        }
    }
}

pub struct ColorScale {
    pub stops: [f64; 3],
    coordinates: [f64; 3],
    axis: Axis,
    colors: [[u8; 3]; 3],
}
impl ColorScale {
    pub fn color(&self, value: f32) -> [u8; 3] {
        let value = f64::from(value).clamp(self.stops[0], self.stops[2]);
        self.color_at_coordinate(self.axis.coordinate(value))
    }
    pub fn legend_color(&self, fraction: f64) -> [u8; 3] {
        let [lo, _, hi] = self.coordinates;
        self.color_at_coordinate(lo + (hi - lo) * fraction)
    }
    pub fn middle_fraction(&self) -> f64 {
        let [lo, mid, hi] = self.coordinates;
        if hi == lo {
            0.5
        } else {
            (mid - lo) / (hi - lo)
        }
    }
    fn color_at_coordinate(&self, x: f64) -> [u8; 3] {
        let [lo, mid, hi] = self.coordinates;
        if x == mid {
            return self.colors[1];
        }
        let (end, weight) = if x < mid {
            (0, (mid - x) / (mid - lo))
        } else {
            (2, (x - mid) / (hi - mid))
        };
        std::array::from_fn(|i| {
            let middle = f64::from(self.colors[1][i]);
            (middle + (f64::from(self.colors[end][i]) - middle) * weight.clamp(0., 1.)).round()
                as u8
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(samples: &[f32]) -> SurfaceValues {
        SurfaceValues::from_samples(samples.iter().copied()).unwrap()
    }

    #[test]
    fn even_fit_preserves_the_zero_anchored_palette() {
        let style = MapStyle::default();
        let scale = style.scale(values(&[-1., 4.]));
        assert_eq!(scale.stops, [-1., 0., 4.]);
        assert_eq!(scale.color(-1.), [59, 76, 192]);
        assert_eq!(scale.color(0.), [221; 3]);
        assert_eq!(scale.color(4.), [180, 4, 38]);
        assert_eq!(scale.legend_color(0.2), scale.color(0.));
        assert_eq!(style.scale(values(&[1., 5.])).stops, [0., 0., 5.]);
    }

    #[test]
    fn log_fit_interpolates_colors_by_decade_for_either_sign() {
        let style = MapStyle {
            auto_fit: AutoFit::Log,
            ..MapStyle::default()
        };
        for sign in [-1., 1.] {
            let scale = style.scale(values(&[sign * 0.001, sign * 0.1]));
            let ascending = sign > 0.;
            assert_eq!(scale.color(scale.stops[0] as f32), style.low);
            assert_eq!(scale.color(scale.stops[2] as f32), style.high);
            assert!((scale.stops[1] - f64::from(sign) * 0.01).abs() < 1e-8);
            assert_eq!(scale.color(sign * 0.01), [255; 3]);
            let expected = if ascending {
                [157, 166, 224]
            } else {
                [218, 130, 147]
            };
            let halfway = sign * 10_f32.powf(-2.5);
            for (a, b) in scale.color(halfway).into_iter().zip(expected) {
                assert!(a.abs_diff(b) <= 1);
            }
            // Cube samples are f32. A rounded half-decade can fall on either side
            // of a half-integer RGB component when quantized to eight bits.
            let legend = scale.legend_color(if ascending { 0.25 } else { 0.75 });
            for (a, b) in scale.color(halfway).into_iter().zip(legend) {
                assert!(a.abs_diff(b) <= 1);
            }
        }
    }
    #[test]
    fn log_fit_handles_zero_and_constant_fields() {
        let style = MapStyle {
            auto_fit: AutoFit::Log,
            ..MapStyle::default()
        };
        for data in [
            &[-0.1, 0., 0.001, 1.][..],
            &[0., 0.001, 0.1],
            &[-0.1, -0.001, 0.],
        ] {
            let scale = style.scale(values(data));
            assert_eq!(scale.color(data[0]), style.low);
            assert_eq!(scale.color(*data.last().unwrap()), style.high);
            assert_eq!(scale.color(scale.stops[1] as f32), [255; 3]);
            assert_eq!(scale.legend_color(scale.middle_fraction()), [255; 3]);
        }
        assert_eq!(style.scale(values(&[-1., 1.])).stops[1], 0.);
        for v in [0., 1e-30, -1e30] {
            let scale = style.scale(values(&[v]));
            assert_eq!(scale.color(v), [255; 3]);
            assert_eq!(scale.legend_color(1.), [255; 3]);
        }
    }
    #[test]
    fn custom_scale_clamps_and_interpolates_across_a_nonzero_middle() {
        let style = MapStyle {
            custom: Some([2., 4., 10.]),
            low: [0, 10, 20],
            middle: Some([100, 110, 120]),
            high: [200, 210, 220],
            ..MapStyle::default()
        };
        let scale = style.scale(values(&[-100., 200.]));
        assert_eq!(scale.color(-12.), style.low);
        assert_eq!(scale.color(3.), [50, 60, 70]);
        assert_eq!(scale.color(4.), [100, 110, 120]);
        assert_eq!(scale.color(7.), [150, 160, 170]);
        assert_eq!(scale.color(11.), style.high);
        assert_eq!(scale.legend_color(0.25), style.middle.unwrap());
    }
}
