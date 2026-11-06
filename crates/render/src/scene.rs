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
/// Sides of the arrow mesh.
const ARROW_SEGMENTS: usize = 16;
/// Atoms that move less than this fraction of the most moving one get no arrow.
const MIN_ARROW: f32 = 0.05;

const ATOM_POSITION_ATTRIBUTES: [wgpu::VertexAttribute; 1] =
    wgpu::vertex_attr_array![0 => Float32x3];
const ATOM_STYLE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![1 => Float32, 2 => Unorm8x4];
const ATOM_MODE_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![3 => Float32x3];
const BOND_END_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
const BOND_COLOR_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![2 => Unorm8x4, 3 => Unorm8x4];
const BOND_MODE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![4 => Float32x3, 5 => Float32x3];
const BOND_SHAPE_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![6 => Float32x2];
const ARROW_VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x3];
const ARROW_INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![2 => Float32x3, 3 => Float32x3];

/// How to draw a frame, beyond the scene itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderOptions {
    /// sRGB.
    pub background: [u8; 3],
    /// How far along the vibration the atoms are: they are drawn at r + displacement · mode.
    pub displacement: f32,
    /// The length of the arrow of the atom that moves most, in angstroms; `None` hides arrows.
    pub arrow_length: Option<f32>,
    /// Bonds longer than this, in angstroms, are not drawn.
    pub max_bond_length: Option<f32>,
}

impl RenderOptions {
    pub fn new(background: [u8; 3]) -> Self {
        Self {
            background,
            displacement: 0.0,
            arrow_length: None,
            max_bond_length: None,
        }
    }
}

/// A normal mode to animate: the geometry it belongs to and how each atom moves.
#[derive(Debug, Clone, Copy)]
pub struct VibrationData<'a> {
    pub positions: &'a [[f32; 3]],
    /// Scaled so that the largest has length one.
    pub mode: &'a [[f32; 3]],
}

/// How a bond is drawn: one tube, two or three thinner ones side by side, or a tube and a dashed
/// one for an aromatic bond.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BondOrder {
    #[default]
    Single,
    Double,
    Triple,
    Aromatic,
}

/// What to draw. `positions`, `radii` and `colors` have one element per atom.
#[derive(Debug, Clone, Copy, Default)]
pub struct SceneData<'a> {
    pub positions: &'a [[f32; 3]],
    pub radii: &'a [f32],
    /// sRGB, alpha is unused.
    pub colors: &'a [[u8; 4]],
    pub bonds: &'a [[u32; 2]],
    pub bond_radius: f32,
    /// One colour for all bonds, sRGB; `None` colours each half as its atom.
    pub bond_color: Option<[u8; 4]>,
    /// One for each bond, or empty to draw every bond as single.
    pub bond_orders: &'a [BondOrder],
}

