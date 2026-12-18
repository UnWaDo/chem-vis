//! Off-screen desktop workflow. Run explicitly with a GPU and MOLVIZ_XTB.
//! MOLVIZ_UI_PNG optionally collects the frames used for visual review.
use super::*;
use eframe::App;
use egui_wgpu::wgpu;
use std::time::{Duration, Instant};

struct Screen {
    app: MolvizApp,
    ctx: egui::Context,
    frame: eframe::Frame,
    time: f64,
    size: [u32; 2],
    text: Vec<(String, egui::Pos2)>,
}

impl Screen {
    fn new() -> Self {
        let config = wgpu_options();
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = molviz_render::preferred_backends();
        let instance = wgpu::Instance::new(descriptor.with_env());
        let state = pollster::block_on(egui_wgpu::RenderState::create(
            &config,
            &instance,
            None,
            Default::default(),
        ))
        .unwrap();
        let ctx = egui::Context::default();
        let mut cc = eframe::CreationContext::_new_kittest(ctx.clone());
        cc.wgpu_render_state = Some(state.clone());
        let mut frame = eframe::Frame::_new_kittest();
        frame.wgpu_render_state = Some(state);
        let mut app = MolvizApp::new(
            &cc,
            Startup {
                save_xyz: Some(Box::new(|_| {})),
                output_folder: Some(Box::new(|| None)),
                import_view: Some(Box::new(|| Ok(None))),
                export_view: Some(Box::new(|_| Ok(()))),
                ..Default::default()
            },
        )
        .unwrap();
        let water = "3\nwater\nO 0.0 0.0 0.0\nH 0.74 0.58 0.0\nH -0.74 0.58 0.0\n";
        app.viewer.open(
            "water.xyz",
            Box::new(std::io::Cursor::new(water.as_bytes())),
        );
        app.after_open();
        Self {
            app,
            ctx,
            frame,
            time: 0.,
            size: [1080, 700],
            text: Vec::new(),
        }
    }

    fn draw(&mut self, events: Vec<egui::Event>, name: Option<&str>) {
        self.time += 0.08;
        let size = self.size;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(size[0] as f32, size[1] as f32),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut out = self
            .ctx
            .run_ui(input, |ui| self.app.ui(ui, &mut self.frame));
        self.text.clear();
        for clipped in &out.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                self.text
                    .push((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5));
            }
        }
        let gpu = self.frame.wgpu_render_state().unwrap();
        let mut renderer = gpu.renderer.write();
        for (id, deltas) in out.textures_delta.set.drain() {
            for delta in deltas {
                renderer.update_texture(&gpu.device, &gpu.queue, id, &delta);
            }
        }
        if let (Some(name), Ok(folder)) = (name, std::env::var("MOLVIZ_UI_PNG")) {
            let jobs = self
                .ctx
                .tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point);
            let path = PathBuf::from(folder);
            std::fs::create_dir_all(&path).unwrap();
            save_frame(
                gpu,
                &mut renderer,
                &jobs,
                size,
                path.join(format!("{name}.png")),
            );
        }
        for id in out.textures_delta.free.drain() {
            renderer.free_texture(&id);
        }
        out.drop_without_applying_deltas();
    }

    fn settle(&mut self, name: &str) {
        for _ in 0..3 {
            self.draw(vec![], None);
        }
        self.draw(vec![], Some(name));
    }

    fn position(&self, label: &str) -> egui::Pos2 {
        self.text
            .iter()
            .find(|(s, _)| s == label)
            .unwrap_or_else(|| panic!("Missing {label}: {:?}", self.text))
            .1
    }

    fn click(&mut self, label: &str) {
        self.click_at(self.position(label));
    }

    fn click_at(&mut self, pos: egui::Pos2) {
        self.press_at(pos);
        self.draw(vec![], None);
    }

    fn press_at(&mut self, pos: egui::Pos2) {
        self.draw(vec![egui::Event::PointerMoved(pos)], None);
        for pressed in [true, false] {
            self.draw(
                vec![egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }],
                None,
            );
        }
    }
}

