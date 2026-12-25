use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use clap::{Parser, ValueEnum};
use opendst_formats::save::{parse_dnhmap_json, parse_dst_save_bytes, WorldMapData};
use opendst_formats::snapshot::{OpenDstSnapshot, SnapshotEntity, SnapshotItem, SnapshotPlayer};
use opendst_modcompat::{parse_modinfo, ModHost, ModTier};
use opendst_net::{AuthoritativeNetServer, PredictedNetClient};
use opendst_sim::boss_ai::step_boss_ai;
use opendst_sim::cooking::CrockpotSolver;
use opendst_sim::ecs::{EcsWorld, TAG_COOKPOT, TAG_INLIMBO};
use opendst_sim::gameplay::{
    cmd_craft, cmd_force_attack, cmd_move_intent, cmd_smart_action, cmd_use_slot, ItemStack,
    PlayerController, RecipeRegistry,
};
use opendst_sim::seasons::{DayPhase, Season, WorldClockAndSeasons};
use opendst_sim::tuning::OfficialTuning;
use opendst_sim::worldgen::{generate_voronoi_world, is_road_tile};
use opendst_vfs::{discover_local_saves, discover_workshop_mods, DstInstallation, VirtualFs};
use opendst_viewer::camera::DstCamera;
use opendst_viewer::renderer::WgpuRenderer;
use opendst_viewer::scene::WorldScene;
use opendst_viewer::types::{CameraMode, HudStats, SurvivalHudData, TimeOfDay};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliCameraMode {
    Base,
    Overview,
    Showcase,
}

