use std::collections::HashMap;
use std::time::Instant;

use wgpu::util::DeviceExt;

use crate::colour_cube::{ColourCubeGpuData, LUT_HEIGHT, LUT_WIDTH};
use crate::catalog::GroundTextures;
use crate::hud::{build_hud_vertices, HudVertex};
use crate::types::{
    CameraUniform, FrameRenderPacket, HudStats, PointLightGpu, SpriteVertex, TextureUpload,
    UiIconVertex,
};
use crate::terrain_blend::TerrainBlendVertex;
use crate::ui_batcher::{UiBatchVertex, UiBitmapFont, UiCompiledBatch, UiTextureKey};
use crate::ui_layout::UiLayout;

const MAX_LIGHTS: usize = 16;

const UI_BATCH_WGSL: &str = r#"
@group(0) @binding(0) var ui_batch_tex: texture_2d<f32>;
@group(0) @binding(1) var ui_batch_sampler: sampler;

struct UiBatchVsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) chnl_mask: vec4<f32>,
};

struct UiBatchVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) chnl_mask: vec4<f32>,
};

@vertex
fn vs_ui_batch(in: UiBatchVsIn) -> UiBatchVsOut {
    var out: UiBatchVsOut;
    out.clip_pos = vec4<f32>(in.pos, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.chnl_mask = in.chnl_mask;
    return out;
}

@fragment
fn fs_ui_batch(in: UiBatchVsOut) -> @location(0) vec4<f32> {
    let tex = textureSample(ui_batch_tex, ui_batch_sampler, in.uv);
    let mask_sum = dot(in.chnl_mask, vec4<f32>(1.0, 1.0, 1.0, 1.0));
    var sampled: vec4<f32>;
    if (mask_sum > 0.5) {
        let cov = dot(tex, in.chnl_mask);
        sampled = vec4<f32>(1.0, 1.0, 1.0, cov);
    } else {
        sampled = tex;
    }
    let alpha = sampled.a * in.color.a;
    if (alpha < 0.005) {
        discard;
    }
    return vec4<f32>(sampled.rgb * in.color.rgb, alpha);
}
"#;

const UI_ICON_WGSL: &str = r#"
@group(0) @binding(0) var ui_icon_tex: texture_2d<f32>;
@group(0) @binding(1) var ui_icon_sampler: sampler;

struct UiIconVsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct UiIconVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_ui_icon(in: UiIconVsIn) -> UiIconVsOut {
    var out: UiIconVsOut;
    out.clip_pos = vec4<f32>(in.pos, 0.0, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_ui_icon(in: UiIconVsOut) -> @location(0) vec4<f32> {
    let tex = textureSample(ui_icon_tex, ui_icon_sampler, in.uv);
    let alpha = tex.a * in.color.a;
    if (alpha < 0.04) {
        discard;
    }
    return vec4<f32>(tex.rgb * in.color.rgb, alpha);
}
"#;

struct DynamicVertexBuffer {
    buffer: wgpu::Buffer,
    capacity_bytes: u64,
}

impl DynamicVertexBuffer {
    fn new(device: &wgpu::Device, label: &str, initial_bytes: u64) -> Self {
        let cap = initial_bytes.max(1024);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: cap,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { buffer, capacity_bytes: cap }
    }

    fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        bytes: &[u8],
    ) -> Option<(u64, u64)> {
        if bytes.is_empty() {
            return None;
        }
        let needed = bytes.len() as u64;
        let mut replacement = None;
        if needed > self.capacity_bytes {
            let new_cap = needed.next_power_of_two().max(4096);
            let old_cap = self.capacity_bytes;
            self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: new_cap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            replacement = Some((old_cap, new_cap));
            self.capacity_bytes = new_cap;
        }
        queue.write_buffer(&self.buffer, 0, bytes);
        replacement
    }
}

pub struct WgpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_label: String,
    surface: Option<wgpu::Surface<'static>>,
    surface_config: Option<wgpu::SurfaceConfiguration>,
    color_format: wgpu::TextureFormat,
    width: u32,
    height: u32,

    headless_color: Option<wgpu::Texture>,
    headless_color_view: Option<wgpu::TextureView>,
    depth_view: wgpu::TextureView,

    camera_buf: wgpu::Buffer,
    lights_buf: wgpu::Buffer,
    global_bg: wgpu::BindGroup,

    terrain_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    sprite_pipeline: wgpu::RenderPipeline,
    hud_pipeline: wgpu::RenderPipeline,
    ui_icon_pipeline: wgpu::RenderPipeline,
    ui_batch_pipeline: wgpu::RenderPipeline,

    colour_cube_tex: wgpu::Texture,
    colour_cube_strength: f32,
    colour_cube_last_rgba: Vec<u8>,

    ground_bgl: wgpu::BindGroupLayout,
    ground_sampler: wgpu::Sampler,
    ground_bg: wgpu::BindGroup,

    sprite_bgl: wgpu::BindGroupLayout,
    sprite_sampler: wgpu::Sampler,
    sprite_textures: HashMap<u32, (wgpu::Texture, wgpu::BindGroup)>,
    ui_icon_textures: HashMap<u32, (wgpu::Texture, wgpu::BindGroup)>,
    ui_atlas_textures: HashMap<u32, (wgpu::Texture, wgpu::BindGroup)>,
    ui_font_textures: HashMap<(String, u32), (wgpu::Texture, wgpu::BindGroup)>,
    ui_anim_textures: HashMap<u32, (wgpu::Texture, wgpu::BindGroup)>,
    pending_evict_atlas_ids: std::collections::BTreeSet<u32>,
    pending_evict_anim_ids: std::collections::BTreeSet<u32>,
    ui_solid_white_bg: wgpu::BindGroup,
    fallback_sprite_bg: wgpu::BindGroup,

    terrain_vb: Option<wgpu::Buffer>,
    terrain_vertex_count: u32,
    terrain_vb_bytes: u64,
    shadow_vb: DynamicVertexBuffer,
    sprite_vb: DynamicVertexBuffer,
    hud_vb: DynamicVertexBuffer,
    ui_icon_vb: DynamicVertexBuffer,
    ui_batch_vb: DynamicVertexBuffer,
    vram_allocated_bytes: u64,
    vram_peak_bytes: u64,
    timestamp_queries: Option<wgpu::QuerySet>,
    timestamp_resolve: Option<wgpu::Buffer>,
    timestamp_frame_count: usize,
    timestamp_period_ns: f32,
}

impl WgpuRenderer {
    pub fn new_headless(width: u32, height: u32) -> Result<Self, String> {
        // On Windows GNU targets, prefer Vulkan (pure C ABI) to avoid MinGW vs MSVC DX12 COM sret mismatch.
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| "未找到支持 Vulkan 的 GPU 适配器".to_string())?;
        Self::init_with_adapter(adapter, None, width, height, true)
    }

    pub fn new_for_surface(
        instance: &wgpu::Instance,
        surface: wgpu::Surface<'static>,
        width: u32,
        height: u32,
        unlocked_fps: bool,
    ) -> Result<Self, String> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| "未找到兼容窗口 Surface 的 GPU 适配器".to_string())?;
        Self::init_with_adapter(adapter, Some(surface), width, height, unlocked_fps)
    }

    fn init_with_adapter(
        adapter: wgpu::Adapter,
        surface: Option<wgpu::Surface<'static>>,
        width: u32,
        height: u32,
        unlocked_fps: bool,
    ) -> Result<Self, String> {
        let info = adapter.get_info();
        let adapter_label = format!("{} ({:?})", info.name, info.backend);
        let timestamp_supported = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let required_features = if timestamp_supported {
            wgpu::Features::TIMESTAMP_QUERY
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("OpenDST GPU Device"),
                required_features,
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .map_err(|e| format!("创建 GPU Device 失败: {e}"))?;

        let width = width.max(1);
        let height = height.max(1);
        let (surface_config, color_format, headless_color, headless_color_view) =
            if let Some(ref surf) = surface {
                let caps = surf.get_capabilities(&adapter);
                let format = caps
                    .formats
                    .iter()
                    .copied()
                    .find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
                    .unwrap_or(caps.formats[0]);
                let present_mode = if unlocked_fps {
                    [
                        wgpu::PresentMode::Immediate,
                        wgpu::PresentMode::Mailbox,
                        wgpu::PresentMode::AutoNoVsync,
                        wgpu::PresentMode::Fifo,
                    ]
                    .into_iter()
                    .find(|m| caps.present_modes.contains(m))
                    .unwrap_or(wgpu::PresentMode::Fifo)
                } else {
                    wgpu::PresentMode::Fifo
                };
                let cfg = wgpu::SurfaceConfiguration {
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    format,
                    width,
                    height,
                    present_mode,
                    alpha_mode: caps.alpha_modes[0],
                    view_formats: vec![],
                    desired_maximum_frame_latency: 2,
                };
                surf.configure(&device, &cfg);
                (Some(cfg), format, None, None)
            } else {
                let format = wgpu::TextureFormat::Rgba8Unorm;
                let tex = create_headless_color(&device, width, height, format);
                let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
                (None, format, Some(tex), Some(view))
            };

        let depth_view = create_depth_view(&device, width, height);

        let camera_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("CameraUniform"),
            contents: bytemuck::bytes_of(&CameraUniform {
                view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
                camera_pos: [0.0, 20.0, 20.0, 1.0],
                camera_right: [1.0, 0.0, 0.0, 0.0],
                ambient_color: [1.0, 1.0, 1.0, 0.0],
                sun_dir_shadow: [0.6, -0.8, 0.3, 0.4],
                light_count_pad: [0; 4],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let lights_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("PointLightArray"),
            contents: bytemuck::cast_slice(&[PointLightGpu {
                pos_radius: [0.0; 4],
                color_intensity: [0.0; 4],
            }; MAX_LIGHTS]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let identity_lut = ColourCubeGpuData::identity();
        let colour_cube_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ColourCubeLUT"),
            size: wgpu::Extent3d { width: LUT_WIDTH, height: LUT_HEIGHT, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &colour_cube_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &identity_lut.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(LUT_WIDTH * 4),
                rows_per_image: Some(LUT_HEIGHT),
            },
            wgpu::Extent3d { width: LUT_WIDTH, height: LUT_HEIGHT, depth_or_array_layers: 1 },
        );
        let colour_cube_view = colour_cube_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let colour_cube_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ColourCubeSampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let global_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("GlobalBGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let global_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("GlobalBG"),
            layout: &global_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: camera_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: lights_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&colour_cube_view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&colour_cube_sampler) },
            ],
        });

        let ground_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("GroundBGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sprite_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("SpriteBGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let ground_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("GroundSampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let sprite_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("SpriteSampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let default_ground_bg = build_ground_array_bg(&device, &queue, &ground_bgl, &ground_sampler, &GroundTextures::default());
        let (_, fallback_sprite_bg) = create_sprite_texture_bg(
            &device,
            &queue,
            &sprite_bgl,
            &sprite_sampler,
            &TextureUpload {
                id: u32::MAX,
                label: "fallback_white".into(),
                width: 2,
                height: 2,
                rgba: vec![255; 16],
            },
        );

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("OpenDST Unified Shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders.wgsl").into()),
        });

        let terrain_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("TerrainPipelineLayout"),
            bind_group_layouts: &[&global_bgl, &ground_bgl],
            push_constant_ranges: &[],
        });
        let terrain_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("TerrainPipeline"),
            layout: Some(&terrain_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_terrain"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<TerrainBlendVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 12, shader_location: 1 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 20, shader_location: 2 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 36, shader_location: 3 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 52, shader_location: 4 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: 56, shader_location: 5 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 60, shader_location: 6 },
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_terrain"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });

        let sprite_vb_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SpriteVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
                wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 12, shader_location: 1 },
                wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 20, shader_location: 2 },
            ],
        };

        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ShadowPipelineLayout"),
            bind_group_layouts: &[&global_bgl],
            push_constant_ranges: &[],
        });
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ShadowPipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &[sprite_vb_layout.clone()],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_shadow"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });

        let sprite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("SpritePipelineLayout"),
            bind_group_layouts: &[&global_bgl, &sprite_bgl],
            push_constant_ranges: &[],
        });
        let sprite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("SpritePipeline"),
            layout: Some(&sprite_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sprite"),
                compilation_options: Default::default(),
                buffers: &[sprite_vb_layout],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sprite"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                // Sprites are strictly back-to-front painter sorted after terrain+shadows; Always avoids flat y=0 terrain slicing sprite roots (y < 0).
                depth_compare: wgpu::CompareFunction::Always,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });

        let hud_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("HudPipelineLayout"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });
        let hud_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("HudPipeline"),
            layout: Some(&hud_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_hud"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<HudVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 8, shader_location: 1 },
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_hud"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });

        let ui_icon_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("OpenDST UI Icon Shader"),
            source: wgpu::ShaderSource::Wgsl(UI_ICON_WGSL.into()),
        });
        let ui_icon_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("UiIconPipelineLayout"),
            bind_group_layouts: &[&sprite_bgl],
            push_constant_ranges: &[],
        });
        let ui_icon_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("UiIconPipeline"),
            layout: Some(&ui_icon_layout),
            vertex: wgpu::VertexState {
                module: &ui_icon_shader,
                entry_point: Some("vs_ui_icon"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<UiIconVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 8, shader_location: 1 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 16, shader_location: 2 },
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &ui_icon_shader,
                entry_point: Some("fs_ui_icon"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });

        let ui_batch_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("OpenDST UI Batch Shader"),
            source: wgpu::ShaderSource::Wgsl(UI_BATCH_WGSL.into()),
        });
        let ui_batch_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("UiBatchPipelineLayout"),
            bind_group_layouts: &[&sprite_bgl],
            push_constant_ranges: &[],
        });
        let ui_batch_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("UiBatchPipeline"),
            layout: Some(&ui_batch_layout),
            vertex: wgpu::VertexState {
                module: &ui_batch_shader,
                entry_point: Some("vs_ui_batch"),
                compilation_options: Default::default(),
                buffers: &[UiBatchVertex::vertex_buffer_layout()],
            },
            fragment: Some(wgpu::FragmentState {
                module: &ui_batch_shader,
                entry_point: Some("fs_ui_batch"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        let solid_white_upload = TextureUpload {
            id: u32::MAX,
            label: "ui_solid_white".to_string(),
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 255],
        };
        let (_solid_white_tex, ui_solid_white_bg) = create_sprite_texture_bg(
            &device,
            &queue,
            &sprite_bgl,
            &sprite_sampler,
            &solid_white_upload,
        );

        let shadow_vb = DynamicVertexBuffer::new(&device, "ShadowVB", 64 * 1024);
        let sprite_vb = DynamicVertexBuffer::new(&device, "SpriteVB", 256 * 1024);
        let hud_vb = DynamicVertexBuffer::new(&device, "HudVB", 64 * 1024);
        let ui_icon_vb = DynamicVertexBuffer::new(&device, "UiIconVB", 32 * 1024);
        let ui_batch_vb = DynamicVertexBuffer::new(&device, "UiBatchVB", 128 * 1024);
        let mut vram_allocated_bytes = shadow_vb.capacity_bytes
            + sprite_vb.capacity_bytes
            + hud_vb.capacity_bytes
            + ui_icon_vb.capacity_bytes
            + ui_batch_vb.capacity_bytes
            + std::mem::size_of::<CameraUniform>() as u64
            + (MAX_LIGHTS * std::mem::size_of::<PointLightGpu>()) as u64
            + (LUT_WIDTH as u64 * LUT_HEIGHT as u64 * 4)
            + (512u64 * 512 * 4 * 4)
            + 20;
        if headless_color.is_some() {
            vram_allocated_bytes += width as u64 * height as u64 * 8;
        } else {
            vram_allocated_bytes += width as u64 * height as u64 * 4;
        }
        let timestamp_period_ns = queue.get_timestamp_period();
        Ok(Self {
            shadow_vb,
            sprite_vb,
            hud_vb,
            ui_icon_vb,
            ui_batch_vb,
            device,
            queue,
            adapter_label,
            surface,
            surface_config,
            color_format,
            width,
            height,
            headless_color,
            headless_color_view,
            depth_view,
            camera_buf,
            lights_buf,
            global_bg,
            terrain_pipeline,
            shadow_pipeline,
            sprite_pipeline,
            hud_pipeline,
            ui_icon_pipeline,
            ui_batch_pipeline,
            colour_cube_tex,
            colour_cube_strength: 0.0,
            colour_cube_last_rgba: Vec::new(),
            ground_bgl,
            ground_sampler,
            ground_bg: default_ground_bg,
            sprite_bgl,
            sprite_sampler,
            sprite_textures: HashMap::new(),
            ui_icon_textures: HashMap::new(),
            ui_atlas_textures: HashMap::new(),
            ui_font_textures: HashMap::new(),
            ui_anim_textures: HashMap::new(),
            pending_evict_atlas_ids: std::collections::BTreeSet::new(),
            pending_evict_anim_ids: std::collections::BTreeSet::new(),
            ui_solid_white_bg,
            fallback_sprite_bg,
            terrain_vb: None,
            terrain_vertex_count: 0,
            terrain_vb_bytes: 0,
            vram_allocated_bytes,
            vram_peak_bytes: vram_allocated_bytes,
            timestamp_queries: None,
            timestamp_resolve: None,
            timestamp_frame_count: 0,
            timestamp_period_ns,
        })
    }

    pub fn adapter_name(&self) -> String {
        self.adapter_label.clone()
    }

    pub fn gpu_timing_method(&self) -> &'static str {
        if self.timestamp_queries.is_some() {
            "vulkan_timestamp_query"
        } else {
            "vulkan_fence_completion"
        }
    }

    pub fn vram_peak_mb(&self) -> f64 {
        self.vram_peak_bytes as f64 / (1024.0 * 1024.0)
    }

    pub fn tracked_gpu_bytes(&self) -> u64 {
        self.vram_allocated_bytes
    }

    pub fn pending_ui_atlas_retirements(&self) -> usize {
        self.pending_evict_atlas_ids.len()
    }

    pub fn pending_ui_anim_retirements(&self) -> usize {
        self.pending_evict_anim_ids.len()
    }

    fn account_allocation(&mut self, bytes: u64) {
        self.vram_allocated_bytes = self.vram_allocated_bytes.saturating_add(bytes);
        self.vram_peak_bytes = self.vram_peak_bytes.max(self.vram_allocated_bytes);
    }

    fn account_release(&mut self, bytes: u64) {
        self.vram_allocated_bytes = self.vram_allocated_bytes.saturating_sub(bytes);
    }

    pub fn configure_benchmark_timestamps(&mut self, frame_count: usize) {
        if frame_count == 0 {
            if self.timestamp_frame_count != 0 {
                self.account_release(self.timestamp_frame_count as u64 * 16);
            }
            self.timestamp_queries = None;
            self.timestamp_resolve = None;
            self.timestamp_frame_count = 0;
            return;
        }
        if self.timestamp_frame_count != 0 {
            self.account_release(self.timestamp_frame_count as u64 * 16);
        }
        self.timestamp_queries = None;
        self.timestamp_resolve = None;
        self.timestamp_frame_count = 0;
        if !self.device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return;
        }
        let batch_frames = frame_count.min(1024);
        let query_count = batch_frames.saturating_mul(2).min(u32::MAX as usize) as u32;
        if query_count < 2 {
            return;
        }
        let query_bytes = query_count as u64 * 8;
        self.timestamp_queries = Some(self.device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("OpenDST Benchmark GPU Timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: query_count,
        }));
        self.timestamp_resolve = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenDST Timestamp Resolve Buffer"),
            size: query_bytes,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        }));
        self.timestamp_frame_count = (query_count / 2) as usize;
        self.account_allocation(query_bytes);
    }

    pub fn benchmark_timestamp_capacity(&self) -> usize {
        self.timestamp_frame_count
    }

    pub fn read_benchmark_gpu_times_ms(&mut self, frame_count: usize) -> Result<Vec<f64>, String> {
        let Some(query_set) = &self.timestamp_queries else {
            return Ok(Vec::new());
        };
        let Some(resolve_buffer) = &self.timestamp_resolve else {
            return Err("GPU timestamp resolve buffer was not initialized".to_string());
        };
        let frames_to_read = frame_count.min(self.timestamp_frame_count);
        let query_count = frames_to_read as u32 * 2;
        if query_count == 0 {
            return Ok(Vec::new());
        }
        let byte_len = query_count as u64 * 8;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenDST Timestamp Readback Buffer"),
            size: byte_len,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("OpenDST Timestamp Resolve Encoder"),
        });
        encoder.resolve_query_set(query_set, 0..query_count, resolve_buffer, 0);
        encoder.copy_buffer_to_buffer(resolve_buffer, 0, &readback, 0, byte_len);
        self.queue.submit(Some(encoder.finish()));
        self.account_allocation(byte_len);
        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| format!("GPU timestamp readback channel failed: {e}"))?
            .map_err(|e| format!("GPU timestamp readback mapping failed: {e:?}"))?;
        let mapped = slice.get_mapped_range();
        let timestamps: Vec<u64> = mapped
            .chunks_exact(8)
            .map(|b| u64::from_le_bytes(b.try_into().expect("8-byte timestamp")))
            .collect();
        let period_ms = self.timestamp_period_ns as f64 / 1_000_000.0;
        let times = timestamps
            .chunks_exact(2)
            .map(|pair| pair[1].wrapping_sub(pair[0]) as f64 * period_ms)
            .collect();
        drop(mapped);
        readback.unmap();
        self.account_release(byte_len);
        Ok(times)
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        let color_targets = if self.headless_color.is_some() { 2 } else { 1 };
        let old_bytes = self.width as u64 * self.height as u64 * 4 * color_targets;
        let new_bytes = w as u64 * h as u64 * 4 * color_targets;
        self.account_allocation(new_bytes);
        self.width = w;
        self.height = h;
        if let (Some(surf), Some(cfg)) = (&self.surface, &mut self.surface_config) {
            self.depth_view = create_depth_view(&self.device, w, h);
            cfg.width = w;
            cfg.height = h;
            surf.configure(&self.device, cfg);
        } else {
            let tex = create_headless_color(&self.device, w, h, self.color_format);
            let depth_view = create_depth_view(&self.device, w, h);
            self.headless_color_view = Some(tex.create_view(&wgpu::TextureViewDescriptor::default()));
            self.headless_color = Some(tex);
            self.depth_view = depth_view;
        }
        self.account_release(old_bytes);
    }

    pub fn upload_ground_textures(&mut self, layers: &GroundTextures) {
        let layer_count = layers.diffuse.len().max(layers.noise.len()).max(1).min(128) as u64;
        let bytes = 256u64 * 256 * 4 * layer_count * 2;
        self.account_allocation(bytes);
        self.ground_bg = build_ground_array_bg(&self.device, &self.queue, &self.ground_bgl, &self.ground_sampler, layers);
        self.account_release(bytes);
    }

    pub fn upload_terrain_mesh(&mut self, vertices: &[TerrainBlendVertex]) {
        let old_bytes = self.terrain_vb_bytes;
        if vertices.is_empty() {
            self.terrain_vb = None;
            self.terrain_vertex_count = 0;
            self.terrain_vb_bytes = 0;
            self.account_release(old_bytes);
            return;
        }
        let bytes = std::mem::size_of_val(vertices) as u64;
        let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("TerrainStaticVB"),
            contents: bytemuck::cast_slice(vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        self.account_allocation(bytes);
        self.terrain_vb = Some(buffer);
        self.terrain_vertex_count = vertices.len() as u32;
        self.terrain_vb_bytes = bytes;
        self.account_release(old_bytes);
    }

    pub fn upload_sprite_textures(&mut self, uploads: &[TextureUpload]) {
        for up in uploads {
            if self.sprite_textures.contains_key(&up.id) || up.width == 0 || up.height == 0 {
                continue;
            }
            let entry = create_sprite_texture_bg(&self.device, &self.queue, &self.sprite_bgl, &self.sprite_sampler, up);
            self.sprite_textures.insert(up.id, entry);
            self.account_allocation(up.width as u64 * up.height as u64 * 4);
        }
    }

    pub fn remove_sprite_textures(&mut self, ids: &[u32]) {
        for id in ids {
            if let Some((tex, _bg)) = self.sprite_textures.remove(id) {
                let sz = tex.size();
                self.account_release(sz.width as u64 * sz.height as u64 * 4);
            }
        }
    }

    pub fn upload_ui_icon_textures(&mut self, uploads: &[TextureUpload]) {
        for up in uploads {
            if self.ui_icon_textures.contains_key(&up.id) || up.width == 0 || up.height == 0 {
                continue;
            }
            let entry = create_sprite_texture_bg(&self.device, &self.queue, &self.sprite_bgl, &self.sprite_sampler, up);
            self.ui_icon_textures.insert(up.id, entry);
            self.account_allocation(up.width as u64 * up.height as u64 * 4);
        }
    }

    /// Uploads any newly retained `UiAtlasTexture`s and font pages required by `batch`,
    /// enforcing negotiated device `max_texture_dimension_2d`. Evicted IDs are returned
    /// (never removed before `queue.submit`) so callers call `retire_ui_atlas_textures`
    /// strictly post-submit (P1-06).
    pub fn upload_ui_batch_resources(
        &mut self,
        batch: &UiCompiledBatch,
        evicted_atlas_ids: &[u32],
        font: &UiBitmapFont,
    ) -> usize {
        let max_dim = self.device.limits().max_texture_dimension_2d;
        let mut uploaded = 0usize;
        for (&tex_id, atlas) in &batch.retained_atlases {
            if self.ui_atlas_textures.contains_key(&tex_id)
                || atlas.width == 0
                || atlas.height == 0
                || atlas.width > max_dim
                || atlas.height > max_dim
            {
                continue;
            }
            let up = TextureUpload {
                id: tex_id,
                label: atlas.key.clone(),
                width: atlas.width,
                height: atlas.height,
                rgba: atlas.rgba.clone(),
            };
            let entry = create_sprite_texture_bg(
                &self.device,
                &self.queue,
                &self.sprite_bgl,
                &self.sprite_sampler,
                &up,
            );
            self.ui_atlas_textures.insert(tex_id, entry);
            self.account_allocation(atlas.width as u64 * atlas.height as u64 * 4);
            uploaded += 1;
        }
        uploaded += self.upload_ui_font_if_needed(font);
        self.pending_evict_atlas_ids
            .extend(evicted_atlas_ids.iter().copied());
        uploaded
    }

    /// Retires evicted UI atlas GPU textures strictly **after** `queue.submit(...)` (P1-04).
    /// Any ID still present in `retained_ids` remains persistently queued in
    /// `pending_evict_atlas_ids` and is retired on a subsequent frame once no longer retained.
    pub fn retire_ui_atlas_textures(
        &mut self,
        evicted_ids: &[u32],
        retained_ids: &std::collections::HashSet<u32>,
    ) -> Vec<u32> {
        self.pending_evict_atlas_ids
            .extend(evicted_ids.iter().copied());
        let to_check: Vec<u32> = self.pending_evict_atlas_ids.iter().copied().collect();
        let mut still_pending = Vec::new();
        for id in to_check {
            if retained_ids.contains(&id) {
                still_pending.push(id);
                continue;
            }
            self.pending_evict_atlas_ids.remove(&id);
            if let Some((tex, _)) = self.ui_atlas_textures.remove(&id) {
                self.account_release(tex.width() as u64 * tex.height() as u64 * 4);
            }
        }
        still_pending
    }

    /// Retires every persistently queued atlas ID that is neither retained by the
    /// just-submitted batch nor resident in the CPU cache (P1-04).
    pub fn retire_pending_ui_atlas_textures(
        &mut self,
        evicted_ids: &[u32],
        retained_ids: &std::collections::HashSet<u32>,
        cpu_resident_ids: &std::collections::HashSet<u32>,
    ) -> Vec<u32> {
        self.pending_evict_atlas_ids
            .extend(evicted_ids.iter().copied());
        let to_check: Vec<u32> = self.pending_evict_atlas_ids.iter().copied().collect();
        let mut still_pending = Vec::new();
        for id in to_check {
            if cpu_resident_ids.contains(&id) {
                self.pending_evict_atlas_ids.remove(&id);
                continue;
            }
            if retained_ids.contains(&id) {
                still_pending.push(id);
                continue;
            }
            self.pending_evict_atlas_ids.remove(&id);
            if let Some((tex, _)) = self.ui_atlas_textures.remove(&id) {
                self.account_release(tex.width() as u64 * tex.height() as u64 * 4);
            }
        }
        still_pending
    }

    pub fn ui_atlas_gpu_count(&self) -> usize {
        self.ui_atlas_textures.len()
    }

    pub fn ui_anim_gpu_count(&self) -> usize {
        self.ui_anim_textures.len()
    }

    pub fn sprite_gpu_count(&self) -> usize {
        self.sprite_textures.len()
    }

    pub fn upload_ui_font_if_needed(&mut self, font: &UiBitmapFont) -> usize {
        let max_dim = self.device.limits().max_texture_dimension_2d;
        let mut uploaded = 0usize;
        for (page_id, page_tex) in font.pages() {
            let key = (font.font_key.clone(), page_id);
            if self.ui_font_textures.contains_key(&key)
                || page_tex.width == 0
                || page_tex.height == 0
                || page_tex.width > max_dim
                || page_tex.height > max_dim
            {
                continue;
            }
            let up = TextureUpload {
                id: page_id,
                label: format!("{}:page{page_id}", font.font_key),
                width: page_tex.width,
                height: page_tex.height,
                rgba: page_tex.rgba.clone(),
            };
            let entry = create_sprite_texture_bg(
                &self.device,
                &self.queue,
                &self.sprite_bgl,
                &self.sprite_sampler,
                &up,
            );
            self.ui_font_textures.insert(key, entry);
            self.account_allocation(page_tex.width as u64 * page_tex.height as u64 * 4);
            uploaded += 1;
        }
        uploaded
    }

    /// Returns the number of unresolved texture keys referenced by `batch`.
    pub fn count_unresolved_ui_bindings(&self, batch: &UiCompiledBatch) -> usize {
        batch
            .draw_calls
            .iter()
            .filter(|dc| match &dc.texture_id {
                UiTextureKey::SolidWhite => false,
                UiTextureKey::Atlas { texture_id, .. } => {
                    !self.ui_atlas_textures.contains_key(texture_id)
                }
                UiTextureKey::BitmapFont { font_key, page } => {
                    !self.ui_font_textures.contains_key(&(font_key.clone(), *page))
                }
                UiTextureKey::AnimTexture { texture_id } => {
                    !self.ui_anim_textures.contains_key(texture_id)
                }
            })
            .count()
    }

    pub fn max_texture_dimension_2d(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn max_buffer_size(&self) -> u64 {
        self.device.limits().max_buffer_size
    }

    pub fn upload_ui_anim_textures(&mut self, uploads: &[TextureUpload]) -> usize {
        let max_dim = self.device.limits().max_texture_dimension_2d;
        let mut uploaded = 0usize;
        for up in uploads {
            if self.ui_anim_textures.contains_key(&up.id)
                || up.width == 0
                || up.height == 0
                || up.width > max_dim
                || up.height > max_dim
            {
                continue;
            }
            let entry = create_sprite_texture_bg(
                &self.device,
                &self.queue,
                &self.sprite_bgl,
                &self.sprite_sampler,
                up,
            );
            self.ui_anim_textures.insert(up.id, entry);
            self.account_allocation(up.width as u64 * up.height as u64 * 4);
            uploaded += 1;
        }
        uploaded
    }

    pub fn remove_ui_anim_textures(&mut self, ids: &[u32]) {
        for id in ids {
            if let Some((tex, _)) = self.ui_anim_textures.remove(id) {
                self.account_release(tex.width() as u64 * tex.height() as u64 * 4);
            }
        }
    }

    /// Persistently queues evicted UIAnim GPU texture IDs and retires any not active
    /// in the just-submitted frame (P1-04).
    pub fn retire_ui_anim_textures(
        &mut self,
        evicted_ids: &[u32],
        active_ids: &std::collections::HashSet<u32>,
    ) {
        self.pending_evict_anim_ids
            .extend(evicted_ids.iter().copied());
        let to_check: Vec<u32> = self.pending_evict_anim_ids.iter().copied().collect();
        for id in to_check {
            if active_ids.contains(&id) {
                continue;
            }
            self.pending_evict_anim_ids.remove(&id);
            if let Some((tex, _)) = self.ui_anim_textures.remove(&id) {
                self.account_release(tex.width() as u64 * tex.height() as u64 * 4);
            }
        }
    }

    pub fn ui_batch_uploaded_texture_count(&self) -> usize {
        self.ui_atlas_textures.len() + self.ui_font_textures.len() + self.ui_anim_textures.len()
    }

    fn record_ui_batch_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        batch: &UiCompiledBatch,
        clear_color: Option<[f32; 4]>,
    ) -> (usize, usize) {
        if batch.vertices.is_empty() || batch.draw_calls.is_empty() {
            return (0, 0);
        }
        let max_buf = self.device.limits().max_buffer_size;
        let vb_bytes = (batch.vertices.len() * std::mem::size_of::<UiBatchVertex>()) as u64;
        if vb_bytes > max_buf {
            // P2-02: Allocate a dedicated buffer per chunk so later chunks never overwrite offset 0.
            let Ok(chunks) = batch.split_by_buffer_limit(max_buf) else {
                eprintln!("[OpenDST] UI batch exceeds max_buffer_size={max_buf} and cannot split");
                return (0, 0);
            };
            let mut total_dc = 0usize;
            let mut total_tris = 0usize;
            let load = match clear_color {
                Some([r, g, b, a]) => wgpu::LoadOp::Clear(wgpu::Color {
                    r: r as f64,
                    g: g as f64,
                    b: b as f64,
                    a: a as f64,
                }),
                None => wgpu::LoadOp::Load,
            };
            let chunk_vbs: Vec<wgpu::Buffer> = chunks
                .iter()
                .map(|ch| {
                    self.device
                        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("UiBatchSplitVB"),
                            contents: bytemuck::cast_slice(&ch.vertices),
                            usage: wgpu::BufferUsages::VERTEX,
                        })
                })
                .collect();
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("OpenDST UI Split Batch Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rp.set_pipeline(&self.ui_batch_pipeline);
            for (ch, vb) in chunks.iter().zip(chunk_vbs.iter()) {
                rp.set_vertex_buffer(0, vb.slice(..));
                for dc in &ch.draw_calls {
                    let Some(sc) = dc.scissor.clamp_to_viewport(self.width, self.height) else {
                        continue;
                    };
                    let end = dc.vertex_range.end.min(ch.vertices.len());
                    if dc.vertex_range.start >= end {
                        continue;
                    }
                    let Some(bg) = self.lookup_ui_bind_group(&dc.texture_id) else {
                        continue;
                    };
                    rp.set_scissor_rect(sc.x, sc.y, sc.w, sc.h);
                    rp.set_bind_group(0, bg, &[]);
                    rp.draw(dc.vertex_range.start as u32..end as u32, 0..1);
                    total_dc += 1;
                    total_tris += (end - dc.vertex_range.start) / 3;
                }
            }
            return (total_dc, total_tris);
        }
        if let Some((old_bytes, new_bytes)) = self.ui_batch_vb.write(
            &self.device,
            &self.queue,
            "UiBatchVB",
            bytemuck::cast_slice(&batch.vertices),
        ) {
            self.account_allocation(new_bytes);
            self.account_release(old_bytes);
        }
        let load = match clear_color {
            Some([r, g, b, a]) => wgpu::LoadOp::Clear(wgpu::Color {
                r: r as f64,
                g: g as f64,
                b: b as f64,
                a: a as f64,
            }),
            None => wgpu::LoadOp::Load,
        };
        let mut draw_calls = 0usize;
        let mut triangles = 0usize;
        let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("OpenDST UI Batch Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        rp.set_pipeline(&self.ui_batch_pipeline);
        rp.set_vertex_buffer(0, self.ui_batch_vb.buffer.slice(..));
        for dc in &batch.draw_calls {
            let Some(sc) = dc.scissor.clamp_to_viewport(self.width, self.height) else {
                continue;
            };
            let end = dc.vertex_range.end.min(batch.vertices.len());
            if dc.vertex_range.start >= end {
                continue;
            }
            let Some(bg) = self.lookup_ui_bind_group(&dc.texture_id) else {
                eprintln!("[OpenDST] UI batch skipped unresolved texture key: {:?}", dc.texture_id);
                continue;
            };
            rp.set_scissor_rect(sc.x, sc.y, sc.w, sc.h);
            rp.set_bind_group(0, bg, &[]);
            let start_u32 = dc.vertex_range.start as u32;
            let end_u32 = end as u32;
            rp.draw(start_u32..end_u32, 0..1);
            draw_calls += 1;
            triangles += (end - dc.vertex_range.start) / 3;
        }
        (draw_calls, triangles)
    }

    fn lookup_ui_bind_group(&self, key: &UiTextureKey) -> Option<&wgpu::BindGroup> {
        match key {
            UiTextureKey::SolidWhite => Some(&self.ui_solid_white_bg),
            UiTextureKey::Atlas { texture_id, .. } => {
                self.ui_atlas_textures.get(texture_id).map(|(_, b)| b)
            }
            UiTextureKey::BitmapFont { font_key, page } => self
                .ui_font_textures
                .get(&(font_key.clone(), *page))
                .map(|(_, b)| b),
            UiTextureKey::AnimTexture { texture_id } => {
                self.ui_anim_textures.get(texture_id).map(|(_, b)| b)
            }
        }
    }

    /// Renders world packet + optional HUD + compiled `UiBatchCompiler` overlay to the window surface.
    pub fn render_to_surface_with_ui_batch(
        &mut self,
        packet: &FrameRenderPacket,
        hud: &HudStats,
        ui_batch: Option<&UiCompiledBatch>,
    ) -> Result<(usize, usize), String> {
        let frame = {
            let surf = self
                .surface
                .as_ref()
                .ok_or_else(|| "当前渲染器为无头模式，无窗口 Surface".to_string())?;
            surf.get_current_texture()
                .map_err(|e| format!("获取 Surface 纹理失败: {e}"))?
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("SurfaceUiBatchEncoder"),
            });
        let (mut dc, mut tris) = if ui_batch.is_some() {
            let empty_ui = UiLayout::default();
            self.record_frame_with_ui(
                &mut encoder,
                &view,
                packet,
                hud,
                Some(&empty_ui),
                &[],
                true,
                None,
            )
        } else {
            self.record_frame_with_ui(&mut encoder, &view, packet, hud, None, &[], false, None)
        };
        if let Some(batch) = ui_batch {
            let (udc, utris) = self.record_ui_batch_pass(&mut encoder, &view, batch, None);
            dc += udc;
            tris += utris;
        }
        self.queue.submit(Some(encoder.finish()));
        frame.present();
        self.device.poll(wgpu::Maintain::Poll);
        Ok((dc, tris))
    }

    /// Renders headless RGBA8 frame with either a live world backdrop (`packet: Some`)
    /// or a solid clear color backdrop (`packet: None`) plus compiled `UiCompiledBatch`.
    /// Returns `(rgba, draw_calls, triangles, validation_error_count)`.
    pub fn render_headless_rgba_with_ui_batch(
        &mut self,
        packet: Option<(&FrameRenderPacket, &HudStats)>,
        clear_color: [f32; 4],
        ui_batch: &UiCompiledBatch,
    ) -> Result<(Vec<u8>, usize, usize, u32), String> {
        let tex = self
            .headless_color
            .clone()
            .ok_or_else(|| "当前渲染器非无头离屏模式".to_string())?;
        let view = self
            .headless_color_view
            .clone()
            .ok_or_else(|| "无离屏视图".to_string())?;
        let unpadded_bpr = self.width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("UiBatchReadbackBuffer"),
            size: (padded_bpr * self.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("HeadlessUiBatchEncoder"),
            });
        let (dc, tris) = if let Some((pkt, hud)) = packet {
            let empty_ui = UiLayout::default();
            let (wdc, wtris) = self.record_frame_with_ui(
                &mut encoder,
                &view,
                pkt,
                hud,
                Some(&empty_ui),
                &[],
                true,
                None,
            );
            let (udc, utris) = self.record_ui_batch_pass(&mut encoder, &view, ui_batch, None);
            (wdc + udc, wtris + utris)
        } else {
            self.record_ui_batch_pass(&mut encoder, &view, ui_batch, Some(clear_color))
        };
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        let gpu_err = pollster::block_on(self.device.pop_error_scope());
        let err_count = if let Some(err) = gpu_err {
            eprintln!("[OpenDST] wgpu validation error in UI batch pass: {err}");
            1
        } else {
            0
        };
        rx.recv()
            .map_err(|e| format!("回读通道失败: {e}"))?
            .map_err(|e| format!("显存映射失败: {e:?}"))?;

        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((unpadded_bpr * self.height) as usize);
        for row in 0..self.height as usize {
            let start = row * padded_bpr as usize;
            rgba.extend_from_slice(&mapped[start..start + unpadded_bpr as usize]);
        }
        drop(mapped);
        readback.unmap();
        Ok((rgba, dc, tris, err_count))
    }

    pub fn upload_colour_cube(&mut self, lut: &ColourCubeGpuData, strength: f32) {
        if !lut.validate() {
            return;
        }
        let next_strength = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 0.0 };
        if self.colour_cube_last_rgba == lut.rgba
            && (self.colour_cube_strength - next_strength).abs() < 1e-4
        {
            return;
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.colour_cube_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &lut.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(LUT_WIDTH * 4),
                rows_per_image: Some(LUT_HEIGHT),
            },
            wgpu::Extent3d { width: LUT_WIDTH, height: LUT_HEIGHT, depth_or_array_layers: 1 },
        );
        self.colour_cube_last_rgba.clear();
        self.colour_cube_last_rgba.extend_from_slice(&lut.rgba);
        self.colour_cube_strength = next_strength;
    }

    fn record_frame(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        packet: &FrameRenderPacket,
        hud: &HudStats,
        timestamps: Option<(&wgpu::QuerySet, u32, u32)>,
    ) -> (usize, usize) {
        self.record_frame_with_ui(encoder, color_view, packet, hud, None, &[], false, timestamps)
    }

    #[allow(clippy::too_many_arguments)]
    fn record_frame_with_ui(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        packet: &FrameRenderPacket,
        hud: &HudStats,
        ui_layout: Option<&UiLayout>,
        extra_hud_verts: &[HudVertex],
        replace_debug_hud: bool,
        timestamps: Option<(&wgpu::QuerySet, u32, u32)>,
    ) -> (usize, usize) {
        let mut cam_uniform = packet.camera;
        cam_uniform.light_count_pad[1] = (self.colour_cube_strength.clamp(0.0, 1.0) * 1000.0).round() as u32;
        self.queue.write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&cam_uniform));
        let mut lights_arr = [PointLightGpu { pos_radius: [0.0; 4], color_intensity: [0.0; 4] }; MAX_LIGHTS];
        for (i, l) in packet.point_lights.iter().take(MAX_LIGHTS).enumerate() {
            lights_arr[i] = *l;
        }
        self.queue.write_buffer(&self.lights_buf, 0, bytemuck::cast_slice(&lights_arr));

        let shadow_replacement = self.shadow_vb.write(&self.device, &self.queue, "ShadowVB", bytemuck::cast_slice(&packet.shadow_vertices));
        let sprite_replacement = self.sprite_vb.write(&self.device, &self.queue, "SpriteVB", bytemuck::cast_slice(&packet.sprite_vertices));
        for (old_bytes, new_bytes) in [shadow_replacement, sprite_replacement].into_iter().flatten() {
            self.account_allocation(new_bytes);
            self.account_release(old_bytes);
        }

        let mut draw_calls = 0usize;
        let mut triangles = 0usize;

        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("OpenDST Main Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: packet.clear_color[0] as f64,
                            g: packet.clear_color[1] as f64,
                            b: packet.clear_color[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: timestamps.map(|(query_set, start, _)| wgpu::RenderPassTimestampWrites {
                    query_set,
                    beginning_of_pass_write_index: Some(start),
                    end_of_pass_write_index: None,
                }),
                occlusion_query_set: None,
            });

            if let Some(ref vb) = self.terrain_vb {
                if self.terrain_vertex_count > 0 {
                    rp.set_pipeline(&self.terrain_pipeline);
                    rp.set_bind_group(0, &self.global_bg, &[]);
                    rp.set_bind_group(1, &self.ground_bg, &[]);
                    rp.set_vertex_buffer(0, vb.slice(..));
                    rp.draw(0..self.terrain_vertex_count, 0..1);
                    draw_calls += 1;
                    triangles += (self.terrain_vertex_count / 3) as usize;
                }
            }

            if !packet.shadow_vertices.is_empty() {
                let count = packet.shadow_vertices.len() as u32;
                rp.set_pipeline(&self.shadow_pipeline);
                rp.set_bind_group(0, &self.global_bg, &[]);
                rp.set_vertex_buffer(0, self.shadow_vb.buffer.slice(..));
                rp.draw(0..count, 0..1);
                draw_calls += 1;
                triangles += (count / 3) as usize;
            }

            if !packet.sprite_vertices.is_empty() && !packet.sprite_batches.is_empty() {
                rp.set_pipeline(&self.sprite_pipeline);
                rp.set_bind_group(0, &self.global_bg, &[]);
                rp.set_vertex_buffer(0, self.sprite_vb.buffer.slice(..));
                for batch in &packet.sprite_batches {
                    if batch.vertex_count == 0 {
                        continue;
                    }
                    let bg = self
                        .sprite_textures
                        .get(&batch.texture_id)
                        .map(|(_, b)| b)
                        .unwrap_or(&self.fallback_sprite_bg);
                    rp.set_bind_group(1, bg, &[]);
                    let end = (batch.vertex_start + batch.vertex_count).min(packet.sprite_vertices.len() as u32);
                    if end > batch.vertex_start {
                        rp.draw(batch.vertex_start..end, 0..1);
                        draw_calls += 1;
                        triangles += ((end - batch.vertex_start) / 3) as usize;
                    }
                }
            }
        }

        let mut hud_verts = if let Some(layout) = ui_layout {
            if replace_debug_hud {
                let mut v = Vec::with_capacity(layout.vertices.len() + extra_hud_verts.len());
                v.extend_from_slice(&layout.vertices);
                v.extend_from_slice(extra_hud_verts);
                v
            } else {
                let mut hud_with_stats = hud.clone();
                hud_with_stats.draw_calls = draw_calls + 1;
                hud_with_stats.triangles = triangles;
                let mut v = build_hud_vertices(&hud_with_stats, self.width, self.height);
                v.extend_from_slice(&layout.vertices);
                v.extend_from_slice(extra_hud_verts);
                v
            }
        } else {
            let mut hud_with_stats = hud.clone();
            hud_with_stats.draw_calls = draw_calls + 1;
            hud_with_stats.triangles = triangles;
            let mut v = build_hud_vertices(&hud_with_stats, self.width, self.height);
            v.extend_from_slice(extra_hud_verts);
            v
        };
        let mut ui_icon_verts: Vec<UiIconVertex> = Vec::new();
        let mut ui_icon_batches: Vec<(u32, u32, u32)> = Vec::new();
        if let Some(layout) = ui_layout {
            let vw = self.width.max(1) as f32;
            let vh = self.height.max(1) as f32;
            for q in &layout.textured_quads {
                let x0 = q.rect.x / vw * 2.0 - 1.0;
                let x1 = (q.rect.x + q.rect.w) / vw * 2.0 - 1.0;
                let y0 = 1.0 - q.rect.y / vh * 2.0;
                let y1 = 1.0 - (q.rect.y + q.rect.h) / vh * 2.0;
                let color = [1.0, 1.0, 1.0, 1.0];
                let tl = UiIconVertex { pos: [x0, y0], uv: [q.u0, q.v0], color };
                let tr = UiIconVertex { pos: [x1, y0], uv: [q.u1, q.v0], color };
                let bl = UiIconVertex { pos: [x0, y1], uv: [q.u0, q.v1], color };
                let br = UiIconVertex { pos: [x1, y1], uv: [q.u1, q.v1], color };
                let vstart = ui_icon_verts.len() as u32;
                ui_icon_verts.extend_from_slice(&[tl, bl, br, tl, br, tr]);
                if let Some(last) = ui_icon_batches.last_mut() {
                    if last.0 == q.texture_id && last.1 + last.2 == vstart {
                        last.2 += 6;
                        continue;
                    }
                }
                ui_icon_batches.push((q.texture_id, vstart, 6));
            }
        }
        if hud_verts.is_empty() && ui_icon_verts.is_empty() {
            return (draw_calls, triangles);
        }
        if !hud_verts.is_empty() {
            if let Some((old_bytes, new_bytes)) = self.hud_vb.write(&self.device, &self.queue, "HudVB", bytemuck::cast_slice(&hud_verts)) {
                self.account_allocation(new_bytes);
                self.account_release(old_bytes);
            }
        }
        if !ui_icon_verts.is_empty() {
            if let Some((old_bytes, new_bytes)) = self.ui_icon_vb.write(&self.device, &self.queue, "UiIconVB", bytemuck::cast_slice(&ui_icon_verts)) {
                self.account_allocation(new_bytes);
                self.account_release(old_bytes);
            }
        }
        hud_verts.shrink_to_fit();
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("OpenDST HUD Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timestamps.map(|(query_set, _, end)| wgpu::RenderPassTimestampWrites {
                    query_set,
                    beginning_of_pass_write_index: None,
                    end_of_pass_write_index: Some(end),
                }),
                occlusion_query_set: None,
            });
            if !hud_verts.is_empty() {
                rp.set_pipeline(&self.hud_pipeline);
                rp.set_vertex_buffer(0, self.hud_vb.buffer.slice(..));
                rp.draw(0..hud_verts.len() as u32, 0..1);
                draw_calls += 1;
                triangles += hud_verts.len() / 3;
            }
            if !ui_icon_verts.is_empty() {
                rp.set_pipeline(&self.ui_icon_pipeline);
                rp.set_vertex_buffer(0, self.ui_icon_vb.buffer.slice(..));
                for &(tex_id, vstart, vcount) in &ui_icon_batches {
                    let bg = self
                        .ui_icon_textures
                        .get(&tex_id)
                        .map(|(_, b)| b)
                        .unwrap_or(&self.fallback_sprite_bg);
                    rp.set_bind_group(0, bg, &[]);
                    rp.draw(vstart..vstart + vcount, 0..1);
                    draw_calls += 1;
                    triangles += (vcount / 3) as usize;
                }
            }
        }

        (draw_calls, triangles)
    }

    pub fn render_to_surface(
        &mut self,
        packet: &FrameRenderPacket,
        hud: &HudStats,
    ) -> Result<(usize, usize), String> {
        self.render_to_surface_with_ui(packet, hud, None, &[], false)
    }

    pub fn render_to_surface_with_ui(
        &mut self,
        packet: &FrameRenderPacket,
        hud: &HudStats,
        ui_layout: Option<&UiLayout>,
        extra_hud_verts: &[HudVertex],
        replace_debug_hud: bool,
    ) -> Result<(usize, usize), String> {
        let frame = {
            let surf = self
                .surface
                .as_ref()
                .ok_or_else(|| "当前渲染器为无头模式，无窗口 Surface".to_string())?;
            surf.get_current_texture()
                .map_err(|e| format!("获取 Surface 纹理失败: {e}"))?
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("SurfaceEncoder"),
            });
        let stats = self.record_frame_with_ui(
            &mut encoder,
            &view,
            packet,
            hud,
            ui_layout,
            extra_hud_verts,
            replace_debug_hud,
            None,
        );
        self.queue.submit(Some(encoder.finish()));
        frame.present();
        Ok(stats)
    }

    pub fn render_headless_no_readback(
        &mut self,
        packet: &FrameRenderPacket,
        hud: &HudStats,
    ) -> Result<(usize, usize), String> {
        let view = self
            .headless_color_view
            .clone()
            .ok_or_else(|| "当前渲染器非无头离屏模式".to_string())?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("HeadlessBenchEncoder"),
            });
        let stats = self.record_frame(&mut encoder, &view, packet, hud, None);
        self.queue.submit(Some(encoder.finish()));
        self.device.poll(wgpu::Maintain::Wait);
        Ok(stats)
    }

    pub fn render_headless_bench(
        &mut self,
        packet: &FrameRenderPacket,
        hud: &HudStats,
        frame_index: usize,
        capture_pixels: bool,
        input_started: Instant,
    ) -> Result<(Vec<u8>, usize, usize, f64, f64, f64), String> {
        let tex = self.headless_color.clone()
            .ok_or_else(|| "当前渲染器非无头离屏模式".to_string())?;
        let view = self.headless_color_view.clone()
            .ok_or_else(|| "无离屏视图".to_string())?;
        let readback_layout = if capture_pixels {
            let unpadded_bpr = self.width * 4;
            let padded_bpr = unpadded_bpr.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let byte_len = padded_bpr as u64 * self.height as u64;
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Benchmark Screenshot Readback"),
                size: byte_len,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.account_allocation(byte_len);
            Some((buffer, unpadded_bpr, padded_bpr, byte_len))
        } else {
            None
        };

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("HeadlessBenchmarkEncoder"),
        });
        let timestamp_query_set = self.timestamp_queries.clone();
        let query_pair = timestamp_query_set.as_ref().and_then(|query_set| {
            let first = frame_index.checked_rem(self.timestamp_frame_count)?.checked_mul(2)?;
            (first + 1 < self.timestamp_frame_count * 2)
                .then_some((query_set, first as u32, (first + 1) as u32))
        });
        let stats = self.record_frame(&mut encoder, &view, packet, hud, query_pair);
        if let Some((readback, _, padded_bpr, _)) = &readback_layout {
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(*padded_bpr),
                        rows_per_image: Some(self.height),
                    },
                },
                wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 },
            );
        }
        self.queue.submit(Some(encoder.finish()));
        let cpu_submit_ms = input_started.elapsed().as_secs_f64() * 1000.0;
        let fence_started = Instant::now();
        self.device.poll(wgpu::Maintain::Wait);
        let fence_completion_ms = fence_started.elapsed().as_secs_f64() * 1000.0;
        let input_latency_ms = input_started.elapsed().as_secs_f64() * 1000.0;

        let rgba = if let Some((readback, unpadded_bpr, padded_bpr, byte_len)) = readback_layout {
            let slice = readback.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            self.device.poll(wgpu::Maintain::Wait);
            rx.recv()
                .map_err(|e| format!("截图回读通道失败: {e}"))?
                .map_err(|e| format!("截图显存映射失败: {e:?}"))?;
            let mapped = slice.get_mapped_range();
            let mut rgba = Vec::with_capacity((unpadded_bpr * self.height) as usize);
            for row in 0..self.height as usize {
                let start = row * padded_bpr as usize;
                rgba.extend_from_slice(&mapped[start..start + unpadded_bpr as usize]);
            }
            drop(mapped);
            readback.unmap();
            self.account_release(byte_len);
            rgba
        } else {
            Vec::new()
        };
        Ok((rgba, stats.0, stats.1, cpu_submit_ms, fence_completion_ms, input_latency_ms))
    }

    pub fn render_headless_rgba(
        &mut self,
        packet: &FrameRenderPacket,
        hud: &HudStats,
    ) -> Result<(Vec<u8>, usize, usize), String> {
        self.render_headless_rgba_with_ui(packet, hud, None, &[], false)
    }

    pub fn render_headless_rgba_with_ui(
        &mut self,
        packet: &FrameRenderPacket,
        hud: &HudStats,
        ui_layout: Option<&UiLayout>,
        extra_hud_verts: &[HudVertex],
        replace_debug_hud: bool,
    ) -> Result<(Vec<u8>, usize, usize), String> {
        let tex = self
            .headless_color
            .clone()
            .ok_or_else(|| "当前渲染器非无头离屏模式".to_string())?;
        let view = self
            .headless_color_view
            .clone()
            .ok_or_else(|| "无离屏视图".to_string())?;
        let unpadded_bpr = self.width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ReadbackBuffer"),
            size: (padded_bpr * self.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("HeadlessReadbackEncoder"),
            });
        let (dc, tris) = self.record_frame_with_ui(
            &mut encoder,
            &view,
            packet,
            hud,
            ui_layout,
            extra_hud_verts,
            replace_debug_hud,
            None,
        );
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|e| format!("回读通道失败: {e}"))?
            .map_err(|e| format!("显存映射失败: {e:?}"))?;

        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((unpadded_bpr * self.height) as usize);
        for row in 0..self.height as usize {
            let start = row * padded_bpr as usize;
            rgba.extend_from_slice(&mapped[start..start + unpadded_bpr as usize]);
        }
        drop(mapped);
        readback.unmap();
        Ok((rgba, dc, tris))
    }
}

