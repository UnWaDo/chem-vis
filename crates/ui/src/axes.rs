use super::*;

pub(super) fn draw_axes(ui: &egui::Ui, rect: Rect, camera: &OrbitCamera, background: [u8; 3]) {
    if rect.width() < 130. || rect.height() < 130. {
        return;
    }
    let c = rect.left_bottom() + vec2(52., -52.);
    let painter = ui.painter_at(rect);
    let dark = u16::from(background[0]) + u16::from(background[1]) + u16::from(background[2]) < 390;
    let mut axes = [
        (
            camera.rotation * Vec3::X,
            "X",
            if dark { [255, 114, 106] } else { [191, 48, 42] },
        ),
        (
            camera.rotation * Vec3::Y,
            "Y",
            if dark { [104, 220, 157] } else { [9, 129, 73] },
        ),
        (
            camera.rotation * Vec3::Z,
            "Z",
            if dark {
                [106, 170, 255]
            } else {
                [30, 104, 213]
            },
        ),
    ];
    axes.sort_by(|a, b| a.0.z.total_cmp(&b.0.z));
    for (v, label, [r, g, b]) in axes {
        let color = Color32::from_rgb(r, g, b);
        let dir = vec2(v.x, -v.y);
        let end = c + dir * 27.;
        painter.line_segment([c, end], (2.2, color));
        painter.circle_filled(end, 3.1, color);
        let at = if dir.length_sq() < 0.1 {
            c + vec2(10., 10.)
        } else {
            end + dir.normalized() * 10.
        };
        painter.text(
            at,
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.),
            color,
        );
    }
}