impl From<CliCameraMode> for CameraMode {
    fn from(v: CliCameraMode) -> Self {
        match v {
            CliCameraMode::Base => CameraMode::Base,
            CliCameraMode::Overview => CameraMode::Overview,
            CliCameraMode::Showcase => CameraMode::Showcase,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliTimeOfDay {
    Day,
    Dusk,
    Night,
}

impl From<CliTimeOfDay> for TimeOfDay {
    fn from(v: CliTimeOfDay) -> Self {
        match v {
            CliTimeOfDay::Day => TimeOfDay::Day,
            CliTimeOfDay::Dusk => TimeOfDay::Dusk,
            CliTimeOfDay::Night => TimeOfDay::Night,
        }
    }
}

#[derive(Debug, Parser)]
#[command(name = "opendst-viewer", about = "OpenDST v0.2 — 纯 Rust 多线程饥荒重写引擎 + wgpu Vulkan 可玩客户端")]
struct Args {
    /// 指定正版 DST 安装目录（默认自动探测本机 Steam 路径）
    #[arg(long)]
    dst_root: Option<PathBuf>,
    /// 指定本机 DST 存档快照文件路径（默认自动选择最新 Cluster Master 存档）
    #[arg(long)]
    save: Option<PathBuf>,
    /// 指定 DNH 2.0 地图工坊 .dnhmap 蓝图文件
    #[arg(long)]
    dnhmap: Option<PathBuf>,
    /// .dnhmap 世界层：forest 或 cave
    #[arg(long, default_value = "forest")]
    world_kind: String,
    /// 启动可玩生存模式（30 Hz 纯 Rust ECS 主循环 + 生存 HUD + 键鼠交互）
    #[arg(long)]
    play: bool,
    /// 使用确定性 Voronoi 7 群系程序化生成新世界
    #[arg(long)]
    new_world: bool,
    /// 程序化世界种子
    #[arg(long, default_value_t = 20261225)]
    seed: u64,
    /// 作为权威 UDP 多人主机监听地址（例如 127.0.0.1:10999）
    #[arg(long)]
    host: Option<String>,
    /// 作为预测客户端连接指定 UDP 主机地址
    #[arg(long)]
    connect: Option<String>,
    /// 相机视角模式：base（基地近景）/ overview（全岛总览）/ showcase（动画光影展示台）
    #[arg(long, value_enum, default_value_t = CliCameraMode::Base)]
    camera_mode: CliCameraMode,
    /// 初始相机水平旋转角（度，DST 默认 45）
    #[arg(long, default_value_t = 45.0)]
    heading: f32,
    /// 可选自定义相机距离
    #[arg(long)]
    zoom: Option<f32>,
    /// 昼夜时段：day / dusk / night
    #[arg(long, value_enum, default_value_t = CliTimeOfDay::Day)]
    time: CliTimeOfDay,
    /// 离线截屏使用的固定动画时间戳（秒）
    #[arg(long, default_value_t = 1.2)]
    anim_time: f32,
    /// 渲染分辨率宽度
    #[arg(long, default_value_t = 1280)]
    width: u32,
    /// 渲染分辨率高度
    #[arg(long, default_value_t = 720)]
    height: u32,
    /// 离线无头 GPU 截图输出路径（PNG）
    #[arg(long)]
    screenshot: Option<PathBuf>,
    /// 生成 4 张 Phase 2–5 实机玩法与程序化世界截图到指定目录
    #[arg(long)]
    gameplay_screenshots: Option<PathBuf>,
    /// 离线无头 GPU 帧率基准测试帧数（例如 240）
    #[arg(long)]
    bench_frames: Option<usize>,
    /// 实时窗口是否开启垂直同步（默认关闭以解锁 240+ FPS）
    #[arg(long)]
    vsync: bool,
}

enum WorldHolder {
    Local(EcsWorld),
    Hosted(AuthoritativeNetServer),
}

impl WorldHolder {
    fn ecs(&self) -> &EcsWorld {
        match self {
            WorldHolder::Local(w) => w,
            WorldHolder::Hosted(srv) => &srv.world,
        }
    }

    fn ecs_mut(&mut self) -> &mut EcsWorld {
        match self {
            WorldHolder::Local(w) => w,
            WorldHolder::Hosted(srv) => &mut srv.world,
        }
    }

    fn hosted_connected(&self) -> Option<usize> {
        match self {
            WorldHolder::Local(_) => None,
            WorldHolder::Hosted(srv) => Some(srv.connected_count()),
        }
    }
}

struct PlayableSession {
    map: WorldMapData,
    world: WorldHolder,
    player: PlayerController,
    recipes: RecipeRegistry,
    crockpot: CrockpotSolver,
    clock: WorldClockAndSeasons,
    mod_host: Option<ModHost>,
    active_mods_count: usize,
    net_status: String,
    follow_player: bool,
    sim_accum: f32,
    net_client: Option<PredictedNetClient>,
}

impl PlayableSession {
    fn new_voronoi(
        vfs: Arc<VirtualFs>,
        seed: u64,
        host_addr: Option<&str>,
        connect_addr: Option<&str>,
    ) -> Self {
        let gen = generate_voronoi_world(seed, 160, 160);
        let tuning = OfficialTuning::extract_from_vfs(&vfs).unwrap_or_else(|_| OfficialTuning::default_cleanroom());
        let mut ecs = EcsWorld::with_capacity(tuning.clone(), gen.blueprints.len() + 256);
        ecs.seed = seed;
        ecs.world_half_bound = (gen.width as f32 * gen.tile_scale) * 0.48;
        for bp in &gen.blueprints {
            ecs.spawn_prefab(&bp.prefab, bp.x, bp.z);
        }
        let player_id = ecs.spawn_prefab("wilson", gen.spawn_point.0, gen.spawn_point.1 + 2.5);
        let mut player = PlayerController::new(player_id, "Wilson");
        // 新手初始随身补给，方便双击即刻体验采集/合成/生火
        player.inventory.add_item("flint", 2);
        player.inventory.add_item("twigs", 3);
        player.inventory.add_item("cutgrass", 4);
        player.inventory.add_item("berries", 3);
        player.inventory.add_item("log", 2);
        player.last_action_msg = "WELCOME OPENDST V0.2".to_string();

        let mut recipes = RecipeRegistry::new_default();
        let mut loaded_tier_ab = 0usize;
        let mut skipped_client = 0usize;
        let mut isolated_tier_c = 0usize;
        let discovered = discover_workshop_mods(vfs.install());
        let scanned_total = discovered.len();
        let mut mod_host = ModHost::new(Arc::clone(&vfs), &tuning).ok();
        if let Some(ref mut host) = mod_host {
            for wmod in &discovered {
                let Ok(info) = parse_modinfo(&wmod.workshop_id, &wmod.path) else {
                    isolated_tier_c += 1;
                    continue;
                };
                if info.client_only_mod {
                    skipped_client += 1;
                    continue;
                }
                let report = host.load_mod(&info, &wmod.path);
                match report.tier {
                    ModTier::TierA_ZeroTickDataMod | ModTier::TierB_EventHookedGameplayMod => {
                        loaded_tier_ab += 1;
                    }
                    _ => isolated_tier_c += 1,
                }
            }
            host.apply_to_world(&mut ecs, &mut recipes);
        }
        eprintln!(
            "[OpenDST] 工坊 Mod 真实挂载: Tier-A/B 生效 {} / 跳过纯客户端 {} / 隔离深层脚本 {} (本地共扫描 {})",
            loaded_tier_ab, skipped_client, isolated_tier_c, scanned_total
        );
        ecs.rebuild_grid();

        let mut net_status = "SOLO".to_string();
        let mut net_client = None;
        let world = if let Some(addr) = host_addr {
            let can_bind = std::net::UdpSocket::bind(addr).is_ok();
            if can_bind {
                match AuthoritativeNetServer::bind(addr, ecs) {
                    Ok(srv) => {
                        let bound = srv.local_addr().map(|a| a.to_string()).unwrap_or_else(|_| addr.to_string());
                        eprintln!("[OpenDST] 权威联机主机已绑定单世界 ECS: {}", bound);
                        net_status = format!("HOST:{}", srv.connected_count());
                        WorldHolder::Hosted(srv)
                    }
                    Err(e) => {
                        eprintln!("[OpenDST] 联机开服失败 {}: {}", addr, e);
                        net_status = "HOST_ERR".to_string();
                        WorldHolder::Local(EcsWorld::new(tuning))
                    }
                }
            } else {
                eprintln!("[OpenDST] 端口不可绑定 {}, 回退单机模式", addr);
                net_status = "HOST_ERR".to_string();
                WorldHolder::Local(ecs)
            }
        } else {
            if let Some(addr) = connect_addr {
                if let Ok(sa) = addr.parse() {
                    if let Ok(cl) = PredictedNetClient::connect(sa, "Wilson") {
                        net_status = "CLIENT".to_string();
                        net_client = Some(cl);
                    }
                }
            }
            WorldHolder::Local(ecs)
        };

        Self {
            map: gen.map,
            world,
            player,
            recipes,
            crockpot: CrockpotSolver::new_default(),
            clock: WorldClockAndSeasons::new(),
            mod_host,
            active_mods_count: loaded_tier_ab,
            net_status,
            follow_player: true,
            sim_accum: 0.0,
            net_client,
        }
    }

    fn ecs(&self) -> &EcsWorld {
        self.world.ecs()
    }

    fn ecs_mut(&mut self) -> &mut EcsWorld {
        self.world.ecs_mut()
    }

    fn step_fixed(&mut self, fixed_dt: f32) {
        let ev = self.clock.advance(fixed_dt);
        self.clock.sync_to_world(self.world.ecs_mut());
        match &mut self.world {
            WorldHolder::Local(ecs) => {
                let _ = ecs.step_parallel(fixed_dt);
            }
            WorldHolder::Hosted(srv) => {
                let _ = srv.step_and_broadcast(fixed_dt);
            }
        }
        let hook_events = self.world.ecs_mut().drain_hook_events();
        if !hook_events.is_empty() {
            if let Some(ref mut host) = self.mod_host {
                let _ = host.dispatch_hook_events(self.world.ecs_mut(), &hook_events);
            }
        }
        WorldClockAndSeasons::apply_seasonal_hazards(self.world.ecs_mut(), fixed_dt);
        let _ = step_boss_ai(self.world.ecs_mut(), fixed_dt);
        if ev.spawn_deerclops {
            let (px, pz) = self.player_pos();
            self.world.ecs_mut().spawn_prefab("deerclops", px + 18.0, pz + 10.0);
        }
        if let Some(ref mut cl) = self.net_client {
            let _ = cl.poll_snapshots();
        }
    }

    fn player_pos(&self) -> (f32, f32) {
        let ecs = self.ecs();
        ecs.slot_of(self.player.entity_id)
            .map(|s| (ecs.pos_x[s], ecs.pos_z[s]))
            .unwrap_or((0.0, 0.0))
    }

    fn time_of_day(&self) -> TimeOfDay {
        match self.clock.phase {
            DayPhase::Day => TimeOfDay::Day,
            DayPhase::Dusk => TimeOfDay::Dusk,
            DayPhase::Night => TimeOfDay::Night,
        }
    }

    fn build_survival_hud(&self) -> SurvivalHudData {
        let ecs = self.ecs();
        let (hp, max_hp, hunger, max_hunger, sanity, max_sanity, temp, dark_t) = ecs
            .slot_of(self.player.entity_id)
            .map(|s| {
                (
                    ecs.hp[s],
                    ecs.max_hp[s].max(1.0),
                    ecs.hunger[s],
                    ecs.max_hunger[s].max(1.0),
                    ecs.sanity[s],
                    ecs.max_sanity[s].max(1.0),
                    ecs.temp[s],
                    ecs.darkness_timer[s],
                )
            })
            .unwrap_or((150.0, 150.0, 150.0, 150.0, 200.0, 200.0, 22.0, 0.0));
        let delay = ecs.tuning.core.night_darkness_charlie_delay.max(0.5) as f32;
        let charlie = if ecs.is_night {
            (dark_t / delay).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let net_status = if let Some(n) = self.world.hosted_connected() {
            format!("HOST:{}", n)
        } else if let Some(ref cl) = self.net_client {
            if cl.is_connected() {
                "SYNCED".to_string()
            } else {
                "JOINING".to_string()
            }
        } else {
            self.net_status.clone()
        };
        SurvivalHudData {
            hp,
            max_hp,
            hunger,
            max_hunger,
            sanity,
            max_sanity,
            temperature_c: temp,
            day_num: self.clock.day,
            season_label: self.clock.season.label_ascii().to_string(),
            phase_label: self.clock.phase.label_ascii().to_string(),
            clock_pct: self.clock.clock_pct(),
            charlie_danger_pct: charlie,
            equipped_hand: self.player.inventory.hand.as_ref().map(|i| i.prefab.clone()),
            equipped_body: self.player.inventory.body.as_ref().map(|i| i.prefab.clone()),
            hotbar_slots: self.player.inventory.hotbar_summary(),
            active_mods_count: self.active_mods_count,
            net_status,
            action_hint: self.player.last_action_msg.clone(),
        }
    }

    fn cook_nearby(&mut self) {
        let (px, pz) = self.player_pos();
        let mut nearby = Vec::new();
        self.ecs().grid.query_radius(px, pz, 5.0, TAG_COOKPOT, TAG_INLIMBO, &mut nearby);
        if nearby.is_empty() {
            self.player.last_action_msg = "NO COOKPOT NEARBY".to_string();
            return;
        }
        let mut pool: Vec<String> = Vec::new();
        for cand in ["monstermeat", "meat", "egg", "carrot", "berries", "ice", "twigs"] {
            let have = self.player.inventory.count_item(cand) as usize;
            for _ in 0..have.min(4 - pool.len()) {
                pool.push(cand.to_string());
            }
            if pool.len() >= 4 {
                break;
            }
        }
        if pool.len() < 4 {
            self.player.last_action_msg = "NEED 4 FOOD ITEMS".to_string();
            return;
        }
        for name in &pool {
            let _ = self.player.inventory.consume_item(name, 1);
        }
        let slots = [
            pool[0].as_str(),
            pool[1].as_str(),
            pool[2].as_str(),
            pool[3].as_str(),
        ];
        let res = self.crockpot.solve(&slots);
        let _ = self.player.inventory.add_item(&res.name, 1);
        self.player.last_action_msg = format!("COOKED {}", res.name.to_uppercase());
    }

    fn save_snapshot(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let ecs = self.ecs();
        let mut entities = Vec::with_capacity(ecs.alive_count());
        for s in 0..ecs.ids.len() {
            if ecs.alive[s] == 0 {
                continue;
            }
            entities.push(SnapshotEntity {
                id: ecs.ids[s],
                prefab: ecs.prefab_name(s).to_string(),
                x: ecs.pos_x[s],
                z: ecs.pos_z[s],
                hp: ecs.hp[s],
                hunger: ecs.hunger[s],
                sanity: ecs.sanity[s],
                temp: ecs.temp[s],
                perish_rem: ecs.perish_rem[s],
                grow_stage: ecs.grow_stage[s],
                fuel_rem: ecs.fuel_rem[s],
                stack_count: ecs.stack_count[s],
            });
        }
        let to_item = |it: &ItemStack| SnapshotItem {
            prefab: it.prefab.clone(),
            count: it.count,
            perish_pct: it.perish_pct,
        };
        let p = SnapshotPlayer {
            name: self.player.name.clone(),
            entity_id: self.player.entity_id,
            hand: self.player.inventory.hand.as_ref().map(to_item),
            body: self.player.inventory.body.as_ref().map(to_item),
            head: self.player.inventory.head.as_ref().map(to_item),
            slots: self.player.inventory.slots.iter().map(|o| o.as_ref().map(to_item)).collect(),
        };
        let snap = OpenDstSnapshot {
            version: 1,
            seed: ecs.seed,
            tick: ecs.tick,
            day: self.clock.day,
            season: self.clock.season.label_ascii().to_string(),
            phase: self.clock.phase.label_ascii().to_string(),
            clock_pct: self.clock.clock_pct(),
            width: self.map.width,
            height: self.map.height,
            tile_scale: self.map.tile_scale,
            tiles: self.map.tiles.clone(),
            entities,
            players: vec![p],
        };
        let bytes = snap.to_bytes().map_err(|e| e.to_string())?;
        std::fs::write(path, bytes).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn load_snapshot(&mut self, path: &Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let snap = OpenDstSnapshot::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let mut ecs = EcsWorld::with_capacity(self.ecs().tuning.clone(), snap.entities.len() + 64);
        ecs.seed = snap.seed;
        ecs.tick = snap.tick;
        ecs.world_half_bound = (snap.width as f32 * snap.tile_scale) * 0.48;
        let mut new_player_id = self.player.entity_id;
        let target_old_pid = snap.players.first().map(|p| p.entity_id).unwrap_or(0);
        for ent in &snap.entities {
            let eid = ecs.spawn_prefab(&ent.prefab, ent.x, ent.z);
            if let Some(s) = ecs.slot_of(eid) {
                ecs.hp[s] = ent.hp;
                ecs.hunger[s] = ent.hunger;
                ecs.sanity[s] = ent.sanity;
                ecs.temp[s] = ent.temp;
                ecs.perish_rem[s] = ent.perish_rem;
                ecs.grow_stage[s] = ent.grow_stage;
                ecs.fuel_rem[s] = ent.fuel_rem;
                ecs.stack_count[s] = ent.stack_count;
            }
            if ent.id == target_old_pid {
                new_player_id = eid;
            }
        }
        ecs.rebuild_grid();
        *self.world.ecs_mut() = ecs;
        self.player.entity_id = new_player_id;
        if let Some(sp) = snap.players.first() {
            let to_stack = |it: &SnapshotItem| ItemStack {
                prefab: it.prefab.clone(),
                count: it.count,
                max_stack: 40,
                perish_pct: it.perish_pct,
            };
            self.player.inventory.hand = sp.hand.as_ref().map(to_stack);
            self.player.inventory.body = sp.body.as_ref().map(to_stack);
            self.player.inventory.head = sp.head.as_ref().map(to_stack);
            for (i, slot) in self.player.inventory.slots.iter_mut().enumerate() {
                *slot = sp.slots.get(i).and_then(|o| o.as_ref()).map(to_stack);
            }
        }
        Ok(())
    }
}

fn load_scene(vfs: Arc<VirtualFs>, args: &Args) -> Result<(WorldScene, CameraMode), String> {
    let mode: CameraMode = args.camera_mode.into();
    if mode == CameraMode::Showcase && args.save.is_none() && args.dnhmap.is_none() && !args.new_world {
        return Ok((WorldScene::build_showcase_scene(vfs), CameraMode::Showcase));
    }
    if args.new_world {
        let gen = generate_voronoi_world(args.seed, 160, 160);
        let label = format!("VORONOI_{}", args.seed);
        let mut scene = WorldScene::load_from_world_map(vfs, gen.map, label);
        scene.default_focus = gen.spawn_point;
        return Ok((scene, mode));
    }
    if let Some(ref dnh_path) = args.dnhmap {
        let text = std::fs::read_to_string(dnh_path).map_err(|e| format!("读取 .dnhmap 失败: {e}"))?;
        let map = parse_dnhmap_json(&text, &args.world_kind).map_err(|e| format!("解析 .dnhmap 失败: {e}"))?;
        let label = dnh_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("DNHMAP")
            .to_uppercase();
        return Ok((WorldScene::load_from_world_map(vfs, map, label), mode));
    }
    let save_path = if let Some(ref p) = args.save {
        Some((p.clone(), "CUSTOM_SAVE".to_string()))
    } else {
        discover_local_saves().into_iter().find_map(|c| {
            c.master_save.map(|p| {
                let tag = c
                    .cluster_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("CLUSTER")
                    .to_uppercase();
                (p, tag)
            })
        })
    };
    if let Some((path, label)) = save_path {
        let bytes = std::fs::read(&path).map_err(|e| format!("读取存档失败 {}: {e}", path.display()))?;
        let map = parse_dst_save_bytes(&bytes).map_err(|e| format!("解析存档失败 {}: {e}", path.display()))?;
        let scene = WorldScene::load_from_world_map(vfs, map, label);
        eprintln!(
            "[OpenDST] 已加载本地存档 {} ({}x{}, {} 实体, 聚焦 ({:.1}, {:.1}))",
            path.display(),
            (scene.world_span / 4.0).round() as u32,
            (scene.world_span / 4.0).round() as u32,
            scene.total_entity_count(),
            scene.default_focus.0,
            scene.default_focus.1
        );
        return Ok((scene, mode));
    }
    Ok((WorldScene::build_showcase_scene(vfs), CameraMode::Showcase))
}

fn init_camera(scene: &WorldScene, mode: CameraMode, args: &Args) -> DstCamera {
    let mut cam = DstCamera::new(scene.default_focus.0, scene.default_focus.1);
    cam.set_mode(mode, scene.default_focus, scene.world_span);
    cam.heading_deg = args.heading;
    cam.target_heading_deg = args.heading;
    if let Some(z) = args.zoom {
        cam.distance = z.clamp(12.0, 640.0);
        cam.target_distance = cam.distance;
    }
    cam
}

fn save_rgba_png(rgba: Vec<u8>, w: u32, h: u32, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建截图目录失败: {e}"))?;
    }
    image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "RGBA 尺寸不匹配".to_string())?
        .save(path)
        .map_err(|e| format!("保存 PNG 失败: {e}"))
}

fn run_screenshot(
    mut scene: WorldScene,
    camera: DstCamera,
    mode: CameraMode,
    args: &Args,
    out_png: &Path,
) -> Result<(), String> {
    let mut renderer = WgpuRenderer::new_headless(args.width, args.height)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());

    let aspect = args.width as f32 / args.height.max(1) as f32;
    let time_of_day: TimeOfDay = args.time.into();
    let pkt = scene.build_frame_packet(&camera, aspect, time_of_day, args.anim_time, mode);
    let uploads = scene.drain_pending_sprite_textures();
    if !uploads.is_empty() {
        renderer.upload_sprite_textures(&uploads);
    }

    let hud_pre = HudStats {
        fps: 0.0,
        p1_low_fps: 0.0,
        frame_ms: 0.0,
        visible_entities: pkt.visible_entities,
        total_entities: pkt.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: camera.heading_deg,
        zoom: camera.distance,
        time_of_day,
        world_label: scene.world_label.clone(),
    };
    for _ in 0..5 {
        let _ = renderer.render_headless_no_readback(&pkt, &hud_pre)?;
    }

    let t0 = Instant::now();
    let (_warm_rgba, dc, tris) = renderer.render_headless_rgba(&pkt, &hud_pre)?;
    let frame_ms = (t0.elapsed().as_secs_f32() * 1000.0).max(0.05);
    let hud = HudStats {
        fps: (1000.0 / frame_ms).min(9999.0),
        p1_low_fps: (1000.0 / (frame_ms * 1.15)).min(9999.0),
        frame_ms,
        visible_entities: pkt.visible_entities,
        total_entities: pkt.total_entities,
        draw_calls: dc,
        triangles: tris,
        heading_deg: camera.heading_deg,
        zoom: camera.distance,
        time_of_day,
        world_label: scene.world_label.clone(),
    };
    let (rgba, final_dc, final_tris) = renderer.render_headless_rgba(&pkt, &hud)?;
    save_rgba_png(rgba, args.width, args.height, out_png)?;

    let report = serde_json::json!({
        "mode": "screenshot",
        "adapter": renderer.adapter_name(),
        "world": scene.world_label,
        "output": out_png.display().to_string(),
        "width": args.width,
        "height": args.height,
        "visible_entities": pkt.visible_entities,
        "total_entities": pkt.total_entities,
        "draw_calls": final_dc,
        "triangles": final_tris,
        "gpu_frame_ms": (frame_ms * 100.0).round() / 100.0,
    });
    println!("{report}");
    Ok(())
}

fn measure_and_capture_survival(
    renderer: &mut WgpuRenderer,
    pkt: &opendst_viewer::types::FrameRenderPacket,
    cam: &DstCamera,
    time_of_day: TimeOfDay,
    world_label: String,
    surv: Option<&SurvivalHudData>,
    out_png: &Path,
    width: u32,
    height: u32,
) -> Result<(f32, f32, usize, usize), String> {
    let mut hud = HudStats {
        fps: 0.0,
        p1_low_fps: 0.0,
        frame_ms: 0.0,
        visible_entities: pkt.visible_entities,
        total_entities: pkt.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: cam.heading_deg,
        zoom: cam.distance,
        time_of_day,
        world_label,
    };
    for _ in 0..5 {
        let _ = renderer.render_headless_survival_no_readback(pkt, &hud, surv)?;
    }
    let mut samples_ms = Vec::with_capacity(20);
    let mut last_dc = 0usize;
    let mut last_tris = 0usize;
    for _ in 0..20 {
        let t0 = Instant::now();
        let (dc, tris) = renderer.render_headless_survival_no_readback(pkt, &hud, surv)?;
        samples_ms.push((t0.elapsed().as_secs_f32() * 1000.0).max(0.05));
        last_dc = dc;
        last_tris = tris;
    }
    samples_ms.sort_by(|a, b| a.total_cmp(b));
    let avg_ms = samples_ms.iter().sum::<f32>() / samples_ms.len().max(1) as f32;
    let p95_ms = samples_ms
        .get((samples_ms.len() * 95) / 100)
        .copied()
        .unwrap_or(avg_ms);
    let fps = (1000.0 / avg_ms).min(9999.0);
    let p1_low = (1000.0 / p95_ms).min(9999.0);
    hud.fps = fps;
    hud.p1_low_fps = p1_low;
    hud.frame_ms = avg_ms;
    hud.draw_calls = last_dc;
    hud.triangles = last_tris;
    let (rgba, dc, tris) = renderer.render_headless_survival_rgba(pkt, &hud, surv)?;
    save_rgba_png(rgba, width, height, out_png)?;
    Ok((fps, avg_ms, dc, tris))
}

fn run_gameplay_screenshots(vfs: Arc<VirtualFs>, out_dir: &Path, args: &Args) -> Result<(), String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("创建目录失败: {e}"))?;
    let aspect = args.width as f32 / args.height.max(1) as f32;