fn save_frame(
    gpu: &egui_wgpu::RenderState,
    renderer: &mut egui_wgpu::Renderer,
    jobs: &[egui::ClippedPrimitive],
    size: [u32; 2],
    path: PathBuf,
) {
    let [width, height] = size;
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: size,
        pixels_per_point: 1.,
    };
    let d = &gpu.device;
    let q = &gpu.queue;
    let texture = d.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: gpu.target_format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let row = wgpu::util::align_to(width * 4, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = d.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let view = texture.create_view(&Default::default());
    let mut encoder = d.create_command_encoder(&Default::default());
    let cmds = renderer.update_buffers(d, q, &mut encoder, jobs, &screen);
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.render(&mut pass.forget_lifetime(), jobs, &screen);
    }
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    q.submit(cmds.into_iter().chain([encoder.finish()]));
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    d.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.get_mapped_range(..).unwrap();
    let rgba: Vec<u8> = data
        .chunks_exact(row as usize)
        .flat_map(|line| &line[..(width * 4) as usize])
        .copied()
        .collect();
    let mut png = png::Encoder::new(std::fs::File::create(path).unwrap(), width, height);
    png.set_color(png::ColorType::Rgba);
    png.write_header().unwrap().write_image_data(&rgba).unwrap();
}

#[test]
#[ignore = "uses a GPU"]
fn desktop_view_profiles() {
    let mut s = Screen::new();
    let buffer = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let upload = buffer.clone();
    s.app.view_panel.export = Some(Box::new(move |data| {
        *buffer.borrow_mut() = data.to_owned();
        Ok(())
    }));
    s.app.view_panel.import = Some(Box::new(move || {
        Ok(Some(("Imported".to_owned(), upload.borrow().clone())))
    }));
    s.settle("profile-start");
    let radii = s.app.viewer.atom_radii().to_vec();
    let original = s.app.viewer.calculation_input().unwrap();
    s.click("View");
    s.click("Element sizes");
    s.settle("radii");
    s.click_at(s.position("H") + vec2(116., 0.));
    s.settle("resized");
    let new = s.app.viewer.atom_radii();
    assert_eq!(radii[0], new[0]);
    assert!(new[1] > radii[1]);
    assert_eq!(new[1], new[2]);
    // The resized H must be hittable even on the ring outside its original radius.
    let p = s.app.viewer.displayed_positions(0.)[1];
    let origin = p + Vec3::X * (new[1] + radii[1]) * 0.5 + Vec3::Z * 5.;
    assert_eq!(s.app.viewer.pick(origin, -Vec3::Z), Some(1));
    s.click("Iso");
    s.settle("isometric");
    s.click("Orthographic");
    s.click("Colors");
    s.settle("light");
    let ambient = s.position("Ambient");
    s.click_at(ambient + vec2(-43., 27.));
    s.settle("relit");
    let [x, y] = s.app.viewer.appearance().lighting.direction;
    assert!(x > 0. && y < 0.);
    s.click("Saved");
    s.click("Include camera");
    let view = s.app.viewer.capture_view(true);
    s.click("Export");
    s.click("Style");
    s.click("Reset style");
    s.settle("reset-style");
    assert_eq!(s.app.viewer.atom_radii(), radii);
    s.click("Saved");
    s.click("Import");
    s.settle("imported");
    assert_eq!(s.app.viewer.capture_view(false), {
        let mut v = Viewer::new();
        v.apply_view(&view);
        v.capture_view(false)
    });
    let imported = s.app.viewer.capture_view(true);
    assert_eq!(imported.to_toml().unwrap(), view.to_toml().unwrap());
    assert_eq!(s.app.viewer.calculation_input().unwrap(), original);
    s.click("Save");
    assert_eq!(s.app.viewer.view_names(), ["Imported"]);
    let rotation = s.app.viewer.camera.rotation;
    s.click("Night");
    s.settle("example-night");
    assert_eq!(s.app.viewer.background(), Some([15, 23, 38]));
    assert_eq!(s.app.viewer.camera.rotation, rotation);
    s.click("Print");
    s.settle("example-print");
    assert_eq!(s.app.viewer.style(), AtomStyle::GaussView);
    assert_eq!(s.app.viewer.view_names(), ["Imported"]);
    s.click("Imported");
    assert_eq!(s.app.viewer.capture_view(true), view);
    s.click("Style");
    for width in [820, 650, 400, 320] {
        s.size = [width, 620];
        s.settle(&format!("view-{width}"));
    }
}

