//! Icons are drawn at the widget's DPI and inherit its disabled/hover colour.
//! No font fallback, private-use code points or external resources.
use super::*;
use egui::{Shape, Stroke, StrokeKind};

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(all(feature = "view", feature = "editor")), allow(dead_code))]
pub(super) enum Icon {
    Down,
    Back,
    OpenViewer,
    Close,
    Collapse,
    Panel,
    File,
    Folder,
    Link,
    Save,
    Fit,
    Edit,
    View,
    Tools,
    Select,
    Build,
    Geometry,
    Molecule,
    Atom,
    Group,
    Branch,
    Guide,
    Rotate,
    Center,
    Organic,
    Metal,
    Table,
    Undo,
    Redo,
    Delete,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    Calculate,
    Energy,
    Orbitals,
    Vibrations,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    Optimize,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    Play,
    #[cfg(all(
        feature = "calculation",
        not(any(target_arch = "wasm32", target_os = "android"))
    ))]
    Stop,
    Reset,
    Previous,
    Next,
    Palette,
    Axes,
    Star,
    Source,
    Settings,
}

impl Icon {
    pub fn shape(self, size: f32) -> egui::Atom<'static> {
        egui::Atom::paint(Vec2::splat(size), move |ui, args| {
            self.paint(ui, args.rect, args.fallback_text_color);
        })
    }

    pub fn button(self, label: &str) -> egui::Button<'static> {
        if label.is_empty() {
            egui::Button::new(self.shape(18.)).min_size(Vec2::splat(28.))
        } else {
            egui::Button::new((self.shape(17.), label.to_owned())).gap(5.)
        }
        .corner_radius(7.)
    }

    pub fn tab(self, label: &str, active: bool) -> egui::Button<'static> {
        self.button(label)
            .selected(active)
            .frame_when_inactive(active)
    }

    pub fn menu(self, label: &str) -> egui::Button<'static> {
        egui::Button::new((self.shape(17.), label.to_owned(), Self::Down.shape(10.)))
            .corner_radius(7.)
            .gap(5.)
    }

    pub fn action(self, ui: &mut egui::Ui, tip: &str) -> egui::Response {
        ui.add(self.button(""))
            .accessible_name(tip)
            .on_hover_text(tip)
    }

    fn paint(self, ui: &egui::Ui, rect: Rect, ink: Color32) {
        use Icon::*;
        let painter = ui.painter();
        let k = rect.width() / 20.;
        let p = |x: f32, y: f32| rect.min + vec2(x, y) * k;
        let pen = Stroke::new((1.85 * k).clamp(1.3, 2.), ink);
        let accent = if ui.visuals().dark_mode {
            Color32::from_rgb(99, 211, 241)
        } else {
            Color32::from_rgb(0, 110, 161)
        };
        let path = |v: &[(f32, f32)]| {
            painter.add(Shape::line(v.iter().map(|&(x, y)| p(x, y)).collect(), pen));
        };
        let line = |x, y, u, v| {
            painter.line_segment([p(x, y), p(u, v)], pen);
        };
        let ring = |x, y, r| {
            painter.circle_stroke(p(x, y), r * k, pen);
        };
        let dot = |x, y, r, color| {
            painter.circle_filled(p(x, y), r * k, color);
        };
        let area = |x, y, w, h| Rect::from_min_size(p(x, y), vec2(w, h) * k);
        let outline = |x, y, w, h| {
            painter.rect_stroke(area(x, y, w, h), 2., pen, StrokeKind::Middle);
        };
        let arc = |x: f32, y: f32, r: f32, start: f32, range: f32| {
            painter.add(Shape::line(
                (0..=24)
                    .map(|i| {
                        let (s, c) = (start + range * i as f32 / 24.).to_radians().sin_cos();
                        p(x + r * c, y + r * s)
                    })
                    .collect(),
                pen,
            ));
        };
        match self {
            Settings => {
                ring(10., 10., 2.5);
                let teeth = (0..=32)
                    .map(|i| {
                        let angle = (i as f32 - 0.5) * std::f32::consts::TAU / 32.;
                        let radius = if i % 4 < 2 { 9. } else { 6.6 };
                        p(10. + radius * angle.cos(), 10. + radius * angle.sin())
                    })
                    .collect();
                painter.add(Shape::line(teeth, pen));
            }
            Down => path(&[(3., 7.), (10., 14.), (17., 7.)]),
            Back => {
                path(&[(9., 3.), (2., 10.), (9., 17.)]);
                line(2., 10., 18., 10.);
            }
            OpenViewer => {
                outline(2., 2.5, 16., 12.);
                line(10., 14.5, 10., 17.5);
                line(6., 17.5, 14., 17.5);
                line(6., 8.5, 13., 8.5);
                path(&[(10., 5.5), (13., 8.5), (10., 11.5)]);
            }
            Close => {
                line(4., 4., 16., 16.);
                line(4., 16., 16., 4.);
            }
            Collapse => {
                path(&[(10., 4.), (4., 10.), (10., 16.)]);
                path(&[(17., 4.), (11., 10.), (17., 16.)]);
            }
            Panel => {
                outline(1.5, 2.5, 17., 15.);
                line(7., 3., 7., 17.);
                line(3., 6., 5., 6.);
                line(3., 9., 5., 9.);
            }
            File | Source => {
                path(&[
                    (4., 1.5),
                    (11., 1.5),
                    (16., 6.5),
                    (16., 18.5),
                    (4., 18.5),
                    (4., 1.5),
                ]);
                path(&[(11., 2.), (11., 7.), (16., 7.)]);
                line(7., 11., 13., 11.);
                line(7., 14.5, 12., 14.5);
            }
            Folder => {
                path(&[
                    (2., 16.5),
                    (2., 3.5),
                    (8., 3.5),
                    (10., 6.),
                    (17., 6.),
                    (17., 9.),
                ]);
                path(&[(2., 16.5), (5., 9.), (19., 9.), (16., 16.5), (2., 16.5)]);
            }
            Link => {
                arc(6., 14., 4., 45., 180.);
                arc(14., 6., 4., 225., 180.);
                line(3.2, 11.2, 6.6, 7.8);
                line(8.8, 16.8, 12.2, 13.4);
                line(11.2, 3.2, 7.8, 6.6);
                line(16.8, 8.8, 13.4, 12.2);
                line(7., 13., 13., 7.);
            }
            Save => {
                path(&[
                    (2., 2.),
                    (14., 2.),
                    (18., 6.),
                    (18., 18.),
                    (2., 18.),
                    (2., 2.),
                ]);
                path(&[(6., 2.), (6., 7.), (13., 7.), (13., 2.)]);
                path(&[(6., 18.), (6., 11.), (14., 11.), (14., 18.)]);
            }
            Fit => {
                for (x, y, dx, dy) in [
                    (2., 2., 5., 5.),
                    (18., 2., -5., 5.),
                    (18., 18., -5., -5.),
                    (2., 18., 5., -5.),
                ] {
                    path(&[(x, y + dy), (x, y), (x + dx, y)]);
                }
                ring(10., 10., 3.);
            }
            Edit => {
                path(&[
                    (2., 18.),
                    (3., 13.),
                    (14., 2.),
                    (18., 6.),
                    (7., 17.),
                    (2., 18.),
                ]);
                line(11.5, 4.5, 15.5, 8.5);
                line(3., 13., 7., 17.);
            }
            View => {
                path(&[
                    (1., 10.),
                    (4., 6.),
                    (7., 4.5),
                    (10., 4.),
                    (13., 4.5),
                    (16., 6.),
                    (19., 10.),
                    (16., 14.),
                    (13., 15.5),
                    (10., 16.),
                    (7., 15.5),
                    (4., 14.),
                    (1., 10.),
                ]);
                ring(10., 10., 3.1);
                dot(10., 10., 1.3, accent);
            }
            Tools => {
                for (y, x) in [(4., 7.), (10., 14.), (16., 9.)] {
                    line(1., y, x - 2., y);
                    line(x + 2., y, 19., y);
                    ring(x, y, 2.);
                }
            }
            Select => path(&[
                (3., 2.),
                (17., 9.),
                (11., 10.5),
                (15., 16.5),
                (12., 18.),
                (8., 12.),
                (4., 16.),
                (3., 2.),
            ]),
            Build => {
                path(&[(10., 18.), (3., 14.), (3., 6.), (10., 2.), (14., 4.)]);
                line(10., 11., 19., 11.);
                line(14.5, 6.5, 14.5, 15.5);
            }
            Geometry => {
                path(&[(12., 2.), (2., 16.), (19., 16.)]);
                arc(2., 16., 9., -54., 54.);
                dot(12., 2., 1.7, accent);
                dot(2., 16., 1.7, accent);
                dot(18., 16., 1.7, accent);
            }
            Molecule | Group | Branch => {
                let nodes = if self == Branch {
                    [(3., 16.), (9., 10.), (16., 15.), (14., 3.)]
                } else {
                    [(3., 6.), (10., 12.), (17., 6.), (10., 17.)]
                };
                for i in [0, 2, 3] {
                    line(nodes[i].0, nodes[i].1, nodes[1].0, nodes[1].1);
                }
                for (i, (x, y)) in nodes.into_iter().enumerate() {
                    dot(
                        x,
                        y,
                        if i == 1 { 3.3 } else { 2.35 },
                        if i == 1 || self == Branch && i == 3 {
                            accent
                        } else {
                            ink
                        },
                    );
                }
            }
            Atom => {
                ring(10., 10., 7.);
                dot(10., 10., 3., accent);
            }
            Guide => {
                line(2., 18., 18., 2.);
                path(&[(9., 2.), (18., 2.), (18., 11.)]);
                dot(3., 17., 2., ink);
            }
            Rotate | Reset => {
                arc(10., 10., 7., -140., 305.);
                path(&[(4., 2.), (4., 7.), (9., 7.)]);
                if self == Rotate {
                    dot(10., 10., 1.7, accent);
                }
            }
            Center => {
                ring(10., 10., 6.2);
                line(10., 0., 10., 6.);
                line(10., 14., 10., 20.);
                line(0., 10., 6., 10.);
                line(14., 10., 20., 10.);
                dot(10., 10., 1.6, accent);
            }
            Organic | Metal => {
                path(&[
                    (10., 1.5),
                    (17.4, 5.75),
                    (17.4, 14.25),
                    (10., 18.5),
                    (2.6, 14.25),
                    (2.6, 5.75),
                    (10., 1.5),
                ]);
                if self == Organic {
                    ring(10., 10., 4.5);
                } else {
                    dot(10., 10., 3.5, Color32::from_rgb(216, 112, 44));
                    line(4., 6., 7., 8.);
                    line(13., 12., 16., 14.);
                }
            }
            Table => {
                for (row, start, end) in [
                    (0, 0, 1),
                    (0, 3, 4),
                    (1, 0, 2),
                    (1, 3, 4),
                    (2, 0, 4),
                    (3, 0, 4),
                ] {
                    for i in start..end {
                        painter.rect_filled(
                            area(1. + i as f32 * 4.8, 1. + row as f32 * 4.8, 3.5, 3.5),
                            0.7,
                            if i == 3 { accent } else { ink },
                        );
                    }
                }
            }
            Undo | Redo => {
                let x = |v| if self == Undo { v } else { 20. - v };
                path(&[(x(8.), 2.5), (x(2.5), 8.), (x(8.), 13.5)]);
                path(&[
                    (x(2.5), 8.),
                    (x(12.), 8.),
                    (x(15.), 9.),
                    (x(17.), 11.),
                    (x(17.5), 14.),
                    (x(17.), 17.),
                ]);
            }
            Delete => {
                line(2., 5., 18., 5.);
                line(7., 2., 13., 2.);
                path(&[(4., 5.), (5., 18.), (15., 18.), (16., 5.)]);
                line(8., 8., 8., 15.);
                line(12., 8., 12., 15.);
            }
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            Calculate => {
                line(6., 2., 14., 2.);
                path(&[
                    (8., 2.),
                    (8., 8.),
                    (2.5, 16.),
                    (3.5, 18.),
                    (16.5, 18.),
                    (17.5, 16.),
                    (12., 8.),
                    (12., 2.),
                ]);
                painter.add(Shape::convex_polygon(
                    vec![p(4.5, 16.5), p(7., 12.5), p(13., 12.5), p(15.5, 16.5)],
                    accent,
                    Stroke::NONE,
                ));
            }
            Energy => path(&[
                (11., 1.),
                (3., 11.),
                (9., 11.),
                (8., 19.),
                (17., 8.),
                (11., 8.),
                (11., 1.),
            ]),
            Orbitals => {
                for (x, y, color) in [
                    (5.5, 14.5, Color32::from_rgb(227, 108, 58)),
                    (14.5, 5.5, accent),
                ] {
                    dot(x, y, 4.5, color);
                    line(x, y, 10., 10.);
                }
            }
            Vibrations => path(&[
                (0., 10.),
                (4., 10.),
                (6., 4.),
                (9., 17.),
                (12., 2.),
                (15., 13.),
                (17., 10.),
                (20., 10.),
            ]),
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            Optimize => {
                path(&[
                    (1., 4.),
                    (5., 12.),
                    (8., 15.),
                    (10., 16.),
                    (12., 15.),
                    (15., 12.),
                    (19., 4.),
                ]);
                line(10., 1., 10., 11.);
                path(&[(6., 7.), (10., 11.), (14., 7.)]);
            }
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            Play => {
                painter.add(Shape::convex_polygon(
                    vec![p(4., 2.), p(17., 10.), p(4., 18.)],
                    ink,
                    Stroke::NONE,
                ));
            }
            #[cfg(all(
                feature = "calculation",
                not(any(target_arch = "wasm32", target_os = "android"))
            ))]
            Stop => {
                painter.rect_filled(area(3., 3., 14., 14.), 2., ink);
            }
            Previous | Next => {
                let (x, y) = if self == Previous {
                    (13., 6.)
                } else {
                    (7., 14.)
                };
                path(&[(x, 3.), (y, 10.), (x, 17.)]);
            }
            Palette => {
                ring(10., 10., 8.);
                dot(6., 9., 1.6, accent);
                dot(11., 6., 1.6, ink);
                dot(14., 11., 1.6, ink);
                dot(9., 14., 1.6, accent);
            }
            Star => {
                let points: Vec<_> = (0..10)
                    .map(|i| {
                        let (s, c) = (i as f32 * 36.).to_radians().sin_cos();
                        let r = if i % 2 == 0 { 9. } else { 4.4 };
                        p(10. + r * s, 10. - r * c)
                    })
                    .collect();
                painter.add(Shape::closed_line(points, pen));
            }
            Axes => {
                for (x, y, c) in [
                    (10., 2., [38, 159, 107]),
                    (18., 15., [223, 81, 73]),
                    (2., 15., [62, 133, 236]),
                ] {
                    line(10., 10., x, y);
                    dot(x, y, 2., Color32::from_rgb(c[0], c[1], c[2]));
                }
            }
        }
    }
}

#[cfg(feature = "editor")]
pub(super) fn drop_button(label: &str) -> egui::Button<'static> {
    egui::Button::new((label.to_owned(), Icon::Down.shape(10.)))
        .gap(4.)
        .corner_radius(6.)
}