/// One cylinder of a bond: a multiple bond has several, side by side.
#[derive(Debug, Clone, Copy)]
struct Tube {
    bond: u32,
    /// Across the bond, in angstroms, in the plane of a neighbouring atom.
    offset: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    displacement: f32,
    max_bond_length: f32,
    _padding: [f32; 2],
    arrow: [f32; 4],
    arrow_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ArrowVertex {
    ring: [f32; 2],
    /// Indices into the heights, radii and normals of the shader.
    picks: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ArrowInstance {
    start: [f32; 3],
    mode: [f32; 3],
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

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TubeShape {
    radius: f32,
    /// The length of a dash and a gap, in angstroms; zero for a solid tube.
    dash: f32,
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
    tubes: Vec<Tube>,
    /// The bonded atoms of each atom, to lay multiple bonds in the plane of their neighbours.
    neighbors: Vec<Vec<u32>>,
    bond_ends: wgpu::Buffer,
    bond_colors: wgpu::Buffer,
    tube_shapes: wgpu::Buffer,
    vibration: Option<VibrationBuffers>,
}

/// A mode, once on the GPU: animating it only changes one number in the uniforms.
struct VibrationBuffers {
    atom_modes: wgpu::Buffer,
    bond_modes: wgpu::Buffer,
    arrows: wgpu::Buffer,
    arrow_count: u32,
}

struct Pipelines {
    spheres: wgpu::RenderPipeline,
    vibrating_spheres: wgpu::RenderPipeline,
    bonds: wgpu::RenderPipeline,
    vibrating_bonds: wgpu::RenderPipeline,
    arrows: wgpu::RenderPipeline,
}

pub struct SceneRenderer {
    pipelines: Pipelines,
    arrow_mesh: wgpu::Buffer,
    arrow_mesh_vertices: u32,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    sample_count: u32,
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
                let topology = if vs == "vs_arrow" {
                    wgpu::PrimitiveTopology::TriangleList
                } else {
                    wgpu::PrimitiveTopology::TriangleStrip
                };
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
                        topology,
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

        let instance_layout = |stride: usize, attributes| {
            Some(wgpu::VertexBufferLayout {
                array_stride: stride as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes,
            })
        };
        let atom_positions = instance_layout(size_of::<[f32; 3]>(), &ATOM_POSITION_ATTRIBUTES);
        let atom_styles = instance_layout(size_of::<AtomStyle>(), &ATOM_STYLE_ATTRIBUTES);
        let atom_modes = instance_layout(size_of::<[f32; 3]>(), &ATOM_MODE_ATTRIBUTES);
        let bond_ends = instance_layout(size_of::<BondEnds>(), &BOND_END_ATTRIBUTES);
        let bond_colors = instance_layout(size_of::<BondColors>(), &BOND_COLOR_ATTRIBUTES);
        let bond_modes = instance_layout(size_of::<BondEnds>(), &BOND_MODE_ATTRIBUTES);
        let tube_shapes = instance_layout(size_of::<TubeShape>(), &BOND_SHAPE_ATTRIBUTES);
        // Drawing the back of the box keeps bonds visible with the camera inside it.
        let bond_cull = Some(wgpu::Face::Front);
        let pipelines = Pipelines {
            spheres: pipeline(
                "spheres",
                "vs_sphere",
                "fs_sphere",
                &[atom_positions.clone(), atom_styles.clone()],
                None,
            ),
            vibrating_spheres: pipeline(
                "vibrating spheres",
                "vs_sphere_vibrating",
                "fs_sphere",
                &[atom_positions, atom_styles, atom_modes],
                None,
            ),
            bonds: pipeline(
                "bonds",
                "vs_bond",
                "fs_bond",
                &[bond_ends.clone(), bond_colors.clone(), tube_shapes.clone()],
                bond_cull,
            ),
            vibrating_bonds: pipeline(
                "vibrating bonds",
                "vs_bond_vibrating",
                "fs_bond",
                &[bond_ends, bond_colors, tube_shapes, bond_modes],
                bond_cull,
            ),
            arrows: pipeline(
                "arrows",
                "vs_arrow",
                "fs_arrow",
                &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<ArrowVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &ARROW_VERTEX_ATTRIBUTES,
                    }),
                    instance_layout(size_of::<ArrowInstance>(), &ARROW_INSTANCE_ATTRIBUTES),
                ],
                None,
            ),
        };
        let mesh = arrow_mesh();
        let arrow_mesh = device.create_buffer_init(&BufferInitDescriptor {
            label: Some("arrow mesh"),
            contents: bytemuck::cast_slice(&mesh),
            usage: wgpu::BufferUsages::VERTEX,
        });