impl Screen {
    fn click_last_result(&mut self) {
        let (_, pos) = self
            .text
            .iter()
            .find(|(t, _)| t.starts_with("Last result"))
            .unwrap();
        self.click_at(*pos);
    }

    fn wait_for_calculation(&mut self) {
        let start = Instant::now();
        while self.app.calculation.running() {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "Calculation timed out: {:?}",
                self.text
            );
            std::thread::sleep(Duration::from_millis(32));
            self.draw(vec![], None);
        }
        assert!(
            self.app.editor.is_none() && self.app.viewer.calculation().is_some(),
            "Calculation did not open: {:?}",
            self.text
        );
    }
}

#[test]
#[ignore = "uses a GPU"]
fn desktop_editor_xyz_roundtrip() {
    let mut s = Screen::new();
    s.settle("xyz-source");
    let original = s.app.viewer.calculation_input().unwrap();
    s.click("Edit");
    let draft = &mut s.app.editor.as_mut().unwrap().model;
    draft.select(Some(1));
    draft.preview_move(draft.position(1) + glam::Vec3::new(0.1, 0.1, -0.2));
    draft.finish_move();
    let edited = draft.calculation_input();
    assert_ne!(original, edited);
    s.settle("xyz-draft");
    s.click("Editor");
    s.settle("xyz-menu");
    s.click("Back to original");
    s.settle("xyz-confirm");
    s.click("Open in Viewer");
    s.settle("xyz-view");
    assert!(s.app.editor.is_none());
    assert_eq!(s.app.viewer.name(), Some("structure.xyz"));
    assert_eq!(s.app.viewer.calculation_input().unwrap(), edited);
    s.click("Tools");
    s.settle("xyz-tools");
    s.click("Source");
    s.settle("xyz-text");
    assert!(s.app.source.visible);
    s.click("Back");
    s.settle("xyz-return");
    let draft = &mut s.app.editor.as_mut().unwrap().model;
    assert_eq!(draft.selection(), &[1]);
    assert_eq!(draft.calculation_input(), edited);
    draft.undo();
    assert_eq!(draft.calculation_input(), original);
    draft.redo();
    assert_eq!(draft.calculation_input(), edited);
    assert_eq!(s.app.viewer.name(), Some("water.xyz"));
    assert_eq!(s.app.viewer.calculation_input().unwrap(), original);
    assert!(!s.app.source.visible);
    s.click("Viewer");
    s.settle("xyz-again");
    s.app.viewer.camera.rotate(0.35, 0.21);
    s.app.viewer.set_style(AtomStyle::Sticks);
    let rotation = s.app.viewer.camera.rotation;
    s.click("Edit");
    s.settle("xyz-resumed");
    let resumed = &s.app.editor.as_ref().unwrap().model;
    assert_eq!(resumed.display().style(), AtomStyle::Sticks);
    assert!(resumed.camera.rotation.abs_diff_eq(rotation, 1e-5));
    assert!(s.app.editor.as_ref().unwrap().model.can_undo());
    assert_eq!(
        s.app.editor.as_ref().unwrap().model.calculation_input(),
        edited
    );
    assert!(!s.app.navigation.can_go_back());
    let incoming = || Incoming::Bytes {
        name: "helium.xyz".into(),
        key: "helium.xyz".into(),
        bytes: b"1\nhelium\nHe 0 0 0\n".to_vec(),
    };
    s.app.inbox.push(incoming());
    s.settle("xyz-incoming");
    assert!(s.app.editor.is_none());
    assert_eq!(s.app.viewer.name(), Some("helium.xyz"));
    s.click("Back");
    s.settle("xyz-incoming-return");
    assert_eq!(s.app.viewer.name(), Some("water.xyz"));
    assert_eq!(s.app.viewer.recent_files(), ["helium.xyz"]);
    assert_eq!(
        s.app.editor.as_ref().unwrap().model.calculation_input(),
        edited
    );
    s.click("Viewer");
    s.settle("xyz-before-open");
    s.app.inbox.push(Incoming::Bytes {
        name: "invalid.xyz".into(),
        key: "bad".into(),
        bytes: b"invalid file".to_vec(),
    });
    s.settle("xyz-open-failure");
    assert!(s.app.viewer.error.is_some() && s.app.navigation.is_snapshot());
    assert_eq!(s.app.viewer.calculation_input().unwrap(), edited);
    s.app.inbox.push(incoming());
    s.settle("xyz-replaced");
    assert!(!s.app.navigation.is_snapshot());
    assert_eq!(s.app.viewer.name(), Some("helium.xyz"));
    s.click("Back");
    s.settle("xyz-replaced-return");
    assert_eq!(
        s.app.editor.as_ref().unwrap().model.calculation_input(),
        edited
    );
    assert!(!s.app.navigation.can_go_back());
    s.click("Editor");
    s.settle("xyz-menu-again");
    s.click("Back to original");
    s.settle("xyz-confirm-again");
    s.click("Discard draft");
    assert!(s.app.editor.is_none());
    assert_eq!(s.app.viewer.calculation_input().unwrap(), original);
}

