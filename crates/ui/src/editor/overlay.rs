use super::*;

impl EditorPane {
    pub fn highlight(&self, ui: &egui::Ui, rect: Rect) {
        if self.confirm_close || rect.width().min(rect.height()) < 20. {
            return;
        }
        let painter = ui.painter_at(rect);
        let accent = if ui.visuals().dark_mode {
            Color32::from_rgb(50, 201, 252)
        } else {
            Color32::from_rgb(0, 130, 196)
        };
        let camera = &self.model.camera;
        let screen = |p| screen_point_unclipped(camera, p, rect);
        let radius = |i| {
            let center = self.model.position(i);
            let edge = center + camera.rotation.inverse() * Vec3::X * self.model.atom_radius(i);
            screen(center)
                .zip(screen(edge))
                .map_or(8., |(p, q)| p.distance(q).max(5.))
                + 3.
        };
        let (hovered, point) = self.hover.map_or((None, None), |p| self.hit(rect, p));
        let guiding = !matches!(self.guide_input, GuideInput::Closed);
        let can_grab = self.tool.movable()
            || self.tool == Tool::Molecule
            || self.tool == Tool::Geometry
                && self.model.selection().len() >= 2
                && self.model.selected() == hovered
                && self.constraint.is_none();
        if let Some(cursor) = self.hover {
            ui.ctx().set_cursor_icon(
                if !guiding && can_grab && (hovered.is_some() || self.over_handle(rect, cursor)) {
                    egui::CursorIcon::Grab
                } else if guiding || self.tool.tab() == Tab::Build {
                    egui::CursorIcon::Crosshair
                } else if hovered.is_some() {
                    egui::CursorIcon::PointingHand
                } else {
                    egui::CursorIcon::Default
                },
            );
            if hovered.is_none()
                && let Some([a, b]) = self.bond_at(rect, cursor)
                && let (Some(p), Some(q)) = (
                    screen(self.model.position(a)),
                    screen(self.model.position(b)),
                )
            {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                direction_arrow(&painter, p, q, accent);
                painter.circle_stroke(q, radius(b), (1.7, accent));
            }
        }
        if let Some(i) = hovered
            && let Some(p) = screen(self.model.position(i))
            && (self.tool != Tool::Molecule || guiding)
        {
            painter.circle_stroke(p, radius(i), (1.7, accent.gamma_multiply(0.75)));
        }
        if let GuideInput::Second(origin) = self.guide_input
            && let Some(p) = screen(origin)
        {
            painter.circle_filled(p, 5., accent);
            if let Some(q) = hovered
                .and_then(|i| screen(self.model.position(i)))
                .or(self.hover)
            {
                direction_arrow(&painter, p, q, accent);
            }
        }
        if let GuideInput::PlaneSecond(a) | GuideInput::PlaneThird(a, _) = self.guide_input
            && let Some(p) = screen(a)
        {
            painter.circle_filled(p, 5., accent);
            let candidate = hovered.map(|i| self.model.position(i));
            let cursor = candidate.and_then(screen).or(self.hover);
            if let GuideInput::PlaneThird(_, b) = self.guide_input
                && let Some(q) = screen(b)
            {
                painter.circle_filled(q, 5., accent);
                painter.line_segment([p, q], (2., accent));
                if let Some(r) = cursor {
                    painter.add(egui::Shape::convex_polygon(
                        vec![p, q, r],
                        accent.gamma_multiply(0.13),
                        (1.5, accent),
                    ));
                    if let Some(c) = candidate
                        && let Some(normal) = Self::plane_normal(a, b, c)
                        && let Some(center) = screen((a + b + c) / 3.)
                    {
                        axis_line(&painter, rect, center, camera.rotation * normal, accent);
                    }
                }
            } else if let Some(q) = cursor {
                painter.line_segment([p, q], (1.5, accent));
            }
        }
        if guiding {
            return;
        }
        if self.tool == Tool::Molecule {
            if !self.model.is_empty()
                && let Some(p) = screen(self.center)
            {
                let axis = if self.rotating {
                    self.rotation_axis
                } else {
                    self.effective_axis(ui)
                };
                if let Some(direction) = axis.direction(self.guide) {
                    axis_line(&painter, rect, p, camera.rotation * direction, accent);
                }
                painter.circle_filled(p, 9., Color32::from_black_alpha(115));
                painter.circle_stroke(p, 9., (1.5, accent));
                painter.line_segment([p - vec2(5., 0.), p + vec2(5., 0.)], (1.6, Color32::WHITE));
                painter.line_segment([p - vec2(0., 5.), p + vec2(0., 5.)], (1.6, Color32::WHITE));
                if self.rotating {
                    draw_rotation(
                        &painter,
                        p,
                        self.rotation,
                        camera.rotation
                            * self.rotation_axis.direction(self.guide).unwrap_or(Vec3::Z),
                        accent,
                    );
                }
            }
            return;
        }
        if matches!(self.tool, Tool::Insert(_) | Tool::Library) {
            let outline = point.and_then(|point| match self.tool {
                Tool::Insert(f) => self.model.fragment_preview(f, point, hovered),
                Tool::Library => self.placing.as_ref().and_then(|entry| {
                    self.model
                        .saved_fragment_preview(&entry.fragment, point, hovered, entry.anchor)
                }),
                _ => None,
            });
            if let Some(outline) = outline {
                for [a, b] in outline.bonds() {
                    if let (Some(a), Some(b)) = (screen(a), screen(b)) {
                        painter.line_segment([a, b], (2.5, accent.gamma_multiply(0.7)));
                    }
                }
                for &(element, c) in outline.atoms() {
                    if let Some(p) = screen(c) {
                        let [r, g, b] = element.color();
                        let radius = if element == Element(1) { 4. } else { 6. };
                        painter.circle(
                            p,
                            radius,
                            Color32::from_rgba_unmultiplied(r, g, b, 175),
                            (1.5, accent),
                        );
                    }
                }
            }
            return;
        }
        if self.tool.movable()
            && let Some(axis) = self.effective_axis(ui).direction(self.guide)
        {
            let anchor = match self.drag {
                Some(Drag::Move { atom, .. }) => atom,
                _ => hovered.or_else(|| self.model.selected()),
            };
            if let Some(i) = anchor
                && let Some(p) = screen(self.model.position(i))
            {
                axis_line(&painter, rect, p, camera.rotation * axis, accent);
            }
        }
        let selected = self.model.selection();
        let geometry = self.tool == Tool::Geometry;
        if geometry {
            for pair in selected.windows(2) {
                if let (Some(a), Some(b)) = (
                    screen(self.model.position(pair[0])),
                    screen(self.model.position(pair[1])),
                ) {
                    painter.line_segment([a, b], (2., accent));
                }
            }
            if let [a, b, c] = *selected {
                let p = self.model.position(b);
                let u = self.model.position(a) - p;
                let v = self.model.position(c) - p;
                if let Some(axis) = u.cross(v).try_normalize() {
                    let arm = u.normalize() * u.length().min(v.length()) * 0.42;
                    let arc = (0..=32)
                        .filter_map(|i| {
                            let turn = glam::Quat::from_axis_angle(
                                axis,
                                u.angle_between(v) * i as f32 / 32.,
                            );
                            screen(p + turn * arm)
                        })
                        .collect();
                    painter.add(egui::Shape::line(arc, (2., accent)));
                }
            }
        }
        for (n, &i) in selected.iter().enumerate() {
            let Some(p) = screen(self.model.position(i)) else {
                continue;
            };
            if selected.len() > 80 {
                painter.circle_filled(p, 2.5, accent);
                continue;
            }
            let r = radius(i);
            let last = geometry && n + 1 == selected.len();
            let width = if last {
                3.
            } else if selected.len() > 4 {
                1.3
            } else {
                1.8
            };
            painter.circle_stroke(p, r, (width, accent));
            if geometry {
                let corner = (p + vec2(0.77, -0.77) * (r + 3.))
                    .clamp(rect.min + Vec2::splat(10.), rect.max - Vec2::splat(10.));
                painter.circle_filled(corner, 9.5, Color32::from_rgb(0, 104, 161));
                painter.text(
                    corner,
                    Align2::CENTER_CENTER,
                    n + 1,
                    FontId::proportional(13.),
                    Color32::WHITE,
                );
            }
        }
    }
}

