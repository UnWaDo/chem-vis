//! Time to open a file and to draw a frame, on the system's GPU, for growing systems.
//! Run with: cargo run --release -p molviz-app --example bench

use std::fmt::Write;
use std::io::Cursor;
use std::time::Instant;

use molviz_app::Viewer;
use molviz_render::{SceneRenderer, preferred_backends};

const SIZE: (u32, u32) = (1920, 1080);
const FRAMES: u32 = 30;

fn main() {
    let (adapter, device, queue) = pollster::block_on(async {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = preferred_backends();
        let instance = wgpu::Instance::new(descriptor.with_env());
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("no adapter");
        let (device, queue) = adapter
            .request_device(&Default::default())
            .await
            .expect("no device");
        (adapter, device, queue)
    });
    println!(
        "{} ({:?}), {}x{}",
        adapter.get_info().name,
        adapter.get_info().backend,
        SIZE.0,
        SIZE.1
    );
    println!(
        "{:>8} {:>8} {:>10} {:>10} {:>8}",
        "atoms", "bonds", "open, ms", "frame, ms", "fps"
    );

    for edge in [10, 22, 46, 100] {
        let text = cubic_lattice(edge);
        let mut viewer = Viewer::new();
        let mut renderer = SceneRenderer::new(&adapter, &device);

        let start = Instant::now();
        viewer.open("lattice", Box::new(Cursor::new(text.into_bytes())));
        let aspect = SIZE.0 as f32 / SIZE.1 as f32;
        viewer.sync(&mut renderer, &device, &queue, aspect);
        let open = start.elapsed().as_secs_f64() * 1e3;

        let start = Instant::now();
        for _ in 0..FRAMES {
            viewer.camera.rotate(0.02, 0.01);
            let options = viewer.render_options(0.0, [24, 26, 32]);
            renderer.render(&device, &queue, &viewer.camera, SIZE, &options);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
        let frame = start.elapsed().as_secs_f64() * 1e3 / f64::from(FRAMES);
        println!(
            "{:>8} {:>8} {open:>10.0} {frame:>10.1} {:>8.0}",
            viewer.num_atoms(),
            viewer.num_bonds(),
            1e3 / frame
        );
    }
}

/// Carbon atoms on a cubic grid with a bond between neighbours.
fn cubic_lattice(edge: usize) -> String {
    let mut text = format!("{}\nlattice\n", edge * edge * edge);
    for x in 0..edge {
        for y in 0..edge {
            for z in 0..edge {
                let [x, y, z] = [x, y, z].map(|i| i as f32 * 1.5);
                writeln!(text, "C {x:.3} {y:.3} {z:.3}").unwrap();
            }
        }
    }
    text
}