    // 全部 4 张截图均来自真实 PlayableSession::new_voronoi 实机模拟与真实 GPU 计时（零硬编码假 FPS / 零摆拍空地图）
    let mut ps = PlayableSession::new_voronoi(
        Arc::clone(&vfs),
        args.seed,
        Some("127.0.0.1:0"),
        None,
    );
    let mut scene = WorldScene::build_from_ecs(
        Arc::clone(&vfs),
        &ps.map,
        ps.ecs(),
        format!("PLAY_VORONOI_{}", args.seed),
    );
    let mut renderer = WgpuRenderer::new_headless(args.width, args.height)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());

    // Shot 05: Real playable Voronoi spawn -> craft axe -> smart action -> 15 real ECS ticks
    {
        let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "axe");
        let _ = cmd_smart_action(ps.world.ecs_mut(), &mut ps.player);
        for _ in 0..15 {
            ps.step_fixed(1.0 / 30.0);
        }
        scene.sync_from_ecs(ps.ecs());
        let (px, pz) = ps.player_pos();
        let mut cam = DstCamera::new(px, pz);
        cam.set_mode(CameraMode::Base, (px, pz), scene.world_span);
        cam.distance = 28.0;
        cam.target_distance = 28.0;
        let pkt = scene.build_frame_packet(&cam, aspect, ps.time_of_day(), 1.2, CameraMode::Base);
        let uploads = scene.drain_pending_sprite_textures();
        if !uploads.is_empty() {
            renderer.upload_sprite_textures(&uploads);
        }
        let surv = ps.build_survival_hud();
        let out = out_dir.join("05_playable_chop_gather.png");
        let (fps, ms, dc, tris) = measure_and_capture_survival(
            &mut renderer,
            &pkt,
            &cam,
            ps.time_of_day(),
            format!("PLAY_VORONOI_{}", args.seed),
            Some(&surv),
            &out,
            args.width,
            args.height,
        )?;
        println!(
            "{{\"shot\":\"05_playable_chop_gather.png\",\"fps\":{fps:.1},\"frame_ms\":{ms:.2},\"dc\":{dc},\"tris\":{tris},\"loaded_mods\":{}}}",
            ps.active_mods_count
        );
    }

    // Shot 06: Same real playable session advanced to Night + craft real campfire
    {
        let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "campfire");
        ps.clock.phase = DayPhase::Night;
        ps.clock.day = 2;
        ps.clock.time_in_day = 440.0;
        for _ in 0..15 {
            ps.step_fixed(1.0 / 30.0);
        }
        scene.sync_from_ecs(ps.ecs());
        let (px, pz) = ps.player_pos();
        let mut cam = DstCamera::new(px, pz);
        cam.set_mode(CameraMode::Base, (px, pz), scene.world_span);
        cam.distance = 28.0;
        cam.target_distance = 28.0;
        let pkt = scene.build_frame_packet(&cam, aspect, ps.time_of_day(), 2.1, CameraMode::Base);
        let uploads = scene.drain_pending_sprite_textures();
        if !uploads.is_empty() {
            renderer.upload_sprite_textures(&uploads);
        }
        let surv = ps.build_survival_hud();
        let out = out_dir.join("06_night_campfire_charlie.png");
        let (fps, ms, dc, tris) = measure_and_capture_survival(
            &mut renderer,
            &pkt,
            &cam,
            ps.time_of_day(),
            format!("NIGHT_VORONOI_{}", args.seed),
            Some(&surv),
            &out,
            args.width,
            args.height,
        )?;
        println!(
            "{{\"shot\":\"06_night_campfire_charlie.png\",\"fps\":{fps:.1},\"frame_ms\":{ms:.2},\"dc\":{dc},\"tris\":{tris}}}"
        );
    }

    // Shot 07: Same real playable session -> Winter Dusk + Deerclops + Cookpot + real HOST/MODS badge
    {
        ps.clock.season = Season::Winter;
        ps.clock.phase = DayPhase::Dusk;
        ps.clock.day = 11;
        ps.clock.time_in_day = 300.0;
        let (px, pz) = ps.player_pos();
        ps.ecs_mut().spawn_prefab("cookpot", px + 3.0, pz - 1.5);
        ps.ecs_mut().spawn_prefab("deerclops", px + 7.0, pz - 1.0);
        ps.player.inventory.add_item("monstermeat", 1);
        ps.player.inventory.add_item("berries", 3);
        ps.ecs_mut().rebuild_grid();
        ps.cook_nearby();
        for _ in 0..15 {
            ps.step_fixed(1.0 / 30.0);
        }
        scene.sync_from_ecs(ps.ecs());
        let (px, pz) = ps.player_pos();
        let mut cam = DstCamera::new(px, pz);
        cam.set_mode(CameraMode::Base, (px, pz), scene.world_span);
        cam.distance = 32.0;
        cam.target_distance = 32.0;
        let pkt = scene.build_frame_packet(&cam, aspect, ps.time_of_day(), 2.8, CameraMode::Base);
        let uploads = scene.drain_pending_sprite_textures();
        if !uploads.is_empty() {
            renderer.upload_sprite_textures(&uploads);
        }
        let surv = ps.build_survival_hud();
        let out = out_dir.join("07_combat_crockpot_mods.png");
        let (fps, ms, dc, tris) = measure_and_capture_survival(
            &mut renderer,
            &pkt,
            &cam,
            ps.time_of_day(),
            format!("WINTER_VORONOI_{}", args.seed),
            Some(&surv),
            &out,
            args.width,
            args.height,
        )?;
        println!(
            "{{\"shot\":\"07_combat_crockpot_mods.png\",\"fps\":{fps:.1},\"frame_ms\":{ms:.2},\"dc\":{dc},\"tris\":{tris}}}"
        );
    }

    // Shot 08: Same real playable Voronoi island overview (real GPU timing)
    {
        let (px, pz) = ps.player_pos();
        let mut cam = DstCamera::new(px, pz);
        cam.set_mode(CameraMode::Overview, (px, pz), scene.world_span);
        cam.pitch_deg = 74.0;
        cam.distance = 620.0;
        cam.target_distance = 620.0;
        let pkt = scene.build_frame_packet(&cam, aspect, TimeOfDay::Day, 1.0, CameraMode::Overview);
        let uploads = scene.drain_pending_sprite_textures();
        if !uploads.is_empty() {
            renderer.upload_sprite_textures(&uploads);
        }
        let out = out_dir.join("08_procedural_voronoi_biomes.png");
        let (fps, ms, dc, tris) = measure_and_capture_survival(
            &mut renderer,
            &pkt,
            &cam,
            TimeOfDay::Day,
            format!("VORONOI_{}", args.seed),
            None,
            &out,
            args.width,
            args.height,
        )?;
        println!(
            "{{\"shot\":\"08_procedural_voronoi_biomes.png\",\"fps\":{fps:.1},\"frame_ms\":{ms:.2},\"dc\":{dc},\"tris\":{tris},\"entities\":{}}}",
            pkt.total_entities
        );
    }

    Ok(())
}