fn create_headless_color(device: &wgpu::Device, width: u32, height: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("HeadlessColorTarget"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("DepthBuffer"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    tex.create_view(&wgpu::TextureViewDescriptor::default())
}

fn resample_rgba(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    if sw == dw && sh == dh && src.len() == (sw * sh * 4) as usize {
        return src.to_vec();
    }
    let mut dst = vec![200u8; (dw * dh * 4) as usize];
    if sw == 0 || sh == 0 || src.len() < (sw * sh * 4) as usize {
        return dst;
    }
    for y in 0..dh {
        let sy = ((y as u64 * sh as u64) / dh as u64).min(sh as u64 - 1) as usize;
        for x in 0..dw {
            let sx = ((x as u64 * sw as u64) / dw as u64).min(sw as u64 - 1) as usize;
            let si = (sy * sw as usize + sx) * 4;
            let di = (y as usize * dw as usize + x as usize) * 4;
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    dst
}

fn build_ground_array_bg(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    layers: &GroundTextures,
) -> wgpu::BindGroup {
    const TARGET: u32 = 256;
    let layer_count = layers.diffuse.len().max(layers.noise.len()).max(1).min(128) as u32;
    let diffuse_view = create_ground_texture_array(device, queue, "VanillaGroundDiffuseArray", &layers.diffuse, layer_count, TARGET);
    let noise_view = create_ground_texture_array(device, queue, "VanillaGroundNoiseArray", &layers.noise, layer_count, TARGET);
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("GroundArrayBG"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&diffuse_view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&noise_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

fn create_ground_texture_array(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    layers: &[TextureUpload],
    layer_count: u32,
    target: u32,
) -> wgpu::TextureView {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: target, height: target, depth_or_array_layers: layer_count },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for layer_idx in 0..layer_count as usize {
        let pixels = layers
            .get(layer_idx)
            .filter(|up| up.width > 0 && up.height > 0)
            .map(|up| resample_rgba(&up.rgba, up.width, up.height, target, target))
            .unwrap_or_else(|| {
                let mut p = vec![0u8; (target * target * 4) as usize];
                for y in 0..target {
                    for x in 0..target {
                        let grain = 150 + ((x * 17 + y * 29 + layer_idx as u32 * 41) & 63);
                        let i = ((y * target + x) * 4) as usize;
                        p[i..i + 4].copy_from_slice(&[grain as u8, grain as u8, grain as u8, 255]);
                    }
                }
                p
            });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: 0, z: layer_idx as u32 },
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(target * 4),
                rows_per_image: Some(target),
            },
            wgpu::Extent3d { width: target, height: target, depth_or_array_layers: 1 },
        );
    }
    tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn create_sprite_texture_bg(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    up: &TextureUpload,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&up.label),
        size: wgpu::Extent3d { width: up.width, height: up.height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &up.rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(up.width * 4),
            rows_per_image: Some(up.height),
        },
        wgpu::Extent3d { width: up.width, height: up.height, depth_or_array_layers: 1 },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(&up.label),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    });
    (tex, bg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{SpriteBatch, TimeOfDay};

    #[test]
    fn headless_gpu_renders_nonblack_frame() {
        let mut r = WgpuRenderer::new_headless(640, 360).expect("init headless GPU");
        eprintln!("GPU Adapter: {}", r.adapter_name());
        r.upload_terrain_mesh(&[
            TerrainBlendVertex { pos: [-10.0, 0.0, -10.0], uv: [0.0, 0.0], color_a: [0.45, 0.62, 0.30, 1.0], color_b: [0.45, 0.62, 0.30, 1.0], layer_a: 0, layer_b: 0, signed_edge_distance: 0.0 },
            TerrainBlendVertex { pos: [ 10.0, 0.0, -10.0], uv: [2.0, 0.0], color_a: [0.45, 0.62, 0.30, 1.0], color_b: [0.45, 0.62, 0.30, 1.0], layer_a: 0, layer_b: 0, signed_edge_distance: 0.0 },
            TerrainBlendVertex { pos: [ 10.0, 0.0,  10.0], uv: [2.0, 2.0], color_a: [0.45, 0.62, 0.30, 1.0], color_b: [0.45, 0.62, 0.30, 1.0], layer_a: 0, layer_b: 0, signed_edge_distance: 0.0 },
            TerrainBlendVertex { pos: [-10.0, 0.0, -10.0], uv: [0.0, 0.0], color_a: [0.45, 0.62, 0.30, 1.0], color_b: [0.45, 0.62, 0.30, 1.0], layer_a: 0, layer_b: 0, signed_edge_distance: 0.0 },
            TerrainBlendVertex { pos: [ 10.0, 0.0,  10.0], uv: [2.0, 2.0], color_a: [0.45, 0.62, 0.30, 1.0], color_b: [0.45, 0.62, 0.30, 1.0], layer_a: 0, layer_b: 0, signed_edge_distance: 0.0 },
            TerrainBlendVertex { pos: [-10.0, 0.0,  10.0], uv: [0.0, 2.0], color_a: [0.45, 0.62, 0.30, 1.0], color_b: [0.45, 0.62, 0.30, 1.0], layer_a: 0, layer_b: 0, signed_edge_distance: 0.0 },
        ]);
        r.upload_sprite_textures(&[TextureUpload {
            id: 1,
            label: "test_sprite".into(),
            width: 2,
            height: 2,
            rgba: vec![235, 80, 50, 255, 240, 200, 60, 255, 60, 190, 90, 255, 70, 140, 235, 255],
        }]);
        let eye = glam::Vec3::new(0.0, 10.0, 14.0);
        let view = glam::Mat4::look_at_rh(eye, glam::Vec3::ZERO, glam::Vec3::Y);
        let proj = glam::Mat4::perspective_rh(36.0_f32.to_radians(), 640.0 / 360.0, 0.5, 500.0);
        let packet = FrameRenderPacket {
            camera: CameraUniform {
                view_proj: (proj * view).to_cols_array_2d(),
                camera_pos: [eye.x, eye.y, eye.z, 1.0],
                camera_right: [1.0, 0.0, 0.0, 0.0],
                ambient_color: [0.95, 0.92, 0.86, 1.0],
                sun_dir_shadow: [0.6, -0.8, 0.3, 0.4],
                light_count_pad: [1, 0, 0, 0],
            },
            clear_color: [0.08, 0.18, 0.25],
            point_lights: vec![PointLightGpu { pos_radius: [0.0, 1.0, 0.0, 8.0], color_intensity: [1.0, 0.6, 0.2, 1.2] }],
            shadow_vertices: vec![
                SpriteVertex { pos: [-1.0, 0.02, -1.0], uv: [0.0, 0.0], color: [0.0, 0.0, 0.0, 0.4] },
                SpriteVertex { pos: [ 1.5, 0.02, -1.0], uv: [0.0, 0.0], color: [0.0, 0.0, 0.0, 0.4] },
                SpriteVertex { pos: [ 1.5, 0.02,  1.0], uv: [0.0, 0.0], color: [0.0, 0.0, 0.0, 0.4] },
            ],
            sprite_vertices: vec![
                SpriteVertex { pos: [-1.2, 0.0, 0.0], uv: [0.0, 1.0], color: [1.0; 4] },
                SpriteVertex { pos: [ 1.2, 0.0, 0.0], uv: [1.0, 1.0], color: [1.0; 4] },
                SpriteVertex { pos: [ 0.0, 3.0, 0.0], uv: [0.5, 0.0], color: [1.0; 4] },
            ],
            sprite_batches: vec![SpriteBatch { texture_id: 1, vertex_start: 0, vertex_count: 3 }],
            visible_entities: 1,
            total_entities: 1,
        };
        let hud = HudStats {
            fps: 240.0,
            p1_low_fps: 200.0,
            frame_ms: 4.1,
            visible_entities: 1,
            total_entities: 1,
            draw_calls: 4,
            triangles: 10,
            heading_deg: 45.0,
            zoom: 14.0,
            time_of_day: TimeOfDay::Day,
            world_label: "GPU_SMOKE".into(),
            gameplay: None,
        };
        let (rgba, dc, tris) = r.render_headless_rgba(&packet, &hud).expect("render headless frame");
        assert_eq!(rgba.len(), 640 * 360 * 4);
        assert!(dc >= 4);
        assert!(tris >= 4);
        let mut unique = std::collections::HashSet::new();
        for px in rgba.chunks_exact(4).step_by(31) {
            unique.insert((px[0] / 8, px[1] / 8, px[2] / 8));
        }
        eprintln!("Headless GPU smoke PASS: dc={}, tris={}, unique_color_buckets={}", dc, tris, unique.len());
        assert!(unique.len() >= 8, "rendered frame looks flat/blank: only {} color buckets", unique.len());
    }
}
