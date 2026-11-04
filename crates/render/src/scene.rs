use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use wgpu::util::{BufferInitDescriptor, DeviceExt};

use crate::OrbitCamera;

/// The format of the texture the scene is drawn into. Not an sRGB format: the shader encodes colours
/// itself, because egui takes the texels of a texture as already encoded.
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub const MAX_SAMPLE_COUNT: u32 = 4;

const SPHERE_VERTICES: u32 = 4;
const BOND_VERTICES: u32 = 14;

const ATOM_POSITION_ATTRIBUTES: [wgpu::VertexAttribute; 1] =
    wgpu::vertex_attr_array![0 => Float32x3];
const ATOM_STYLE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![1 => Float32, 2 => Unorm8x4];
const BOND_END_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
const BOND_COLOR_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![2 => Unorm8x4, 3 => Unorm8x4];

/// What to draw. All slices but `bonds` have one element per atom.
#[derive(Debug, Clone, Copy)]
pub struct SceneData<'a> {
    pub positions: &'a [[f32; 3]],
    pub radii: &'a [f32],
    /// sRGB, alpha is unused.
    pub colors: &'a [[u8; 4]],
    pub bonds: &'a [[u32; 2]],
    pub bond_radius: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    bond_radius: f32,
    _padding: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AtomStyle {
    radius: f32,
    color: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BondEnds {
    a: [f32; 3],
    b: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BondColors {
    a: [u8; 4],
    b: [u8; 4],
}

struct Target {
    size: (u32, u32),
    resolved: wgpu::Texture,
    resolved_view: wgpu::TextureView,
    multisampled_view: Option<wgpu::TextureView>,
    depth_view: wgpu::TextureView,
}

/// Buffers of the current scene. Changing a frame rewrites only the position buffers.
struct SceneBuffers {
    atoms: u32,
    positions: wgpu::Buffer,
    styles: wgpu::Buffer,
    bonds: Vec<[u32; 2]>,
    bond_ends: wgpu::Buffer,
    bond_colors: wgpu::Buffer,
}

pub struct SceneRenderer {
    sphere_pipeline: wgpu::RenderPipeline,
    bond_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    sample_count: u32,
    bond_radius: f32,
    scene: Option<SceneBuffers>,
    target: Option<Target>,
}

impl SceneRenderer {
    /// `adapter` decides how much multisampling the device can do.
    pub fn new(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Self {
        let sample_count = supported_sample_count(adapter);
        let shader = device.create_shader_module(wgpu::include_wgsl!("impostors.wgsl"));

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline =
            |label, vs, fs, buffers: &[Option<wgpu::VertexBufferLayout<'_>>], cull_mode| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some(vs),
                        compilation_options: Default::default(),
                        buffers,
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleStrip,
                        cull_mode,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Less),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: sample_count,
                        mask: !0,
                        alpha_to_coverage_enabled: sample_count > 1,
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(fs),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: TARGET_FORMAT,
                            blend: None,
                            // Alpha only carries coverage; the texture itself stays opaque.
                            write_mask: wgpu::ColorWrites::COLOR,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };

        let instance_layout = |stride: usize, attributes| wgpu::VertexBufferLayout {
            array_stride: stride as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes,
        };
        let sphere_pipeline = pipeline(
            "spheres",
            "vs_sphere",
            "fs_sphere",
            &[
                Some(instance_layout(
                    size_of::<[f32; 3]>(),
                    &ATOM_POSITION_ATTRIBUTES,
                )),
                Some(instance_layout(
                    size_of::<AtomStyle>(),
                    &ATOM_STYLE_ATTRIBUTES,
                )),
            ],
            None,
        );
        // Drawing the back of the box keeps bonds visible with the camera inside it.
        let bond_pipeline = pipeline(
            "bonds",
            "vs_bond",
            "fs_bond",
            &[
                Some(instance_layout(size_of::<BondEnds>(), &BOND_END_ATTRIBUTES)),
                Some(instance_layout(
                    size_of::<BondColors>(),
                    &BOND_COLOR_ATTRIBUTES,
                )),
            ],
            Some(wgpu::Face::Front),
        );

        Self {
            sphere_pipeline,
            bond_pipeline,
            uniform_buffer,
            bind_group,
            sample_count,
            bond_radius: 0.0,
            scene: None,
            target: None,
        }
    }

    /// Replaces the scene.
    pub fn set_scene(&mut self, device: &wgpu::Device, data: SceneData<'_>) {
        assert_eq!(data.positions.len(), data.radii.len());
        assert_eq!(data.positions.len(), data.colors.len());
        self.bond_radius = data.bond_radius;
        if data.positions.is_empty() {
            self.scene = None;
            return;
        }

        let vertex_buffer = |label, contents: &[u8]| {
            device.create_buffer_init(&BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            })
        };
        let styles: Vec<_> = data
            .radii
            .iter()
            .zip(data.colors)
            .map(|(&radius, &color)| AtomStyle { radius, color })
            .collect();
        let bond_colors: Vec<_> = data
            .bonds
            .iter()
            .map(|&[a, b]| BondColors {
                a: data.colors[a as usize],
                b: data.colors[b as usize],
            })
            .collect();
        let bond_ends = bond_ends(data.bonds, data.positions);

        self.scene = Some(SceneBuffers {
            atoms: data.positions.len() as u32,
            positions: vertex_buffer("atom positions", bytemuck::cast_slice(data.positions)),
            styles: vertex_buffer("atom styles", bytemuck::cast_slice(&styles)),
            bonds: data.bonds.to_vec(),
            bond_ends: vertex_buffer("bond ends", bytemuck::cast_slice(&bond_ends)),
            bond_colors: vertex_buffer("bond colours", bytemuck::cast_slice(&bond_colors)),
        });
    }

    /// Moves the atoms of the current scene, as when changing a frame.
    pub fn update_positions(&mut self, queue: &wgpu::Queue, positions: &[[f32; 3]]) {
        let Some(scene) = &self.scene else {
            return;
        };
        assert_eq!(positions.len(), scene.atoms as usize);
        queue.write_buffer(&scene.positions, 0, bytemuck::cast_slice(positions));
        let ends = bond_ends(&scene.bonds, positions);
        queue.write_buffer(&scene.bond_ends, 0, bytemuck::cast_slice(&ends));
    }

    /// Draws into the internal texture of the given size, sRGB `background` behind the scene.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &OrbitCamera,
        size: (u32, u32),
        background: [u8; 3],
    ) {
        let size = clamp_size(size, device.limits().max_texture_dimension_2d);
        if self
            .target
            .as_ref()
            .is_none_or(|target| target.size != size)
        {
            self.target = Some(Target::new(device, size, self.sample_count));
        }
        let target = self.target.as_ref().expect("created above");

        let aspect = size.0 as f32 / size.1 as f32;
        queue.write_buffer(
            &self.uniform_buffer,
            0,
            bytemuck::bytes_of(&Uniforms {
                view: mat4_to_array(camera.view()),
                projection: mat4_to_array(camera.projection(aspect)),
                bond_radius: self.bond_radius,
                _padding: [0.0; 3],
            }),
        );

        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let (view, resolve_target) = match &target.multisampled_view {
                Some(multisampled) => (multisampled, Some(&target.resolved_view)),
                None => (&target.resolved_view, None),
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color(background)),
                        store: if resolve_target.is_some() {
                            wgpu::StoreOp::Discard
                        } else {
                            wgpu::StoreOp::Store
                        },
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &target.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some(scene) = &self.scene {
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_pipeline(&self.sphere_pipeline);
                pass.set_vertex_buffer(0, scene.positions.slice(..));
                pass.set_vertex_buffer(1, scene.styles.slice(..));
                pass.draw(0..SPHERE_VERTICES, 0..scene.atoms);
                if !scene.bonds.is_empty() {
                    pass.set_pipeline(&self.bond_pipeline);
                    pass.set_vertex_buffer(0, scene.bond_ends.slice(..));
                    pass.set_vertex_buffer(1, scene.bond_colors.slice(..));
                    pass.draw(0..BOND_VERTICES, 0..scene.bonds.len() as u32);
                }
            }
        }
        queue.submit([encoder.finish()]);
    }

    /// The texture of the last `render`, usable as a shader resource or a copy source.
    pub fn texture(&self) -> Option<&wgpu::Texture> {
        self.target.as_ref().map(|target| &target.resolved)
    }

    pub fn texture_view(&self) -> Option<&wgpu::TextureView> {
        self.target.as_ref().map(|target| &target.resolved_view)
    }
}