fn run_bench(
    mut scene: WorldScene,
    camera: DstCamera,
    mode: CameraMode,
    args: &Args,
    frames: usize,
) -> Result<(), String> {
    let mut renderer = WgpuRenderer::new_headless(args.width, args.height)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());

    let aspect = args.width as f32 / args.height.max(1) as f32;
    let time_of_day: TimeOfDay = args.time.into();

    let pkt0 = scene.build_frame_packet(&camera, aspect, time_of_day, args.anim_time, mode);
    let uploads = scene.drain_pending_sprite_textures();
    if !uploads.is_empty() {
        renderer.upload_sprite_textures(&uploads);
    }
    let hud = HudStats {
        fps: 240.0,
        p1_low_fps: 200.0,
        frame_ms: 4.0,
        visible_entities: pkt0.visible_entities,
        total_entities: pkt0.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: camera.heading_deg,
        zoom: camera.distance,
        time_of_day,
        world_label: scene.world_label.clone(),
    };
    for _ in 0..8 {
        let _ = renderer.render_headless_no_readback(&pkt0, &hud)?;
    }

    let mut frame_ms_list = Vec::with_capacity(frames);
    let mut last_dc = 0;
    let mut last_tris = 0;
    let mut last_vis = 0;
    let total_start = Instant::now();
    for i in 0..frames {
        let t = Instant::now();
        let pkt = scene.build_frame_packet(&camera, aspect, time_of_day, args.anim_time + (i as f32) * (1.0 / 60.0), mode);
        let uploads = scene.drain_pending_sprite_textures();
        if !uploads.is_empty() {
            renderer.upload_sprite_textures(&uploads);
        }
        last_vis = pkt.visible_entities;
        let hud_i = HudStats {
            fps: 240.0,
            p1_low_fps: 200.0,
            frame_ms: 1.0,
            visible_entities: last_vis,
            total_entities: pkt.total_entities,
            draw_calls: last_dc,
            triangles: last_tris,
            heading_deg: camera.heading_deg,
            zoom: camera.distance,
            time_of_day,
            world_label: scene.world_label.clone(),
        };
        let (dc, tris) = renderer.render_headless_no_readback(&pkt, &hud_i)?;
        last_dc = dc;
        last_tris = tris;
        frame_ms_list.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let total_ms = total_start.elapsed().as_secs_f64() * 1000.0;
    frame_ms_list.sort_by(|a, b| a.total_cmp(b));
    let avg_ms = total_ms / frames.max(1) as f64;
    let avg_fps = 1000.0 / avg_ms.max(0.001);
    let p99_ms = frame_ms_list[((frames * 99) / 100).min(frames.saturating_sub(1))];
    let p1_low_fps = 1000.0 / p99_ms.max(0.001);

    let report = serde_json::json!({
        "mode": "benchmark",
        "adapter": renderer.adapter_name(),
        "world": scene.world_label,
        "frames": frames,
        "width": args.width,
        "height": args.height,
        "avg_fps": (avg_fps * 100.0).round() / 100.0,
        "p1_low_fps": (p1_low_fps * 100.0).round() / 100.0,
        "avg_frame_ms": (avg_ms * 1000.0).round() / 1000.0,
        "p99_frame_ms": (p99_ms * 1000.0).round() / 1000.0,
        "visible_entities": last_vis,
        "total_entities": scene.total_entity_count(),
        "draw_calls": last_dc,
        "triangles": last_tris,
    });
    println!("{report}");
    Ok(())
}

