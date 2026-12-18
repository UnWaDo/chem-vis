//! Renders without a window and looks at the pixels. Skipped where there is no GPU adapter.
//! Set MOLVIZ_RENDER_PNG to a folder to also write the pictures there.

use glam::{Quat, Vec3};
use molviz_render::{OrbitCamera, RenderOptions, SceneData, SceneRenderer, VibrationData};

const SIZE: (u32, u32) = (480, 360);
const BACKGROUND: [u8; 3] = [24, 26, 32];

struct Gpu {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

fn gpu() -> Option<Gpu> {
    pollster::block_on(async {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = molviz_render::preferred_backends();
        let instance = wgpu::Instance::new(descriptor.with_env());
        let adapter = instance.request_adapter(&Default::default()).await.ok()?;
        let (device, queue) = adapter.request_device(&Default::default()).await.ok()?;
        Some(Gpu {
            adapter,
            device,
            queue,
        })
    })
}

fn camera(radius: f32) -> OrbitCamera {
    let mut camera = OrbitCamera::default();
    camera.fit(Vec3::ZERO, radius, SIZE.0 as f32 / SIZE.1 as f32);
    camera
}

fn pixels(gpu: &Gpu, renderer: &SceneRenderer) -> Vec<[u8; 4]> {
    let texture = renderer.texture().unwrap();
    let row = wgpu::util::align_to(SIZE.0 * 4, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * SIZE.1),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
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
    gpu.queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |result| result.unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();

    let data = buffer.get_mapped_range(..).unwrap();
    let mut out = Vec::with_capacity((SIZE.0 * SIZE.1) as usize);
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let at = (y * row + x * 4) as usize;
            out.push([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        }
    }
    out
}

fn save(name: &str, pixels: &[[u8; 4]]) {
    let Ok(folder) = std::env::var("MOLVIZ_RENDER_PNG") else {
        return;
    };
    let file = std::fs::File::create(std::path::Path::new(&folder).join(name)).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), SIZE.0, SIZE.1);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(pixels.as_flattened()).unwrap();
}

fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIZE.0 + x) as usize]
}

fn is_background(pixel: [u8; 4]) -> bool {
    pixel[..3] == BACKGROUND
}

fn share_of_scene(pixels: &[[u8; 4]]) -> f32 {
    let scene = pixels.iter().filter(|&&p| !is_background(p)).count();
    scene as f32 / pixels.len() as f32
}

fn render(gpu: &Gpu, renderer: &mut SceneRenderer, camera: &OrbitCamera) -> Vec<[u8; 4]> {
    renderer.render(
        &gpu.device,
        &gpu.queue,
        camera,
        SIZE,
        &RenderOptions::new(BACKGROUND),
    );
    pixels(gpu, renderer)
}

type Molecule = (Vec<[f32; 3]>, Vec<[u8; 4]>, Vec<f32>, Vec<[u32; 2]>);

fn benzene() -> Molecule {
    let mut positions = Vec::new();
    let mut colors = Vec::new();
    let mut radii = Vec::new();
    let mut bonds = Vec::new();
    for i in 0..6_u32 {
        let angle = i as f32 * std::f32::consts::FRAC_PI_3;
        let (sin, cos) = angle.sin_cos();
        positions.push([1.39 * cos, 1.39 * sin, 0.0]);
        colors.push([144, 144, 144, 255]);
        radii.push(0.34);
        positions.push([2.48 * cos, 2.48 * sin, 0.0]);
        colors.push([255, 255, 255, 255]);
        radii.push(0.2);
        bonds.push([2 * i, 2 * i + 1]);
        bonds.push([2 * i, 2 * ((i + 1) % 6)]);
    }
    (positions, colors, radii, bonds)
}

#[test]
fn empty_scene_is_the_background() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    let pixels = render(&gpu, &mut renderer, &camera(3.0));
    assert_eq!(share_of_scene(&pixels), 0.0);
    assert_eq!(pixels[0][3], 255);
}