fn direction_arrow(painter: &egui::Painter, from: egui::Pos2, to: egui::Pos2, color: Color32) {
    let tail = (to - from).normalized() * from.distance(to).min(35.);
    painter.line_segment([from, to - tail], (2., color));
    painter.arrow(to - tail, tail, (2., color));
}

fn axis_line(painter: &egui::Painter, rect: Rect, p: egui::Pos2, axis: Vec3, color: Color32) {
    let dir = vec2(axis.x, -axis.y);
    if dir.length_sq() > 0.025 {
        let v = dir.normalized() * rect.size().length();
        painter.line_segment([p - v, p + v], (1.2, color.gamma_multiply(0.6)));
        painter.arrow(
            p + dir.normalized() * 32.,
            dir.normalized() * 32.,
            (1.8, color),
        );
    }
}

// Screen-space ring in the plane normal to the selected rotation axis.
fn draw_rotation(painter: &egui::Painter, p: egui::Pos2, angle: f32, axis: Vec3, color: Color32) {
    let a = axis.cross(Vec3::Z).try_normalize().unwrap_or(Vec3::X);
    let b = axis.cross(a);
    let at = |radians: f32| {
        let (sin, cos) = radians.sin_cos();
        let v = (a * cos + b * sin) * 29.;
        p + vec2(v.x, -v.y)
    };
    let arc = |radians| (0..=48).map(|i| at(radians * i as f32 / 48.)).collect();
    painter.add(egui::Shape::line(
        arc(std::f32::consts::TAU),
        (1.5, color.gamma_multiply(0.6)),
    ));
    painter.add(egui::Shape::line(
        arc((angle % 360.).to_radians()),
        (2.5, color),
    ));
    painter.circle_filled(at(angle.to_radians()), 3.5, color);
}