#[test]
#[ignore = "uses a GPU and local xTB"]
fn desktop_background_job_and_snapshot() {
    let mut s = Screen::new();
    s.settle("job-start");
    let original = s.app.viewer.calculation_input().unwrap();
    s.click("Edit");
    let draft = &mut s.app.editor.as_mut().unwrap().model;
    draft.select(Some(1));
    draft.preview_move(draft.position(1) + glam::Vec3::new(0.06, 0.02, 0.03));
    draft.finish_move();
    let input = draft.calculation_input();

    s.click("Calculate");
    s.settle("job-options");
    s.click("Optimize");
    // Make the next UI tick deterministic even if xTB finishes immediately.
    s.press_at(s.position("Run xTB"));
    assert!(s.app.calculation.running());
    s.app.calculation.open = false;
    let draft = &mut s.app.editor.as_mut().unwrap().model;
    draft.preview_move(draft.position(1) + glam::Vec3::X * 0.02);
    draft.finish_move();
    let changed = draft.calculation_input();
    s.wait_for_calculation();
    s.settle("job-finished");
    let optimized = s.app.viewer.calculation_input().unwrap();
    assert_ne!(optimized, input);
    assert!(!s.app.calculation.open);
    s.click("Use geometry");
    s.settle("job-changed");
    assert!(
        s.app
            .viewer
            .error
            .as_deref()
            .is_some_and(|e| e.contains("draft has changed"))
    );
    s.click("Back");
    s.settle("job-return");
    let draft = &mut s.app.editor.as_mut().unwrap().model;
    assert_eq!(draft.calculation_input(), changed);
    draft.undo();
    assert_eq!(draft.calculation_input(), input);
    s.click("Viewer");
    s.settle("job-snapshot");
    assert_eq!(s.app.viewer.calculation_input().unwrap(), input);
    s.click("Calculate");
    s.settle("job-last");
    s.click_last_result();
    s.settle("job-reopened");
    assert_eq!(s.app.viewer.calculation_input().unwrap(), optimized);
    s.click("Use geometry");
    s.settle("job-applied");
    let draft = &mut s.app.editor.as_mut().unwrap().model;
    assert_eq!(draft.calculation_input(), optimized);
    assert_eq!(draft.selection(), &[1]);
    draft.undo();
    assert_eq!(draft.calculation_input(), input);
    draft.undo();
    assert_eq!(draft.calculation_input(), original);
    assert!(!s.app.navigation.can_go_back());
}

