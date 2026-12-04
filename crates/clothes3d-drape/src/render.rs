//! Draws drape viewports with wgpu. Each viewport renders into its own
//! offscreen texture (multisampled, with depth) that the UI then places.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use clothes3d_sim::glam::Vec3;

use super::body;
use super::camera::OrbitCamera;

const SAMPLES: u32 = 4;
/// Plain 8-bit, holding gamma-encoded colors: the shader encodes its linear
/// colors itself, so a UI that treats texels as already encoded (egui) can
/// show the texture as is.
pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

const SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    light: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
};
struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
};

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip = u.view_proj * vec4<f32>(v.pos, 1.0);
    out.world = v.pos;
    out.normal = v.normal;
    out.color = v.color;
    return out;
}

fn gamma(linear: vec3<f32>) -> vec3<f32> {
    let lower = linear * 12.92;
    let higher = 1.055 * pow(linear, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(higher, lower, linear < vec3<f32>(0.0031308));
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // A zero normal marks lines drawn flat, such as seams.
    if (length(in.normal) < 0.5) {
        return vec4<f32>(gamma(in.color.rgb), 1.0);
    }
    // Cloth is two-sided: light whichever side faces the viewer.
    var n = normalize(in.normal);
    let to_eye = normalize(u.eye.xyz - in.world);
    if (dot(n, to_eye) < 0.0) {
        n = -n;
    }
    // Soft studio light: mostly ambient, so the paper-white cloth stays
    // light, with a key light and sky term to model the folds.
    let key = max(dot(n, normalize(u.light.xyz)), 0.0);
    let sky = 0.5 + 0.5 * n.y;
    let rim = pow(1.0 - max(dot(n, to_eye), 0.0), 3.0);
    let shade = 0.52 + 0.14 * sky + 0.36 * key - 0.06 * rim;
    return vec4<f32>(gamma(in.color.rgb * shade), 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    /// Zero for unlit geometry.
    pub normal: [f32; 3],
    /// Linear RGBA.
    pub color: [f32; 4],
}

impl Vertex {
    /// `color` is linear RGBA (see [`linear`]).
    pub fn new(pos: Vec3, normal: Vec3, color: [f32; 4]) -> Self {
        Self { pos: pos.into(), normal: normal.into(), color }
    }
}

/// Linear RGBA of an opaque sRGB color.
pub fn linear([r, g, b]: [u8; 3]) -> [f32; 4] {
    let f = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    [f(r), f(g), f(b), 1.0]
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    light: [f32; 4],
}

/// Triangles to draw on top of the form, rebuilt by the caller each frame.
#[derive(Default)]
pub struct Scene {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

/// Background behind the form (sRGB): a shade darker than the paper.
pub const STAGE: [u8; 3] = [0xEC, 0xEB, 0xE7];
const FLOOR: [u8; 3] = [0xE2, 0xE0, 0xDB];
const FORM: [u8; 3] = [0xE2, 0xDF, 0xD9];

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}

/// A viewport's offscreen render target, with its own uniforms and scene
/// geometry so several viewports can be recorded into one encoder.
struct Target {
    size: [u32; 2],
    msaa: wgpu::TextureView,
    resolved: wgpu::Texture,
    resolved_view: wgpu::TextureView,
    depth: wgpu::TextureView,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Per-frame geometry; grown as needed.
    scene_vertices: wgpu::Buffer,
    scene_indices: wgpu::Buffer,
}

pub struct DrapeRenderer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    form: GpuMesh,
    floor: GpuMesh,
    targets: HashMap<usize, Target>,
    /// Background behind the form; [`STAGE`] unless a host theme changes it.
    pub stage: [u8; 3],
    /// Draw the stand-in dress form (false for bags / free-space draping).
    pub show_form: bool,
}

impl DrapeRenderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("drape shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("drape uniforms"),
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("drape pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("drape pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4],
                })],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: SAMPLES, mask: !0, alpha_to_coverage_enabled: false },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            layout,
            form: upload_mesh(device, queue, &form_vertices()),
            floor: upload_mesh(device, queue, &floor_vertices()),
            targets: HashMap::new(),
            stage: STAGE,
            show_form: true,
        }
    }

    /// Record viewport `key` at `size` pixels into `encoder`. Returns true
    /// when its texture ([`Self::view`]) is new, so a UI holding on to the
    /// old one must pick up the replacement.
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        key: usize,
        size: [u32; 2],
        camera: &OrbitCamera,
        scene: &Scene,
    ) -> bool {
        let size = [size[0].clamp(1, 8192), size[1].clamp(1, 8192)];
        let stale = self.targets.get(&key).is_none_or(|t| t.size != size);
        if stale {
            if let Some(old) = self.targets.insert(key, Target::new(device, &self.layout, size)) {
                old.resolved.destroy();
            }
        }
        let target = self.targets.get_mut(&key).unwrap();

        let eye = camera.eye();
        let forward = (Vec3::from(camera.target) - eye).normalize();
        let right = forward.cross(Vec3::Y).normalize();
        // Key light from above, a little to the left of the viewer.
        let light = (-forward + Vec3::Y * 0.8 - right * 0.4).normalize();
        let uniforms = Uniforms {
            view_proj: camera.view_proj(size[0] as f32 / size[1] as f32).to_cols_array_2d(),
            eye: eye.extend(1.0).into(),
            light: light.extend(0.0).into(),
        };
        queue.write_buffer(&target.uniforms, 0, bytemuck::bytes_of(&uniforms));
        let count = scene.indices.len() as u32;
        if count > 0 {
            let vbytes: &[u8] = bytemuck::cast_slice(&scene.vertices);
            let ibytes: &[u8] = bytemuck::cast_slice(&scene.indices);
            if target.scene_vertices.size() < vbytes.len() as u64 {
                target.scene_vertices = buffer(device, vbytes.len() as u64 * 2, wgpu::BufferUsages::VERTEX);
            }
            if target.scene_indices.size() < ibytes.len() as u64 {
                target.scene_indices = buffer(device, ibytes.len() as u64 * 2, wgpu::BufferUsages::INDEX);
            }
            queue.write_buffer(&target.scene_vertices, 0, vbytes);
            queue.write_buffer(&target.scene_indices, 0, ibytes);
        }

        // Gamma-encoded, like everything stored in the target.
        let clear = self.stage.map(|c| c as f64 / 255.0);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("drape"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.msaa,
                depth_slice: None,
                resolve_target: Some(&target.resolved_view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: clear[0], g: clear[1], b: clear[2], a: 1.0 }),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &target.bind_group, &[]);
        pass.set_vertex_buffer(0, self.floor.vertices.slice(..));
        pass.set_index_buffer(self.floor.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.floor.count, 0, 0..1);
        if self.show_form {
            pass.set_vertex_buffer(0, self.form.vertices.slice(..));
            pass.set_index_buffer(self.form.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.form.count, 0, 0..1);
        }
        if count > 0 {
            pass.set_vertex_buffer(0, target.scene_vertices.slice(..));
            pass.set_index_buffer(target.scene_indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..count, 0, 0..1);
        }
        stale
    }

    /// [`Self::encode`] in an encoder of its own, submitted at once.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: usize,
        size: [u32; 2],
        camera: &OrbitCamera,
        scene: &Scene,
    ) -> bool {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("drape") });
        let fresh = self.encode(device, queue, &mut encoder, key, size, camera, scene);
        queue.submit([encoder.finish()]);
        fresh
    }

    /// Viewport `key`'s picture: [`COLOR_FORMAT`], gamma-encoded, opaque.
    pub fn view(&self, key: usize) -> Option<&wgpu::TextureView> {
        self.targets.get(&key).map(|t| &t.resolved_view)
    }

    /// Drop the targets of viewports `keep` says are gone.
    pub fn retain(&mut self, keep: impl Fn(usize) -> bool) {
        self.targets.retain(|&k, t| {
            let kept = keep(k);
            if !kept {
                t.resolved.destroy();
            }
            kept
        });
    }
}