impl Target {
    fn new(device: &wgpu::Device, size: (u32, u32), sample_count: u32) -> Self {
        let texture = |label, format, sample_count, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let resolved = texture(
            "scene",
            TARGET_FORMAT,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let multisampled_view = (sample_count > 1).then(|| {
            texture(
                "scene multisampled",
                TARGET_FORMAT,
                sample_count,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            )
            .create_view(&Default::default())
        });
        let depth = texture(
            "scene depth",
            DEPTH_FORMAT,
            sample_count,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        Self {
            size,
            resolved_view: resolved.create_view(&Default::default()),
            resolved,
            multisampled_view,
            depth_view: depth.create_view(&Default::default()),
        }
    }
}

fn supported_sample_count(adapter: &wgpu::Adapter) -> u32 {
    let supports = |format: wgpu::TextureFormat| {
        adapter
            .get_texture_format_features(format)
            .flags
            .sample_count_supported(MAX_SAMPLE_COUNT)
    };
    if supports(TARGET_FORMAT) && supports(DEPTH_FORMAT) {
        MAX_SAMPLE_COUNT
    } else {
        1
    }
}

fn bond_ends(bonds: &[[u32; 2]], positions: &[[f32; 3]]) -> Vec<BondEnds> {
    bonds
        .iter()
        .map(|&[a, b]| BondEnds {
            a: positions[a as usize],
            b: positions[b as usize],
        })
        .collect()
}

fn clamp_size(size: (u32, u32), max: u32) -> (u32, u32) {
    (size.0.clamp(1, max), size.1.clamp(1, max))
}

fn mat4_to_array(matrix: Mat4) -> [[f32; 4]; 4] {
    matrix.to_cols_array_2d()
}

fn clear_color([r, g, b]: [u8; 3]) -> wgpu::Color {
    let unit = |c: u8| f64::from(c) / 255.0;
    wgpu::Color {
        r: unit(r),
        g: unit(g),
        b: unit(b),
        a: 1.0,
    }
}
