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
    pub ambient_color: [f32; 4],   // rgb + time_sec
    pub sun_dir_shadow: [f32; 4],  // xyz + shadow_alpha
    pub light_count_pad: [u32; 4], // x = active point lights (<=16)
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct PointLightGpu {
    pub pos_radius: [f32; 4],      // xyz world pos, w = radius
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

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct HudVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct UiIconVertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

/// 交给渲染器的 HUD 遥测快照（纯 ASCII 友好，内置 5x7 位图字体零外依赖渲染）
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
    pub gameplay: Option<GameplayHudState>,
}

#[derive(Debug, Clone)]
pub struct V07HudState {
    pub season: u8,
    pub season_day: u16,
    pub ambient_temp_c_x10: i16,
    pub player_temp_c_x10: i16,
    pub wetness_u8: u8,
    pub rain_rate_u8: u8,
    pub current_tile_id: u16,
    pub head_item: u8,
    pub head_uses: u16,
    pub backpack_item_count: u8,
    pub chest_item_count: u8,
    pub farm_stage: u8,
    pub farm_growth_u8: u8,
    pub biomes_visited_mask: u16,
    pub minimap_vertices: Vec<HudVertex>,
    pub reconnected_banner: bool,
}

#[derive(Debug, Clone)]
pub struct V08RaidHudState {
    pub player_slot: u8,
    pub connected_players: u8,
    pub life_state: u8,
    pub health_penalty_pct: u8,
    pub freeze_timer_ds: u8,
    pub sleep_timer_ds: u8,
    pub reviving_progress_u8: u8,
    pub revival_count: u16,
    pub last_revive_method: u8,
    pub hound_wave_state: u8,
    pub hound_wave_index: u16,
    pub hounds_alive: u8,
    pub hounds_killed: u16,
    pub waves_cleared: u16,
    pub boss_kind: u8,
    pub boss_hp: f32,
    pub boss_max_hp: f32,
    pub boss_phase: u8,
    pub boss_state: u8,
    pub boss_killed: bool,
    pub deerclops_eyeball_looted: bool,
    pub bearger_verified: bool,
    pub own_boss_damage_dealt: f32,
    pub boss_sanity_aura_active: bool,
    pub chest_version: u64,
    pub chest_conflicts_arbitrated: u32,
    pub chest_items_duplicated: u16,
    pub chest_conservation_ok: bool,
    pub last_cas_accepted: bool,
    pub last_cas_conflict_reason: u8,
    pub reconnected_banner: bool,
}

#[derive(Debug, Clone)]
pub struct V09CaveHudState {
    pub shard_id: u16,
    pub shard_kind: u8,
    pub migration_epoch: u64,
    pub migrations_completed: u32,
    pub active_portal_id: u32,
    pub sinkhole_beam_active: bool,
    pub in_cave_light: bool,
    pub lantern_equipped: bool,
    pub lantern_lit: bool,
    pub lantern_fuel_s: f32,
    pub miner_hat_equipped: bool,
    pub miner_hat_lit: bool,
    pub miner_hat_fuel_s: f32,
    pub wormlight_remaining_s: f32,
    pub quake_phase: u8,
    pub quake_count: u32,
    pub quake_drops_spawned: u32,
    pub lightbulbs_picked: u32,
    pub bats_alive: u16,
    pub bats_killed: u16,
    pub sanity_rate_x1000: i16,
    pub item_count_total: u16,
    pub duplicate_item_uids: u16,
    pub max_simultaneous_shards: u8,
    pub rollback_errors: u16,
    pub item_conservation_hash_short: String,
    pub peer_connected: bool,
    pub peer_save_ack_ok: bool,
    pub head_item: u8,
    pub head_uses: u16,
    pub ambient_temp_c_x10: i16,
    pub player_temp_c_x10: i16,
    pub wetness_u8: u8,
    pub reconnected_banner: bool,
}

#[derive(Debug, Clone)]
pub struct V10ParityHudState {
    pub character_id: u8,
    pub wolfgang_form: u8,
    pub abigail_active: bool,
    pub abigail_hp: f32,
    pub wx78_gears_eaten: u16,
    pub lighter_fuel_s: f32,
    pub beard_days: u16,
    pub prototyped_mask_u64: u64,
    pub highest_tech_tier: u8,
    pub has_researchlab2: bool,
    pub has_researchlab4: bool,
    pub audio_events_emitted: u32,
    pub last_audio_event_kind: u8,
    pub characters_verified_mask: u8,
    pub anim_state_transitions: u32,
    pub revealed_chunks_count: u16,
    pub wickerbottom_book_uses: u16,
    pub panflute_used: bool,
    pub tent_blocked_wickerbottom: bool,
    pub head_item: u8,
    pub head_uses: u16,
    pub minimap_vertices: Vec<HudVertex>,
    pub show_minimap: bool,
    pub reconnected_banner: bool,
}

#[derive(Debug, Clone)]
pub struct GameplayHudState {
    pub hp: f32,
    pub max_hp: f32,
    pub hunger: f32,
    pub max_hunger: f32,
    pub sanity: f32,
    pub max_sanity: f32,
    pub day_count: u32,
    pub phase: u8,
    pub phase_progress: f32,
    pub in_light: bool,
    pub charlie_warning: bool,
    pub hands_item: u8,
    pub hands_uses: u16,
    pub body_item: u8,
    pub body_uses: u16,
    pub tech_tier: u8,
    pub charlie_hits: u16,
    pub craftable_mask: u16,
    pub prototyped_mask: u16,
    pub prompt_kind: u8,
    pub slots: [(u8, u16); 15],
    pub cookpot_slots: [u8; 4],
    pub cookpot_progress_u8: u8,
    pub cookpot_result: u8,
    pub kills: u16,
    pub v07: Option<V07HudState>,
    pub v08: Option<V08RaidHudState>,
    pub v09: Option<V09CaveHudState>,
    pub v10: Option<V10ParityHudState>,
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