#[test]
#[ignore = "uses a GPU and local xTB"]
fn desktop_rerun_and_back() {
    use molviz_app::calculation::ResultView;
    let mut s = Screen::new();
    s.settle("repeat-start");
    s.click("Calculate");
    s.settle("repeat-setup");
    s.click("Frequencies");
    s.click("Run xTB");
    s.wait_for_calculation();
    s.settle("repeat-first");
    assert_eq!(
        s.app.viewer.calculation_view(),
        Some(ResultView::Frequencies)
    );
    assert!(s.app.viewer.is_animating());
    s.app.viewer.select_atom(2);
    s.app.viewer.set_mode(Some(1));
    let first = s.app.viewer.calculation().unwrap().clone();
    s.click("Calculate");
    s.settle("repeat-dialog");
    s.click_last_result();
    s.settle("repeat-same");
    assert_eq!(s.app.viewer.mode(), Some(1));
    s.click("Calculate");
    s.settle("repeat-next");
    s.click("GFN1-xTB");
    s.click("Run xTB");
    s.wait_for_calculation();
    s.settle("repeat-second");
    let second = s.app.viewer.calculation().unwrap().clone();
    assert!(!std::sync::Arc::ptr_eq(&first, &second));
    assert_eq!(s.app.viewer.name(), Some("GFN1-xTB"));
    s.size = [750, 520];
    s.settle("repeat-750");
    s.size = [480, 620];
    s.settle("repeat-480");
    s.click("xTB");
    s.settle("repeat-drawer");
    assert!(s.app.drawer);
    s.click("Structure");
    s.settle("repeat-structure");
    s.click("Log");
    s.settle("repeat-log");
    assert!(!s.app.drawer && s.app.source.visible);
    s.size = [1080, 700];
    s.settle("repeat-wide");
    s.click("Back");
    s.settle("repeat-previous");
    assert_eq!(s.app.viewer.name(), Some("GFN2-xTB"));
    assert_eq!(s.app.viewer.selection(), &[2]);
    assert_eq!(s.app.viewer.mode(), Some(1));
    assert!(!s.app.source.visible);
    s.click("Structure");
    s.settle("repeat-metrics");
    s.click(&format!("{:.9} Eh", first.energy));
    s.settle("repeat-line");
    assert!(s.app.source.selected.is_some() && s.app.source.visible);
    s.click("Molecule");
    s.click("Tools");
    s.settle("repeat-tools");
    s.click("Vibrational spectra");
    s.settle("repeat-ir");
    assert_eq!(
        s.app.viewer.calculation_view(),
        Some(ResultView::Frequencies)
    );
    assert!(s.app.spectrum);
    s.click("Back");
    s.settle("repeat-original");
    assert!(!s.app.navigation.can_go_back());
    assert_eq!(s.app.viewer.name(), Some("water.xyz"));
    assert!(!s.app.spectrum);
}

#[test]
#[ignore = "uses a GPU and local xTB"]
fn desktop_result_orbitals_accept_cube_and_survive_edit() {
    let mut s = Screen::new();
    let inbox = s.app.inbox.clone();
    s.app.pick_cube = Some(Box::new(move |generation| {
        let grid = b"Cube field\ntest potential\n1 -8 -8 -8\n2 16 0 0\n2 0 16 0\n2 0 0 16\n8 8 0 0 0\n-1 -1 -1 -1 1 1 1 1\n";
        inbox.push(Incoming::Cube {
            generation,
            name: "test.cube".into(),
            file: Box::new(std::io::Cursor::new(grid)),
        });
    }));
    s.settle("cube-start");
    s.click("Calculate");
    s.settle("cube-setup");
    s.click("Orbitals");
    s.click("Run xTB");
    s.wait_for_calculation();
    s.settle("cube-orbitals");
    assert_eq!(s.app.viewer.volume_fields().len(), 6);
    s.click("Add Cube…");
    s.settle("cube-mapped");
    assert!(s.app.viewer.error.is_none(), "{:?}", s.app.viewer.error);
    assert_eq!(s.app.viewer.volume_options().map, Some(6));
    assert!(s.app.viewer.mapped_values().is_some());
    assert_eq!(s.app.viewer.outside_map(), 0);
    s.click("Hold surface");
    s.click("LUMO");
    s.settle("cube-held");
    assert_eq!(s.app.viewer.held_surfaces().count(), 1);
    s.click("Structure");
    s.settle("cube-hidden");
    assert!(s.app.viewer.volume_fields().is_empty());
    s.click("Orbitals");
    s.settle("cube-restored");
    let options = s.app.viewer.volume_options();
    assert_eq!((options.field, options.map), (4, Some(6)));
    let geometry = s.app.viewer.calculation_input().unwrap();
    s.click("Edit");
    s.settle("cube-editor");
    assert_eq!(
        s.app.editor.as_ref().unwrap().model.calculation_input(),
        geometry
    );
    s.click("Editor");
    s.settle("cube-editor-menu");
    s.click("Back to original");
    s.settle("cube-viewer");
    assert!(s.app.editor.is_none());
    assert!(s.app.viewer.volume_options() == options);
    assert_eq!(s.app.viewer.held_surfaces().count(), 1);
    s.click("Back");
    s.settle("cube-original");
    assert!(s.app.viewer.volume_fields().is_empty());
    assert_eq!(s.app.viewer.name(), Some("water.xyz"));
    assert_eq!(s.app.viewer.held_surfaces().count(), 0);
}