#[test]
fn sphere_is_round_and_where_it_should_be() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    renderer.set_scene(
        &gpu.device,
        SceneData {
            positions: &[[0.0; 3]],
            radii: &[2.0],
            colors: &[[255, 0, 0, 255]],
            bonds: &[],
            bond_radius: 0.1,
            ..Default::default()
        },
    );
    let pixels = render(&gpu, &mut renderer, &camera(3.0));
    save("sphere.png", &pixels);

    let (cx, cy) = (SIZE.0 / 2, SIZE.1 / 2);
    let center = at(&pixels, cx, cy);
    assert!(center[0] > 100 && center[1] < 100, "{center:?}");

    // The silhouette has the same extent along both axes, in square pixels.
    let extent = |step: (i32, i32)| {
        (1..SIZE.0 as i32)
            .take_while(|&d| {
                let (x, y) = (cx as i32 + step.0 * d, cy as i32 + step.1 * d);
                x >= 0
                    && y >= 0
                    && y < SIZE.1 as i32
                    && !is_background(at(&pixels, x as u32, y as u32))
            })
            .count() as i32
    };
    let (right, left, up, down) = (
        extent((1, 0)),
        extent((-1, 0)),
        extent((0, -1)),
        extent((0, 1)),
    );
    assert!(right > 20);
    assert!((right - left).abs() <= 2 && (right - up).abs() <= 2 && (right - down).abs() <= 2);
}

#[test]
fn nearer_sphere_hides_farther_one_by_depth_not_by_draw_order() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let mut draw = |positions: &[[f32; 3]; 2]| {
        renderer.set_scene(
            &gpu.device,
            SceneData {
                positions,
                radii: &[1.0, 1.0],
                colors: &[red, green],
                bonds: &[],
                bond_radius: 0.1,
                ..Default::default()
            },
        );
        render(&gpu, &mut renderer, &camera(3.0))
    };
    let (cx, cy) = (SIZE.0 / 2, SIZE.1 / 2);

    let red_in_front = draw(&[[0.0, 0.0, 1.0], [0.0, 0.0, -1.0]]);
    assert!(at(&red_in_front, cx, cy)[0] > at(&red_in_front, cx, cy)[1]);
    let green_in_front = draw(&[[0.0, 0.0, -1.0], [0.0, 0.0, 1.0]]);
    assert!(at(&green_in_front, cx, cy)[1] > at(&green_in_front, cx, cy)[0]);
}

