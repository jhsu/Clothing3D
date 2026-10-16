//! Draws drape viewports with wgpu. Each viewport renders into its own
//! offscreen texture (multisampled, with depth), shown as an egui image.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use clothes3d_sim::glam::Vec3;
use eframe::egui::{Color32, Rgba, TextureId};
use eframe::egui_wgpu::{RenderState, wgpu};

use super::body;
use super::camera::OrbitCamera;

const SAMPLES: u32 = 4;
/// Plain 8-bit like egui's own textures: egui reads texels as already
/// gamma-encoded, so the shader encodes its linear colors itself.
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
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
    pub fn new(pos: Vec3, normal: Vec3, color: Color32) -> Self {
        Self { pos: pos.into(), normal: normal.into(), color: Rgba::from(color).to_array() }
    }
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

/// Background behind the form: a shade darker than the paper.
pub const STAGE: Color32 = Color32::from_rgb(0xEC, 0xEB, 0xE7);
const FLOOR: Color32 = Color32::from_rgb(0xE2, 0xE0, 0xDB);
const FORM: Color32 = Color32::from_rgb(0xE2, 0xDF, 0xD9);

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}

/// A viewport's offscreen render target.
struct Target {
    size: [u32; 2],
    msaa: wgpu::TextureView,
    resolved: wgpu::Texture,
    resolved_view: wgpu::TextureView,
    depth: wgpu::TextureView,
    texture_id: TextureId,
}

pub struct DrapeRenderer {
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    form: GpuMesh,
    /// Per-frame geometry; grown as needed.
    scene_vertices: wgpu::Buffer,
    scene_indices: wgpu::Buffer,
    targets: HashMap<usize, Target>,
}

impl DrapeRenderer {
    pub fn new(rs: &RenderState) -> Self {
        let device = &rs.device;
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
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("drape uniforms"),
            size: size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("drape uniforms"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() }],
        });
        Self {
            pipeline,
            uniforms,
            bind_group,
            form: upload_mesh(rs, &form_vertices()),
            scene_vertices: buffer(device, 1 << 16, wgpu::BufferUsages::VERTEX),
            scene_indices: buffer(device, 1 << 16, wgpu::BufferUsages::INDEX),
            targets: HashMap::new(),
        }
    }

    /// Render viewport `key` at `size` pixels and return its texture.
    pub fn render(&mut self, rs: &RenderState, key: usize, size: [u32; 2], camera: &OrbitCamera, scene: &Scene) -> TextureId {
        let size = [size[0].clamp(1, 8192), size[1].clamp(1, 8192)];
        let stale = self.targets.get(&key).is_none_or(|t| t.size != size);
        if stale {
            let old = self.targets.remove(&key).map(|t| t.texture_id);
            self.targets.insert(key, Target::new(rs, size, old));
        }
        let target = &self.targets[&key];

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
        rs.queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        let count = scene.indices.len() as u32;
        if count > 0 {
            let vbytes: &[u8] = bytemuck::cast_slice(&scene.vertices);
            let ibytes: &[u8] = bytemuck::cast_slice(&scene.indices);
            if self.scene_vertices.size() < vbytes.len() as u64 {
                self.scene_vertices = buffer(&rs.device, vbytes.len() as u64 * 2, wgpu::BufferUsages::VERTEX);
            }
            if self.scene_indices.size() < ibytes.len() as u64 {
                self.scene_indices = buffer(&rs.device, ibytes.len() as u64 * 2, wgpu::BufferUsages::INDEX);
            }
            rs.queue.write_buffer(&self.scene_vertices, 0, vbytes);
            rs.queue.write_buffer(&self.scene_indices, 0, ibytes);
        }

        let mut encoder = rs.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("drape") });
        {
            // Gamma-encoded, like everything stored in the target.
            let clear = STAGE.to_normalized_gamma_f32();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("drape"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.msaa,
                    depth_slice: None,
                    resolve_target: Some(&target.resolved_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: clear[0].into(),
                            g: clear[1].into(),
                            b: clear[2].into(),
                            a: 1.0,
                        }),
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
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.form.vertices.slice(..));
            pass.set_index_buffer(self.form.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.form.count, 0, 0..1);
            if count > 0 {
                pass.set_vertex_buffer(0, self.scene_vertices.slice(..));
                pass.set_index_buffer(self.scene_indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..count, 0, 0..1);
            }
        }
        rs.queue.submit([encoder.finish()]);
        target.texture_id
    }

    /// Drop the targets of viewports `keep` says are gone.
    pub fn retain(&mut self, rs: &RenderState, keep: impl Fn(usize) -> bool) {
        let gone: Vec<usize> = self.targets.keys().copied().filter(|&k| !keep(k)).collect();
        for key in gone {
            if let Some(t) = self.targets.remove(&key) {
                rs.renderer.write().free_texture(&t.texture_id);
                t.resolved.destroy();
            }
        }
    }
}

impl Target {
    /// Textures for `size`, reusing egui texture `id` if given.
    fn new(rs: &RenderState, size: [u32; 2], id: Option<TextureId>) -> Self {
        let device = &rs.device;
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
        let mut renderer = rs.renderer.write();
        let texture_id = match id {
            Some(id) => {
                renderer.update_egui_texture_from_wgpu_texture(device, &resolved_view, wgpu::FilterMode::Linear, id);
                id
            }
            None => renderer.register_native_texture(device, &resolved_view, wgpu::FilterMode::Linear),
        };
        Self { size, msaa, resolved, resolved_view, depth, texture_id }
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

fn upload_mesh(rs: &RenderState, (vertices, indices): &(Vec<Vertex>, Vec<u32>)) -> GpuMesh {
    let v = buffer(&rs.device, size_of_val(vertices.as_slice()) as u64, wgpu::BufferUsages::VERTEX);
    let i = buffer(&rs.device, size_of_val(indices.as_slice()) as u64, wgpu::BufferUsages::INDEX);
    rs.queue.write_buffer(&v, 0, bytemuck::cast_slice(vertices));
    rs.queue.write_buffer(&i, 0, bytemuck::cast_slice(indices));
    GpuMesh { vertices: v, indices: i, count: indices.len() as u32 }
}

/// The dress form and a floor disc under it.
fn form_vertices() -> (Vec<Vertex>, Vec<u32>) {
    let mesh = body::mesh();
    let mut vertices: Vec<Vertex> =
        mesh.positions.iter().zip(&mesh.normals).map(|(&p, &n)| Vertex::new(p, n, FORM)).collect();
    let mut indices = mesh.indices;
    let center = vertices.len() as u32;
    vertices.push(Vertex::new(Vec3::ZERO, Vec3::Y, FLOOR));
    const AROUND: u32 = 64;
    for i in 0..AROUND {
        let a = std::f32::consts::TAU * i as f32 / AROUND as f32;
        vertices.push(Vertex::new(Vec3::new(a.cos() * 0.6, 0.0, a.sin() * 0.6), Vec3::Y, FLOOR));
        indices.extend([center, center + 1 + i, center + 1 + (i + 1) % AROUND]);
    }
    (vertices, indices)
}
