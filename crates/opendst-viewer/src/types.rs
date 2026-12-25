use bytemuck::{Pod, Zeroable};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeOfDay {
    Day,
    Dusk,
    Night,
}

impl TimeOfDay {
    pub fn next(self) -> Self {
        match self {
            Self::Day => Self::Dusk,
            Self::Dusk => Self::Night,
            Self::Night => Self::Day,
        }
    }

    pub fn label_ascii(self) -> &'static str {
        match self {
            Self::Day => "DAY",
            Self::Dusk => "DUSK",
            Self::Night => "NIGHT",
        }
    }

    /// (ambient_rgb, sun_rgb, sun_dir_xyz, shadow_alpha, sky_clear_rgb)
    pub fn lighting_params(self) -> ([f32; 3], [f32; 3], [f32; 3], f32, [f32; 3]) {
        match self {
            Self::Day => (
                [0.98, 0.96, 0.91],
                [1.00, 0.97, 0.88],
                [0.62, -0.78, 0.36],
                0.42,
                [0.09, 0.21, 0.29],
            ),
            Self::Dusk => (
                [0.72, 0.56, 0.46],
                [0.98, 0.64, 0.36],
                [0.86, -0.48, 0.42],
                0.52,
                [0.08, 0.12, 0.19],
            ),
            Self::Night => (
                [0.24, 0.30, 0.46],
                [0.34, 0.44, 0.68],
                [-0.52, -0.74, -0.40],
                0.35,
                [0.03, 0.05, 0.09],
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraMode {
    Base,
    Overview,
    Showcase,
}

/// GPU 统一缓冲：相机、光照与时间参数（16B 对齐）
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub camera_right: [f32; 4],
    pub ambient_color: [f32; 4], // rgb + time_sec
    pub sun_dir_shadow: [f32; 4], // xyz + shadow_alpha
    pub light_count_pad: [u32; 4], // x = active point lights (<=16)
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PointLightGpu {
    pub pos_radius: [f32; 4],   // xyz world pos, w = radius
    pub color_intensity: [f32; 4], // rgb color, w = intensity
}

/// 地面地形网格顶点
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct TerrainVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4], // biome tint (rgb) + is_ocean (a: 1.0=land, 0.0=ocean)
    pub tex_layer: u32,  // 0..N ground texture layer index
}

/// 2.5D 骨骼动画实体与阴影共用顶点（预评估后直接提交 GPU 批渲染）
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SpriteVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

/// 需上传到 GPU 纹理缓存的一张 Klei 图集（top-down RGBA8）
#[derive(Debug, Clone)]
pub struct TextureUpload {
    pub id: u32,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 按纹理 ID 合并好的批次绘制范围（引用 `FrameRenderPacket::sprite_vertices`）
#[derive(Debug, Clone, Copy)]
pub struct SpriteBatch {
    pub texture_id: u32,
    pub vertex_start: u32,
    pub vertex_count: u32,
}

/// 交给渲染器的 HUD 遥测快照（纯 ASCII 友好，内置 8x8 位图字体零外依赖渲染）
#[derive(Debug, Clone)]
pub struct HudStats {
    pub fps: f32,
    pub p1_low_fps: f32,
    pub frame_ms: f32,
    pub visible_entities: usize,
    pub total_entities: usize,
    pub draw_calls: usize,
    pub triangles: usize,
    pub heading_deg: f32,
    pub zoom: f32,
    pub time_of_day: TimeOfDay,
    pub world_label: String,
}

/// Optional survival telemetry rendered separately from the legacy performance HUD.
///
/// Keeping this payload independent preserves every existing `HudStats` struct literal
/// in the scene, renderer, and executable while the playable loop is integrated.
#[derive(Debug, Clone)]
pub struct SurvivalHudData {
    pub hp: f32,
    pub max_hp: f32,
    pub hunger: f32,
    pub max_hunger: f32,
    pub sanity: f32,
    pub max_sanity: f32,
    pub temperature_c: f32,
    pub day_num: u32,
    pub season_label: String,
    pub phase_label: String,
    pub clock_pct: f32,
    pub charlie_danger_pct: f32,
    pub equipped_hand: Option<String>,
    pub equipped_body: Option<String>,
    pub hotbar_slots: Vec<(String, u16)>,
    pub active_mods_count: usize,
    pub net_status: String,
    pub action_hint: String,
}

/// 每帧由 Scene 构建、交给 wgpu Renderer 绘制的完整只读数据包
#[derive(Debug, Clone)]
pub struct FrameRenderPacket {
    pub camera: CameraUniform,
    pub clear_color: [f32; 3],
    pub point_lights: Vec<PointLightGpu>,
    pub shadow_vertices: Vec<SpriteVertex>,
    pub sprite_vertices: Vec<SpriteVertex>,
    pub sprite_batches: Vec<SpriteBatch>,
    pub visible_entities: usize,
    pub total_entities: usize,
}