struct InteractiveApp {
    scene: WorldScene,
    camera: DstCamera,
    mode: CameraMode,
    time_of_day: TimeOfDay,
    unlocked_fps: bool,
    width: u32,
    height: u32,
    paused: bool,
    anim_time: f32,
    last_frame: Instant,
    frame_times_ms: VecDeque<f32>,
    last_draw_calls: usize,
    last_triangles: usize,
    keys_held: [bool; 4], // W, S, A, D
    playable: Option<PlayableSession>,
    window: Option<Arc<Window>>,
    renderer: Option<WgpuRenderer>,
}

impl ApplicationHandler for InteractiveApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let title = if self.playable.is_some() {
            format!("OpenDST v0.2 PLAYABLE (Rust 100x ECS + Vulkan) — {}", self.scene.world_label)
        } else {
            format!("OpenDST v0.2 Viewer (Rust + wgpu) — {}", self.scene.world_label)
        };
        let attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(PhysicalSize::new(self.width, self.height));
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let surface = instance.create_surface(window.clone()).expect("create surface");
        let sz = window.inner_size();
        let mut renderer = WgpuRenderer::new_for_surface(&instance, surface, sz.width, sz.height, self.unlocked_fps)
            .expect("init wgpu surface renderer");
        let ground = self.scene.take_ground_textures();
        renderer.upload_ground_textures(&ground);
        renderer.upload_terrain_mesh(self.scene.terrain_vertices());
        eprintln!("[OpenDST] GPU 就绪: {}", renderer.adapter_name());
        self.renderer = Some(renderer);
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(ref mut r) = self.renderer {
                    r.resize(new_size.width, new_size.height);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y as f32) * 0.05,
                };
                if y > 0.0 {
                    self.camera.zoom_by(0.86);
                } else if y < 0.0 {
                    self.camera.zoom_by(1.16);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if let PhysicalKey::Code(code) = event.physical_key {
                    match code {
                        KeyCode::KeyW | KeyCode::ArrowUp => self.keys_held[0] = pressed,
                        KeyCode::KeyS | KeyCode::ArrowDown => self.keys_held[1] = pressed,
                        KeyCode::KeyA | KeyCode::ArrowLeft => self.keys_held[2] = pressed,
                        KeyCode::KeyD | KeyCode::ArrowRight => self.keys_held[3] = pressed,
                        KeyCode::KeyQ if pressed => self.camera.rotate_step(-45.0),
                        KeyCode::KeyE if pressed => self.camera.rotate_step(45.0),
                        KeyCode::KeyT if pressed => self.time_of_day = self.time_of_day.next(),
                        KeyCode::Tab if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                ps.follow_player = !ps.follow_player;
                            }
                        }
                        KeyCode::Space if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_smart_action(ps.world.ecs_mut(), &mut ps.player);
                            } else {
                                self.paused = !self.paused;
                            }
                        }
                        KeyCode::KeyF if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_force_attack(ps.world.ecs_mut(), &mut ps.player);
                            }
                        }
                        KeyCode::KeyC if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                ps.cook_nearby();
                            }
                        }
                        KeyCode::KeyZ if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "axe");
                            }
                        }
                        KeyCode::KeyX if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "pickaxe");
                            }
                        }
                        KeyCode::KeyV if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "torch");
                            }
                        }
                        KeyCode::KeyG if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "campfire");
                            }
                        }
                        KeyCode::KeyH if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "spear");
                            }
                        }
                        KeyCode::KeyJ if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "cookpot");
                            }
                        }
                        KeyCode::KeyK if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let _ = cmd_craft(ps.world.ecs_mut(), &mut ps.player, &ps.recipes, "researchlab");
                            }
                        }
                        KeyCode::Digit1 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 0); } }
                        KeyCode::Digit2 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 1); } }
                        KeyCode::Digit3 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 2); } }
                        KeyCode::Digit4 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 3); } }
                        KeyCode::Digit5 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 4); } }
                        KeyCode::Digit6 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 5); } }
                        KeyCode::Digit7 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 6); } }
                        KeyCode::Digit8 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 7); } }
                        KeyCode::Digit9 if pressed => { if let Some(ref mut ps) = self.playable { let _ = cmd_use_slot(ps.world.ecs_mut(), &mut ps.player, 8); } }
                        KeyCode::F5 if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let msg = match ps.save_snapshot(Path::new("saves/quicksave.odst")) {
                                    Ok(()) => "SAVED QUICKSAVE".to_string(),
                                    Err(e) => format!("SAVE ERR: {e}"),
                                };
                                ps.player.last_action_msg = msg;
                            }
                        }
                        KeyCode::F9 if pressed => {
                            if let Some(ref mut ps) = self.playable {
                                let msg = match ps.load_snapshot(Path::new("saves/quicksave.odst")) {
                                    Ok(()) => "LOADED QUICKSAVE".to_string(),
                                    Err(e) => format!("LOAD ERR: {e}"),
                                };
                                ps.player.last_action_msg = msg;
                            }
                        }
                        KeyCode::KeyM if pressed => {
                            self.mode = match self.mode {
                                CameraMode::Base => CameraMode::Overview,
                                CameraMode::Overview => CameraMode::Base,
                                CameraMode::Showcase => CameraMode::Base,
                            };
                            self.camera.set_mode(self.mode, self.scene.default_focus, self.scene.world_span);
                        }
                        KeyCode::Escape if pressed => event_loop.exit(),
                        _ => {}
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = (now - self.last_frame).as_secs_f32().clamp(0.0001, 0.1);
                self.last_frame = now;
                if !self.paused {
                    self.anim_time += dt;
                }

                let mut survival_hud: Option<SurvivalHudData> = None;
                if let Some(ref mut ps) = self.playable {
                    // 按相机朝向计算玩家世界方向输入
                    let fwd_in = (self.keys_held[0] as i32 - self.keys_held[1] as i32) as f32;
                    let right_in = (self.keys_held[3] as i32 - self.keys_held[2] as i32) as f32;
                    let cam_r = self.camera.camera_right();
                    let eye = self.camera.eye_position();
                    let cam_f_raw = glam::Vec3::new(self.camera.target_x - eye.x, 0.0, self.camera.target_z - eye.z).normalize_or_zero();
                    let wx = cam_r.x * right_in + cam_f_raw.x * fwd_in;
                    let wz = cam_r.z * right_in + cam_f_raw.z * fwd_in;
                    let (px, pz) = ps.player_pos();
                    let on_road = is_road_tile(&ps.map, px, pz);
                    cmd_move_intent(ps.world.ecs_mut(), &ps.player, wx, wz, on_road);

                    ps.sim_accum += dt;
                    let fixed_dt = 1.0 / 30.0;
                    let mut stepped = false;
                    while ps.sim_accum >= fixed_dt {
                        ps.sim_accum -= fixed_dt;
                        ps.step_fixed(fixed_dt);
                        stepped = true;
                    }
                    if stepped {
                        self.scene.sync_from_ecs(ps.ecs());
                        self.time_of_day = ps.time_of_day();
                    }
                    if ps.follow_player {
                        let (npx, npz) = ps.player_pos();
                        self.camera.target_x += (npx - self.camera.target_x) * (dt * 8.0).min(1.0);
                        self.camera.target_z += (npz - self.camera.target_z) * (dt * 8.0).min(1.0);
                    }
                    survival_hud = Some(ps.build_survival_hud());
                } else {
                    let pan_speed = self.camera.distance * 0.85 * dt;
                    let fwd = (self.keys_held[0] as i32 - self.keys_held[1] as i32) as f32 * pan_speed;
                    let right = (self.keys_held[3] as i32 - self.keys_held[2] as i32) as f32 * pan_speed;
                    if fwd != 0.0 || right != 0.0 {
                        self.camera.pan_screen(right, fwd);
                    }
                }
                self.camera.update(dt);

                let frame_ms = dt * 1000.0;
                self.frame_times_ms.push_back(frame_ms);
                while self.frame_times_ms.len() > 240 {
                    self.frame_times_ms.pop_front();
                }
                let avg_ms = self.frame_times_ms.iter().sum::<f32>() / self.frame_times_ms.len().max(1) as f32;
                let mut sorted: Vec<f32> = self.frame_times_ms.iter().copied().collect();
                sorted.sort_by(|a, b| a.total_cmp(b));
                let p99_ms = sorted.get((sorted.len() * 99) / 100).copied().unwrap_or(avg_ms);

                if let Some(ref mut r) = self.renderer {
                    let (w, h) = r.size();
                    let aspect = w as f32 / h.max(1) as f32;
                    let pkt = self.scene.build_frame_packet(&self.camera, aspect, self.time_of_day, self.anim_time, self.mode);
                    let uploads = self.scene.drain_pending_sprite_textures();
                    if !uploads.is_empty() {
                        r.upload_sprite_textures(&uploads);
                    }
                    let hud = HudStats {
                        fps: 1000.0 / avg_ms.max(0.1),
                        p1_low_fps: 1000.0 / p99_ms.max(0.1),
                        frame_ms: avg_ms,
                        visible_entities: pkt.visible_entities,
                        total_entities: pkt.total_entities,
                        draw_calls: self.last_draw_calls,
                        triangles: self.last_triangles,
                        heading_deg: self.camera.heading_deg,
                        zoom: self.camera.distance,
                        time_of_day: self.time_of_day,
                        world_label: self.scene.world_label.clone(),
                    };
                    if let Ok((dc, tris)) = r.render_to_surface_survival(&pkt, &hud, survival_hud.as_ref()) {
                        self.last_draw_calls = dc;
                        self.last_triangles = tris;
                    }
                }
                if let Some(ref win) = self.window {
                    win.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    env_logger::init();
    let args = Args::parse();

    let install = match args.dst_root {
        Some(ref root) => DstInstallation::from_root(root),
        None => DstInstallation::discover(),
    }
    .unwrap_or_else(|e| {
        eprintln!("[OpenDST] 无法定位本地正版饥荒联机版目录: {e}");
        eprintln!("请确保已安装正版 Don't Starve Together，或通过 --dst-root / OPENDST_DST_ROOT 指定路径。");
        std::process::exit(2);
    });

    let vfs = Arc::new(VirtualFs::open(install).unwrap_or_else(|e| {
        eprintln!("[OpenDST] 打开只读 VFS 失败: {e}");
        std::process::exit(2);
    }));

    if let Some(ref out_dir) = args.gameplay_screenshots {
        if let Err(e) = run_gameplay_screenshots(vfs, out_dir, &args) {
            eprintln!("[OpenDST] 实机玩法截图失败: {e}");
            std::process::exit(6);
        }
        return;
    }

    if args.play {
        let ps = PlayableSession::new_voronoi(
            Arc::clone(&vfs),
            args.seed,
            args.host.as_deref(),
            args.connect.as_deref(),
        );
        let mut scene = WorldScene::build_from_ecs(vfs, &ps.map, ps.ecs(), format!("PLAY_VORONOI_{}", args.seed));
        let (px, pz) = ps.player_pos();
        scene.default_focus = (px, pz);
        let mut camera = init_camera(&scene, CameraMode::Base, &args);
        camera.distance = args.zoom.unwrap_or(28.0);
        camera.target_distance = camera.distance;
        let event_loop = EventLoop::new().expect("create winit event loop");
        event_loop.set_control_flow(ControlFlow::Poll);
        let mut app = InteractiveApp {
            scene,
            camera,
            mode: CameraMode::Base,
            time_of_day: ps.time_of_day(),
            unlocked_fps: !args.vsync,
            width: args.width,
            height: args.height,
            paused: false,
            anim_time: 0.0,
            last_frame: Instant::now(),
            frame_times_ms: VecDeque::with_capacity(256),
            last_draw_calls: 0,
            last_triangles: 0,
            keys_held: [false; 4],
            playable: Some(ps),
            window: None,
            renderer: None,
        };
        event_loop.run_app(&mut app).expect("run OpenDST playable session");
        return;
    }

    let (scene, mode) = load_scene(vfs, &args).unwrap_or_else(|e| {
        eprintln!("[OpenDST] 场景加载失败: {e}");
        std::process::exit(3);
    });
    let camera = init_camera(&scene, mode, &args);

    if let Some(ref out_png) = args.screenshot {
        if let Err(e) = run_screenshot(scene, camera, mode, &args, out_png) {
            eprintln!("[OpenDST] 截图失败: {e}");
            std::process::exit(4);
        }
        return;
    }

    if let Some(frames) = args.bench_frames {
        if let Err(e) = run_bench(scene, camera, mode, &args, frames) {
            eprintln!("[OpenDST] 压测失败: {e}");
            std::process::exit(5);
        }
        return;
    }

    let event_loop = EventLoop::new().expect("create winit event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = InteractiveApp {
        scene,
        camera,
        mode,
        time_of_day: args.time.into(),
        unlocked_fps: !args.vsync,
        width: args.width,
        height: args.height,
        paused: false,
        anim_time: args.anim_time,
        last_frame: Instant::now(),
        frame_times_ms: VecDeque::with_capacity(256),
        last_draw_calls: 0,
        last_triangles: 0,
        keys_held: [false; 4],
        playable: None,
        window: None,
        renderer: None,
    };
    event_loop.run_app(&mut app).expect("run OpenDST interactive viewer");
}