#[test]
fn bond_has_two_colours_and_is_visible_end_on() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    let red = [255, 0, 0, 255];
    let blue = [0, 0, 255, 255];
    renderer.set_scene(
        &gpu.device,
        SceneData {
            positions: &[[-2.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
            radii: &[0.3, 0.3],
            colors: &[red, blue],
            bonds: &[[0, 1]],
            bond_radius: 0.3,
            ..Default::default()
        },
    );
    let mut camera = camera(2.5);
    let pixels = render(&gpu, &mut renderer, &camera);
    save("bond.png", &pixels);
    let (cx, cy) = (SIZE.0 / 2, SIZE.1 / 2);
    let left = at(&pixels, cx - 20, cy);
    let right = at(&pixels, cx + 20, cy);
    assert!(
        left[0] > left[2] && right[2] > right[0],
        "{left:?} {right:?}"
    );

    camera.rotation = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let pixels = render(&gpu, &mut renderer, &camera);
    save("bond-end-on.png", &pixels);
    assert!(!is_background(at(&pixels, cx, cy)));
}

#[test]
fn changing_positions_moves_atoms_and_bonds() {
    let Some(gpu) = gpu() else { return };
    let (mut positions, colors, radii, bonds) = benzene();
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    renderer.set_scene(
        &gpu.device,
        SceneData {
            positions: &positions,
            radii: &radii,
            colors: &colors,
            bonds: &bonds,
            bond_radius: 0.12,
            ..Default::default()
        },
    );
    let camera = camera(3.0);
    let before = render(&gpu, &mut renderer, &camera);
    save("benzene.png", &before);
    assert!(share_of_scene(&before) > 0.05);

    for position in &mut positions {
        position[0] += 100.0;
    }
    renderer.update_positions(&gpu.queue, &positions);
    let after = render(&gpu, &mut renderer, &camera);
    assert_eq!(share_of_scene(&after), 0.0);
}

#[test]
fn vibration_moves_atoms_on_the_gpu_and_arrows_show_the_mode() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    let positions = [[-2.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
    renderer.set_scene(
        &gpu.device,
        SceneData {
            positions: &positions,
            radii: &[0.5, 0.5],
            colors: &[[255, 0, 0, 255], [0, 0, 255, 255]],
            bonds: &[[0, 1]],
            bond_radius: 0.1,
            ..Default::default()
        },
    );
    // The red atom moves up, the blue one stays.
    let mode = [[0.0, 1.0, 0.0], [0.0, 0.0, 0.0]];
    renderer.set_vibration(
        &gpu.device,
        Some(VibrationData {
            positions: &positions,
            mode: &mode,
        }),
    );
    let camera = camera(4.0);
    let to_pixel = |point: Vec3| {
        let ndc = camera.to_screen(point, SIZE.0 as f32 / SIZE.1 as f32);
        (
            ((ndc.x + 1.0) / 2.0 * SIZE.0 as f32) as u32,
            ((1.0 - ndc.y) / 2.0 * SIZE.1 as f32) as u32,
        )
    };
    let red = |p: [u8; 4]| p[0] > 100 && p[2] < 80 && p[1] < 80;
    let draw = |renderer: &mut SceneRenderer, options: RenderOptions| {
        renderer.render(&gpu.device, &gpu.queue, &camera, SIZE, &options);
        pixels(&gpu, renderer)
    };

    let mut options = RenderOptions::new(BACKGROUND);
    let rest = draw(&mut renderer, options);
    let (x, y) = to_pixel(Vec3::new(-2.0, 0.0, 0.0));
    assert!(red(at(&rest, x, y)));

    options.displacement = 1.5;
    let moved = draw(&mut renderer, options);
    save("vibration.png", &moved);
    assert!(!red(at(&moved, x, y)), "{:?}", at(&moved, x, y));
    let (x, y) = to_pixel(Vec3::new(-2.0, 1.5, 0.0));
    assert!(red(at(&moved, x, y)));

    options.displacement = 0.0;
    options.arrow_length = Some(1.5);
    let arrows = draw(&mut renderer, options);
    save("arrows.png", &arrows);
    let (x, y) = to_pixel(Vec3::new(-2.0, 1.2, 0.0));
    let arrow = at(&arrows, x, y);
    assert!(
        arrow[0] > 150 && arrow[1] > 100 && arrow[2] < 100,
        "{arrow:?}"
    );
    // No arrow for the atom that does not move.
    let (x, y) = to_pixel(Vec3::new(2.0, 1.2, 0.0));
    assert!(is_background(at(&arrows, x, y)));

    renderer.set_vibration(&gpu.device, None);
    let still = draw(&mut renderer, options);
    let (x, y) = to_pixel(Vec3::new(-2.0, 1.2, 0.0));
    assert!(is_background(at(&still, x, y)));
}

#[test]
fn bonds_longer_than_the_limit_are_hidden() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    renderer.set_scene(
        &gpu.device,
        SceneData {
            positions: &[[-2.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
            radii: &[0.3, 0.3],
            colors: &[[255, 0, 0, 255], [0, 0, 255, 255]],
            bonds: &[[0, 1]],
            bond_radius: 0.3,
            ..Default::default()
        },
    );
    let camera = camera(2.5);
    let (cx, cy) = (SIZE.0 / 2, SIZE.1 / 2);
    let mut options = RenderOptions::new(BACKGROUND);
    renderer.render(&gpu.device, &gpu.queue, &camera, SIZE, &options);
    assert!(!is_background(at(&pixels(&gpu, &renderer), cx, cy)));
    options.max_bond_length = Some(3.0);
    renderer.render(&gpu.device, &gpu.queue, &camera, SIZE, &options);
    assert!(is_background(at(&pixels(&gpu, &renderer), cx, cy)));
}

#[test]
fn resizing_replaces_the_target() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    let camera = camera(3.0);
    let options = RenderOptions::new(BACKGROUND);
    renderer.render(&gpu.device, &gpu.queue, &camera, (64, 32), &options);
    assert_eq!(renderer.texture().unwrap().width(), 64);
    renderer.render(&gpu.device, &gpu.queue, &camera, (32, 64), &options);
    assert_eq!(renderer.texture().unwrap().height(), 64);
    renderer.render(&gpu.device, &gpu.queue, &camera, (0, 0), &options);
    assert_eq!(renderer.texture().unwrap().width(), 1);
}

#[test]
fn transparent_surfaces_blend_back_to_front_independently_of_submission_order() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    let camera = camera(3.);
    let triangle = |z, color| {
        [[-1., -1., z], [1., -1., z], [0., 1., z]].map(|position| molviz_render::SurfaceVertex {
            position,
            normal: [0., 0., 1.],
            sign: 1.,
            color,
        })
    };
    let near = triangle(0.4, [220, 20, 20, 128]);
    let far = triangle(-0.4, [20, 20, 220, 128]);
    let mut center = |vertices: &[molviz_render::SurfaceVertex]| {
        renderer.set_surface(&gpu.device, vertices);
        at(
            &render(&gpu, &mut renderer, &camera),
            SIZE.0 / 2,
            SIZE.1 / 2,
        )
    };
    let blended = center(&[near, far].concat());
    assert_eq!(blended, center(&[far, near].concat()));
    assert!(blended[0] > blended[2] && blended[2] > BACKGROUND[2]);
    assert_eq!(center(&triangle(0.4, [220, 20, 20, 0]))[..3], BACKGROUND);
    let opaque = triangle(0.4, [220, 20, 20, 255]);
    assert_eq!(center(&[far, opaque].concat()), center(&opaque));
}

#[test]
fn moving_the_light_changes_the_lit_side_without_moving_the_sphere() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    let view = camera(1.4);
    renderer.set_scene(
        &gpu.device,
        SceneData {
            positions: &[[0., 0., 0.]],
            radii: &[1.],
            colors: &[[178, 178, 178, 255]],
            ..Default::default()
        },
    );
    let mut lit = |x, ambient| {
        let mut options = RenderOptions::new(BACKGROUND);
        options.lighting.direction = [x, 0.];
        options.lighting.ambient = ambient;
        options.lighting.gloss = 0.;
        renderer.render(&gpu.device, &gpu.queue, &view, SIZE, &options);
        pixels(&gpu, &renderer)
    };
    let left = lit(-0.9, 0.25);
    let right = lit(0.9, 0.25);
    let even = lit(0.9, 1.);
    let side = |p: &[[u8; 4]]| {
        let y = SIZE.1 / 2;
        i32::from(at(p, SIZE.0 / 2 - 60, y)[0]) - i32::from(at(p, SIZE.0 / 2 + 60, y)[0])
    };
    assert!(side(&left) > 40);
    assert!(side(&right) < -40);
    assert_eq!(side(&even), 0);
    assert_eq!(share_of_scene(&left), share_of_scene(&right));
}