        Self {
            pipelines,
            arrow_mesh,
            arrow_mesh_vertices: mesh.len() as u32,
            uniform_buffer,
            bind_group,
            sample_count,
            scene: None,
            target: None,
        }
    }

    /// Replaces the scene.
    pub fn set_scene(&mut self, device: &wgpu::Device, data: SceneData<'_>) {
        assert_eq!(data.positions.len(), data.radii.len());
        assert_eq!(data.positions.len(), data.colors.len());
        assert!(data.bond_orders.is_empty() || data.bond_orders.len() == data.bonds.len());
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
        let (tubes, shapes) = tubes(&data);
        let bond_colors: Vec<_> = tubes
            .iter()
            .map(|tube| {
                let [a, b] = data.bonds[tube.bond as usize];
                match data.bond_color {
                    Some(color) => BondColors { a: color, b: color },
                    None => BondColors {
                        a: data.colors[a as usize],
                        b: data.colors[b as usize],
                    },
                }
            })
            .collect();
        let mut neighbors = vec![Vec::new(); data.positions.len()];
        for &[a, b] in data.bonds {
            neighbors[a as usize].push(b);
            neighbors[b as usize].push(a);
        }
        let bond_ends = tube_ends(&tubes, data.bonds, &neighbors, data.positions);
        // A buffer may not be empty.
        let or_one = |bytes: &[u8], size: usize| -> Vec<u8> {
            if bytes.is_empty() {
                vec![0; size]
            } else {
                bytes.to_vec()
            }
        };

        self.scene = Some(SceneBuffers {
            atoms: data.positions.len() as u32,
            positions: vertex_buffer("atom positions", bytemuck::cast_slice(data.positions)),
            styles: vertex_buffer("atom styles", bytemuck::cast_slice(&styles)),
            bonds: data.bonds.to_vec(),
            tubes,
            neighbors,
            bond_ends: vertex_buffer(
                "bond ends",
                &or_one(bytemuck::cast_slice(&bond_ends), size_of::<BondEnds>()),
            ),
            bond_colors: vertex_buffer(
                "bond colours",
                &or_one(bytemuck::cast_slice(&bond_colors), size_of::<BondColors>()),
            ),
            tube_shapes: vertex_buffer(
                "tube shapes",
                &or_one(bytemuck::cast_slice(&shapes), size_of::<TubeShape>()),
            ),
            vibration: None,
        });
    }

    /// Shows a normal mode of the current scene, or no mode. A new scene starts with none.
    pub fn set_vibration(&mut self, device: &wgpu::Device, data: Option<VibrationData<'_>>) {
        let Some(scene) = &mut self.scene else {
            return;
        };
        let Some(data) = data else {
            scene.vibration = None;
            return;
        };
        assert_eq!(data.mode.len(), scene.atoms as usize);
        assert_eq!(data.positions.len(), scene.atoms as usize);

        let buffer = |label, contents: &[u8]| {
            device.create_buffer_init(&BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::VERTEX,
            })
        };
        let bond_modes: Vec<BondEnds> = scene
            .tubes
            .iter()
            .map(|tube| {
                let [a, b] = scene.bonds[tube.bond as usize];
                BondEnds {
                    a: data.mode[a as usize],
                    b: data.mode[b as usize],
                }
            })
            .collect();
        let arrows: Vec<_> = data
            .positions
            .iter()
            .zip(data.mode)
            .filter(|(_, m)| m[0] * m[0] + m[1] * m[1] + m[2] * m[2] > MIN_ARROW * MIN_ARROW)
            .map(|(&start, &mode)| ArrowInstance { start, mode })
            .collect();
        // A buffer may not be empty.
        let arrow_bytes: &[u8] = if arrows.is_empty() {
            &[0; size_of::<ArrowInstance>()]
        } else {
            bytemuck::cast_slice(&arrows)
        };
        let bond_bytes: &[u8] = if bond_modes.is_empty() {
            &[0; size_of::<BondEnds>()]
        } else {
            bytemuck::cast_slice(&bond_modes)
        };
        scene.vibration = Some(VibrationBuffers {
            atom_modes: buffer("atom modes", bytemuck::cast_slice(data.mode)),
            bond_modes: buffer("bond modes", bond_bytes),
            arrows: buffer("arrows", arrow_bytes),
            arrow_count: arrows.len() as u32,
        });
    }

    /// Moves the atoms of the current scene, as when changing a frame.
    pub fn update_positions(&mut self, queue: &wgpu::Queue, positions: &[[f32; 3]]) {
        let Some(scene) = &self.scene else {
            return;
        };
        assert_eq!(positions.len(), scene.atoms as usize);
        queue.write_buffer(&scene.positions, 0, bytemuck::cast_slice(positions));
        let ends = tube_ends(&scene.tubes, &scene.bonds, &scene.neighbors, positions);
        queue.write_buffer(&scene.bond_ends, 0, bytemuck::cast_slice(&ends));
    }

    /// Draws into the internal texture of the given size.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &OrbitCamera,
        size: (u32, u32),
        options: &RenderOptions,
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
                displacement: options.displacement,
                max_bond_length: options.max_bond_length.unwrap_or(0.0),
                _padding: [0.0; 2],
                arrow: arrow_shape(options.arrow_length.unwrap_or(0.0)),
                arrow_color: ARROW_COLOR,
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
                        load: wgpu::LoadOp::Clear(clear_color(options.background)),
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
                let pipelines = &self.pipelines;
                let vibration = scene.vibration.as_ref();
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, scene.positions.slice(..));
                pass.set_vertex_buffer(1, scene.styles.slice(..));
                match vibration {
                    Some(vibration) => {
                        pass.set_pipeline(&pipelines.vibrating_spheres);
                        pass.set_vertex_buffer(2, vibration.atom_modes.slice(..));
                    }
                    None => pass.set_pipeline(&pipelines.spheres),
                }
                pass.draw(0..SPHERE_VERTICES, 0..scene.atoms);

                if !scene.tubes.is_empty() {
                    pass.set_vertex_buffer(0, scene.bond_ends.slice(..));
                    pass.set_vertex_buffer(1, scene.bond_colors.slice(..));
                    pass.set_vertex_buffer(2, scene.tube_shapes.slice(..));
                    match vibration {
                        Some(vibration) => {
                            pass.set_pipeline(&pipelines.vibrating_bonds);
                            pass.set_vertex_buffer(3, vibration.bond_modes.slice(..));
                        }
                        None => pass.set_pipeline(&pipelines.bonds),
                    }
                    pass.draw(0..BOND_VERTICES, 0..scene.tubes.len() as u32);
                }

                if let (Some(vibration), Some(_)) = (vibration, options.arrow_length)
                    && vibration.arrow_count > 0
                {
                    pass.set_pipeline(&pipelines.arrows);
                    pass.set_vertex_buffer(0, self.arrow_mesh.slice(..));
                    pass.set_vertex_buffer(1, vibration.arrows.slice(..));
                    pass.draw(0..self.arrow_mesh_vertices, 0..vibration.arrow_count);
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

/// sRGB.
const ARROW_COLOR: [f32; 4] = [1.0, 0.78, 0.2, 1.0];

/// Shaft radius, head radius and head length for arrows whose longest is `length` long.
fn arrow_shape(length: f32) -> [f32; 4] {
    [0.05, 0.13, 0.32, length]
}

/// A unit arrow along +z as a triangle list: shaft, its base, the underside of the head, the cone.
fn arrow_mesh() -> Vec<ArrowVertex> {
    // Heights, radii and normals as the shader numbers them.
    const BASE: f32 = 0.0;
    const SHAFT_END: f32 = 1.0;
    const TIP: f32 = 2.0;
    const AXIS: f32 = 0.0;
    const SHAFT: f32 = 1.0;
    const HEAD: f32 = 2.0;
    const RADIAL: f32 = 0.0;
    const DOWN: f32 = 1.0;
    const CONE: f32 = 2.0;

    let ring = |angle: f32| [angle.cos(), angle.sin()];
    let vertex = |ring, height, radius, normal| ArrowVertex {
        ring,
        picks: [height, radius, normal],
    };
    let mut mesh = Vec::new();
    for k in 0..ARROW_SEGMENTS {
        let step = std::f32::consts::TAU / ARROW_SEGMENTS as f32;
        let (a, b, middle) = (
            ring(k as f32 * step),
            ring((k + 1) as f32 * step),
            ring((k as f32 + 0.5) * step),
        );
        let center = [0.0, 0.0];
        mesh.extend([
            vertex(a, BASE, SHAFT, RADIAL),
            vertex(b, BASE, SHAFT, RADIAL),
            vertex(b, SHAFT_END, SHAFT, RADIAL),
            vertex(a, BASE, SHAFT, RADIAL),
            vertex(b, SHAFT_END, SHAFT, RADIAL),
            vertex(a, SHAFT_END, SHAFT, RADIAL),
            vertex(center, BASE, AXIS, DOWN),
            vertex(b, BASE, SHAFT, DOWN),
            vertex(a, BASE, SHAFT, DOWN),
            vertex(center, SHAFT_END, AXIS, DOWN),
            vertex(b, SHAFT_END, HEAD, DOWN),
            vertex(a, SHAFT_END, HEAD, DOWN),
            vertex(a, SHAFT_END, HEAD, CONE),
            vertex(b, SHAFT_END, HEAD, CONE),
            vertex(middle, TIP, AXIS, CONE),
        ]);
    }
    mesh
}

/// The tubes of each bond, with their shapes. A multiple bond gets thinner tubes, so that it is
/// about as wide as a single one.
fn tubes(data: &SceneData<'_>) -> (Vec<Tube>, Vec<TubeShape>) {
    let r = data.bond_radius;
    let mut tubes = Vec::with_capacity(data.bonds.len());
    let mut shapes = Vec::with_capacity(data.bonds.len());
    let solid = |radius| TubeShape { radius, dash: 0.0 };
    for bond in 0..data.bonds.len() {
        let order = data.bond_orders.get(bond).copied().unwrap_or_default();
        let parts: &[(f32, TubeShape)] = match order {
            BondOrder::Single => &[(0.0, solid(r))],
            BondOrder::Double => &[(-r, solid(0.6 * r)), (r, solid(0.6 * r))],
            BondOrder::Triple => &[
                (-1.3 * r, solid(0.45 * r)),
                (0.0, solid(0.45 * r)),
                (1.3 * r, solid(0.45 * r)),
            ],
            // The dashed tube goes toward the neighbour, which is inside a ring.
            BondOrder::Aromatic => &[
                (-0.9 * r, solid(0.7 * r)),
                (
                    1.1 * r,
                    TubeShape {
                        radius: 0.45 * r,
                        dash: 0.22,
                    },
                ),
            ],
        };
        for &(offset, shape) in parts {
            tubes.push(Tube {
                bond: bond as u32,
                offset,
            });
            shapes.push(shape);
        }
    }
    (tubes, shapes)
}

/// The ends of each tube: those of its bond, moved across it for the tubes of a multiple bond.
fn tube_ends(
    tubes: &[Tube],
    bonds: &[[u32; 2]],
    neighbors: &[Vec<u32>],
    positions: &[[f32; 3]],
) -> Vec<BondEnds> {
    let at = |i: u32| glam::Vec3::from(positions[i as usize]);
    let mut across = (u32::MAX, glam::Vec3::ZERO);
    tubes
        .iter()
        .map(|tube| {
            let [a, b] = bonds[tube.bond as usize];
            if tube.offset == 0.0 {
                return BondEnds {
                    a: positions[a as usize],
                    b: positions[b as usize],
                };
            }
            // The tubes of a bond come one after another: work the direction out once.
            if across.0 != tube.bond {
                across = (tube.bond, side_of(at(a), at(b), a, b, neighbors, at));
            }
            let shift = across.1 * tube.offset;
            BondEnds {
                a: (at(a) + shift).into(),
                b: (at(b) + shift).into(),
            }
        })
        .collect()
}

/// A unit vector across the bond from `a` to `b`, in the plane of a neighbouring atom and toward
/// it; any perpendicular one for a bond without neighbours off its line.
fn side_of(
    pa: glam::Vec3,
    pb: glam::Vec3,
    a: u32,
    b: u32,
    neighbors: &[Vec<u32>],
    at: impl Fn(u32) -> glam::Vec3,
) -> glam::Vec3 {
    let axis = (pb - pa).normalize_or_zero();
    let candidates = neighbors[a as usize]
        .iter()
        .filter(|&&n| n != b)
        .map(|&n| at(n) - pa)
        .chain(
            neighbors[b as usize]
                .iter()
                .filter(|&&n| n != a)
                .map(|&n| at(n) - pb),
        );
    for to in candidates {
        let side = to - axis * to.dot(axis);
        if side.length_squared() > 1e-4 {
            return side.normalize();
        }
    }
    axis.any_orthonormal_vector()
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
