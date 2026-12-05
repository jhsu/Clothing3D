//! The compositor: renders each drape viewport into its own texture with the
//! drape renderer, then draws Rune's frame and, at each viewport's effect
//! slot (`El::effect`), copies that texture in. Rune keeps layout, input and
//! everything drawn around and over the slot.

use std::collections::HashMap;

use clothes3d_drape::DrapeRenderer;
use clothes3d_drape::wgpu;
use rune::compose::{Compositor, Frame};

use crate::{DRAPE_MARK, State, scene};

const BLIT: &str = r#"
struct U {
    // Slot rect in the pass's pixels: x, y, w, h.
    rect: vec4f,
    viewport: vec2f,
    // 1: the pass holds linear colors, so decode the texture's sRGB.
    decode: f32,
    _pad: f32,
};
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct V {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> V {
    let c = vec2f(f32(i & 1u), f32((i >> 1u) & 1u));
    let px = u.rect.xy + c * u.rect.zw;
    var o: V;
    o.pos = vec4f(px / u.viewport * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0);
    o.uv = c;
    return o;
}

fn decode(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

@fragment
fn fs(v: V) -> @location(0) vec4f {
    let c = textureSample(tex, samp, v.uv).rgb;
    return vec4f(select(c, decode(c), u.decode > 0.5), 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    rect: [f32; 4],
    target: [f32; 2],
    decode: f32,
    _pad: f32,
}

/// Draws a viewport's texture into its slot, one pipeline per pass format.
struct Blit {
    module: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    sampler: wgpu::Sampler,
    /// Per viewport: uniforms and the bind group over its current texture.
    slots: HashMap<usize, (wgpu::Buffer, wgpu::BindGroup)>,
}

impl Blit {
    fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("drape blit"),
            source: wgpu::ShaderSource::Wgsl(BLIT.into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("drape blit"),
            entries: &[
                entry(0, wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                }),
                entry(1, wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                }),
                entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("drape blit"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("drape blit"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { module, layout, pipeline_layout, pipelines: HashMap::new(), sampler, slots: HashMap::new() }
    }

    fn pipeline(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        self.pipelines.entry(format).or_insert_with(|| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("drape blit"),
                layout: Some(&self.pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &self.module,
                    entry_point: Some("vs"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.module,
                    entry_point: Some("fs"),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        });
    }

    /// Point viewport `key`'s bind group at `view`.
    fn bind(&mut self, device: &wgpu::Device, key: usize, view: &wgpu::TextureView) {
        let uniforms = match self.slots.remove(&key) {
            Some((buffer, _)) => buffer,
            None => device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("drape blit"),
                size: size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("drape blit"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        self.slots.insert(key, (uniforms, group));
    }
}

#[derive(Default)]
pub struct Gfx {
    drape: Option<DrapeRenderer>,
    blit: Option<Blit>,
}

impl Compositor<State> for Gfx {
    fn render(&mut self, f: &mut Frame<'_, State>) {
        let scale = f.rt.env.scale;
        let drape = self.drape.get_or_insert_with(|| {
            let mut r = DrapeRenderer::new(f.device, f.queue);
            r.stage = crate::theme::STAGE;
            r
        });
        let blit = self.blit.get_or_insert_with(|| Blit::new(f.device));

        // Every drape pane on screen, rendered at its drawn size.
        let mut shown = Vec::new();
        let s = &f.rt.state;
        drape.show_form = s.pattern.form == clothes3d_core::model::DrapeForm::DressForm;
        for (vi, cam) in s.layout.drapes() {
            let Some(([_, _, w, h], _)) = f.rt.presented(&crate::drape_key(vi)) else { continue };
            let size = [(w * scale).round() as u32, (h * scale).round() as u32];
            if size[0] == 0 || size[1] == 0 {
                continue;
            }
            let look = scene::Look::new(&s.pattern, s.show_strain, s.sel.piece);
            let scene = scene::build(&s.frame, cam, &look);
            drape.encode(f.device, f.queue, f.encoder, vi, size, cam, &scene);
            shown.push(vi);
        }
        drape.retain(|k| shown.contains(&k));
        blit.slots.retain(|k, _| shown.contains(k));
        for &vi in &shown {
            blit.bind(f.device, vi, drape.view(vi).expect("just rendered"));
        }

        let rt = &mut *f.rt;
        let clear = rt.clear_color();
        f.ui.prepare(f.device, f.queue, &mut rt.text.atlas, &rt.instances, f.size);
        let (device, queue, marks) = (f.device, f.queue, &rt.marks);
        f.ui.draw_with(f.encoder, f.target, clear, &mut |pass, site| {
            let Some(vi) = marks.get(site.index as usize).and_then(|m| m.checked_sub(DRAPE_MARK)) else { return };
            blit.pipeline(device, site.format);
            let Some((uniforms, group)) = blit.slots.get(&(vi as usize)) else { return };
            let r = site.instance.rect;
            let u = Uniforms {
                rect: [r[0] - site.origin[0], r[1] - site.origin[1], r[2], r[3]],
                target: [site.size[0] as f32, site.size[1] as f32],
                decode: if site.srgb_blend { 0.0 } else { 1.0 },
                _pad: 0.0,
            };
            queue.write_buffer(uniforms, 0, bytemuck::bytes_of(&u));
            pass.set_pipeline(&blit.pipelines[&site.format]);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..4, 0..1);
        });
    }
}