#[test]
#[ignore = "uses a GPU and local xTB"]
fn desktop_calculation_flow() {
    let mut screen = Screen::new();
    screen.settle("viewer");
    let original = screen.app.viewer.calculation_input().unwrap();
    screen.click("View");
    screen.settle("style");
    screen.click("Orthographic");
    screen.settle("parallel");
    assert!(screen.app.viewer.camera.orthographic);
    screen.click("Orthographic");
    screen.click("Saved");
    screen.settle("saved");
    screen.click("View");
    screen.click("Calculate");
    screen.settle("setup");
    screen.click("Optimize");
    screen.click("Orbitals");
    screen.click("Frequencies");
    screen.settle("selected");
    screen.click("Run xTB");
    screen.wait_for_calculation();
    screen.settle("result");
    assert_eq!(screen.app.viewer.name(), Some("GFN2-xTB"));
    assert_ne!(screen.app.viewer.calculation_input().unwrap(), original);
    screen.click("Log");
    screen.settle("report");
    assert!(screen.app.source.visible && screen.app.viewer.has_source());
    screen.click("Log");
    screen.click("Tools");
    screen.settle("result-tools");
    screen.click("Rebond");
    screen.settle("rebonded");
    assert!(!screen.app.source.visible);
    screen.click("Steps");
    screen.settle("path");
    assert!(screen.app.viewer.num_frames() > 1);
    screen.click("Orbitals");
    screen.settle("homo");
    assert!(screen.app.viewer.volume_range().is_some());
    screen.click("LUMO");
    screen.settle("lumo");
    screen.click("View");
    screen.settle("result-view");
    screen.click("Colors");
    screen.settle("surface-style");
    screen.click_at(screen.position("Opacity") + vec2(141., 0.));
    screen.settle("surface-changed");
    let opacity = screen.app.viewer.volume_options().style.opacity;
    assert!((opacity - 0.58).abs() > 0.03);
    screen.click("Style");
    screen.click("Axes");
    screen.click("Sticks");
    screen.click("Saved");
    screen.settle("result-saved");
    screen.click("View name");
    screen.draw(vec![egui::Event::Text("Orbital style".into())], None);
    screen.click("Save");
    screen.settle("profile");
    assert_eq!(screen.app.viewer.view_names(), ["Orbital style"]);
    screen.size = [750, 520];
    screen.settle("result-compact");
    screen.size = [1080, 700];
    screen.settle("result-wide");
    assert!(screen.app.viewer.appearance().axes);
    screen.click("View");
    assert_eq!(screen.app.viewer.volume_options().field, 4);
    screen.click("Frequencies");
    screen.settle("modes");
    screen.size = [480, 620];
    screen.settle("modes-compact");
    screen.size = [1080, 700];
    screen.settle("modes-wide");
    assert!(screen.app.viewer.is_animating());
    screen.click("Edit optimized");
    screen.settle("optimized");
    assert!(screen.app.viewer.calculation().is_none());
    assert!(!screen.app.viewer.appearance().axes);
    let draft = &mut screen.app.editor.as_mut().unwrap().model;
    assert_ne!(draft.calculation_input(), original);
    draft.undo();
    assert_eq!(draft.calculation_input(), original);
    assert_eq!(screen.app.viewer.calculation_input().unwrap(), original);
    screen.click("View");
    screen.settle("edit-view");
    screen.click("Orbital style");
    screen.settle("edit-profile");
    let draft = &screen.app.editor.as_ref().unwrap().model;
    assert_eq!(draft.display().style(), AtomStyle::Sticks);
    assert!(draft.display().appearance().axes);
    assert_eq!(
        draft.display().appearance().surface.unwrap().opacity,
        opacity
    );
    assert!(!draft.can_undo());
    assert_eq!(draft.calculation_input(), original);
    screen.click("View");
    screen.click("Calculate");
    screen.settle("from-editor");
}