#[test]
fn parallel_view_preserves_equal_radii_at_different_depths_and_connects_the_bond() {
    let Some(gpu) = gpu() else { return };
    let mut renderer = SceneRenderer::new(&gpu.adapter, &gpu.device);
    let mut view = OrbitCamera::default();
    view.orthographic = true;
    let positions = [[-1., 0., -4.], [1., 0., 4.]];
    let radii = [0.4; 2];
    let aspect = SIZE.0 as f32 / SIZE.1 as f32;
    view.fit_atoms(Vec3::ZERO, &positions, &radii, aspect);
    renderer.set_scene(
        &gpu.device,
        SceneData {
            positions: &positions,
            radii: &radii,
            colors: &[[255, 0, 0, 255], [0, 160, 255, 255]],
            bonds: &[[0, 1]],
            bond_radius: 0.11,
            ..Default::default()
        },
    );
    let pixels = render(&gpu, &mut renderer, &view);
    save("parallel.png", &pixels);
    let extent = |p| {
        let ndc = view.to_screen(Vec3::from_array(p), aspect);
        let x = ((ndc.x + 1.) * SIZE.0 as f32 / 2.) as u32;
        let (origin, dir) = view.ray(ndc, aspect);
        assert!(dir.cross(Vec3::from_array(p) - origin).length() < 1e-4);
        (0..SIZE.1)
            .filter(|&y| !is_background(at(&pixels, x, y)))
            .count()
    };
    let a = extent(positions[0]);
    let b = extent(positions[1]);
    assert!(
        a > 40 && a.abs_diff(b) <= 1,
        "projected sphere heights {a}, {b}"
    );
    assert!(!is_background(at(&pixels, SIZE.0 / 2, SIZE.1 / 2)));
}