impl Target {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, size: [u32; 2]) -> Self {
        let texture = |label, format, samples, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let attach = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let msaa = texture("drape msaa", COLOR_FORMAT, SAMPLES, attach).create_view(&Default::default());
        let depth = texture("drape depth", DEPTH_FORMAT, SAMPLES, attach).create_view(&Default::default());
        let resolved = texture("drape", COLOR_FORMAT, 1, attach | wgpu::TextureUsages::TEXTURE_BINDING);
        let resolved_view = resolved.create_view(&Default::default());
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("drape uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("drape uniforms"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() }],
        });
        Self {
            size,
            msaa,
            resolved,
            resolved_view,
            depth,
            uniforms,
            bind_group,
            scene_vertices: buffer(device, 1 << 16, wgpu::BufferUsages::VERTEX),
            scene_indices: buffer(device, 1 << 16, wgpu::BufferUsages::INDEX),
        }
    }
}

fn buffer(device: &wgpu::Device, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("drape geometry"),
        size: size.next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn upload_mesh(device: &wgpu::Device, queue: &wgpu::Queue, (vertices, indices): &(Vec<Vertex>, Vec<u32>)) -> GpuMesh {
    let v = buffer(device, size_of_val(vertices.as_slice()) as u64, wgpu::BufferUsages::VERTEX);
    let i = buffer(device, size_of_val(indices.as_slice()) as u64, wgpu::BufferUsages::INDEX);
    queue.write_buffer(&v, 0, bytemuck::cast_slice(vertices));
    queue.write_buffer(&i, 0, bytemuck::cast_slice(indices));
    GpuMesh { vertices: v, indices: i, count: indices.len() as u32 }
}

/// The dress form mesh.
fn form_vertices() -> (Vec<Vertex>, Vec<u32>) {
    let mesh = body::mesh();
    let form = linear(FORM);
    let vertices: Vec<Vertex> =
        mesh.positions.iter().zip(&mesh.normals).map(|(&p, &n)| Vertex::new(p, n, form)).collect();
    (vertices, mesh.indices)
}

/// The floor disc at y = 0.
fn floor_vertices() -> (Vec<Vertex>, Vec<u32>) {
    let floor = linear(FLOOR);
    let mut vertices = vec![Vertex::new(Vec3::ZERO, Vec3::Y, floor)];
    let mut indices = Vec::new();
    const AROUND: u32 = 64;
    for i in 0..AROUND {
        let a = std::f32::consts::TAU * i as f32 / AROUND as f32;
        vertices.push(Vertex::new(Vec3::new(a.cos() * 0.6, 0.0, a.sin() * 0.6), Vec3::Y, floor));
        indices.extend([0, 1 + i, 1 + (i + 1) % AROUND]);
    }
    (vertices, indices)
}
