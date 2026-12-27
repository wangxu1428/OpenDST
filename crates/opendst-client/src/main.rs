use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use clap::{Parser, ValueEnum};
use opendst_client::atlas_icons::IconAtlasCatalog;
use opendst_client::audio::{AmbientBed, AudioEngine, FoleyKind};
use opendst_client::camera::{fixed_camera_path, DstCamera};
use opendst_client::colour_cube::ColourCubeManager;
use opendst_client::input::{screen_to_world_ground, MouseInputController, MoveWaypoint};
use opendst_client::interp::{RenderSnapshot, RenderSnapshotChannel, SnapshotEntity};
use opendst_client::lighting::{
    is_safe_from_charlie, pack_dynamic_lights, sample_light_level, DayNightLightingCurve,
    DynamicLightSpec,
};
use opendst_client::minimap::MinimapFogOfWar;
use opendst_client::network::{
    build_v07_minimap_overlay, build_v10_minimap_overlay, gameplay_hud, gameplay_hud_v07,
    gameplay_hud_v08, gameplay_hud_v09, gameplay_hud_v10, item_code_to_cooking_index, phase_time,
    spawn_host_server, sync_boss_hud_from_phase2, sync_ui_state_from_hud, sync_world_map_markers,
    NetworkClient,
};
use opendst_client::renderer::WgpuRenderer;
use opendst_client::scene::WorldScene;
use opendst_client::timing::{percentile_summary, FrameTimeTracker, PresentationClock, WORLD_SIM_HZ};
use opendst_client::types::{CameraMode, HudStats, TimeOfDay};
use opendst_client::ui_layout::{build_ui_layout, UiLayout};
use opendst_client::ui_state::{
    ClientScreen, DiscoveredServerEntry, ExtendedUiAction, PointerButton, UiAction, UiKey, UiState,
};
use opendst_client::weather_fx::{WeatherEnv, WeatherFxSystem};
use opendst_formats::save::parse_dst_save_bytes;
use opendst_net::lan_discovery::{LanServerBrowser, LAN_DISCOVERY_DEFAULT_PORT};
use opendst_vfs::{discover_local_saves, DstInstallation, SaveClusterInfo, VirtualFs};
use opendst_world::ServerMap;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

const WINDOW_TITLE: &str = "OpenDST — 240Hz Native Rust Don't Starve Together";
const DEFAULT_ANIM_TIME_SEC: f32 = 1.2;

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
#[command(
    name = "opendst-client",
    about = "OpenDST v0.4 Client — Vulkan Real-Asset Engine & Steam DST Save Viewer"
)]
struct Args {
    /// 指定正版 Steam DST 安装目录（默认自动探测本机路径）
    #[arg(long, alias = "dst-root")]
    dst_dir: Option<PathBuf>,
    /// 指定本机 Steam DST 存档快照文件路径（默认自动选择最新 Cluster Master 存档）
    #[arg(long)]
    save: Option<PathBuf>,
    /// 指定要加载的本机 DST 存档集群名或目录名（例如 Cluster_1）或绝对路径
    #[arg(long)]
    cluster: Option<String>,
    /// Steam DST shard directory name for `--hybrid-live --cluster` (`Master` or `Caves`)
    #[arg(long, default_value = "Master")]
    shard: String,
    /// 启动真实 Klei 骨骼动画与光影展示场景
    #[arg(long)]
    showcase: bool,
    /// 相机视角模式：base（基地近景）/ overview（全岛总览）/ showcase（展示台）
    #[arg(long, value_enum, default_value_t = CliCameraMode::Base)]
    camera_mode: CliCameraMode,
    /// 昼夜时段：day / dusk / night
    #[arg(long, value_enum, default_value_t = CliTimeOfDay::Day)]
    time: CliTimeOfDay,
    /// 离线无头 Vulkan GPU 截图输出路径（PNG）
    #[arg(long)]
    screenshot: Option<PathBuf>,
    /// 渲染分辨率宽度
    #[arg(long, default_value_t = 1280)]
    width: u32,
    /// 渲染分辨率高度
    #[arg(long, default_value_t = 720)]
    height: u32,
    /// 离线无头 Vulkan GPU 帧率压测帧数（例如 240）
    #[arg(long)]
    bench_frames: Option<usize>,
    /// 实时窗口是否开启垂直同步（默认关闭以解锁高帧率）
    #[arg(long)]
    vsync: bool,
    /// Benchmark with a deterministic camera orbit and pan path
    #[arg(long)]
    fixed_camera_path: bool,
    /// Save a real Vulkan PNG at fixed-path frame 0
    #[arg(long)]
    screenshot_start: Option<PathBuf>,
    /// Save a real Vulkan PNG at the fixed-path midpoint
    #[arg(long)]
    screenshot_mid: Option<PathBuf>,
    /// Save a real Vulkan PNG at the final fixed-path frame
    #[arg(long)]
    screenshot_end: Option<PathBuf>,
    /// Print the structured benchmark JSON summary
    #[arg(long)]
    json: bool,
    /// Connect the interactive window to a live OpenDST UDP server
    #[arg(long)]
    connect: Option<String>,
    /// Start an in-process authoritative Day-1 UDP server and play immediately
    #[arg(long)]
    host_play: bool,
    /// Open on the interactive v2.0 Main Menu screen
    #[arg(long)]
    menu: bool,
    /// Mute audio output (used for automated/headless E2E)
    #[arg(long)]
    mute: bool,
    /// Run the real UDP and Vulkan Day-1 playthrough driver
    #[arg(long)]
    play_day1_e2e: bool,
    /// Verify restored live state after a cold server restart
    #[arg(long)]
    play_day1_reconnect_check: bool,
    /// Run the real UDP and Vulkan v0.6 combat/AI/tech/cooking playthrough driver
    #[arg(long)]
    play_v06_e2e: bool,
    /// Verify restored v0.6 live state after a cold server restart
    #[arg(long)]
    play_v06_reconnect_check: bool,
    /// Run the real UDP and Vulkan v0.7 worldgen/seasons/climate/containers/farming playthrough driver
    #[arg(long)]
    play_v07_e2e: bool,
    /// Verify restored v0.7 live state after a cold server restart
    #[arg(long)]
    play_v07_reconnect_check: bool,
    /// Run the real UDP and Vulkan v0.8 co-op raid P1 playthrough driver
    #[arg(long)]
    play_v08_coop_p1: bool,
    /// Run the real UDP and Vulkan v0.8 co-op raid P2 playthrough driver
    #[arg(long)]
    play_v08_coop_p2: bool,
    /// Verify restored v0.8 live co-op/boss/chest state after a cold server restart
    #[arg(long)]
    play_v08_reconnect_check: bool,
    /// Run the real UDP and Vulkan v0.9 dual-shard Caves migration & survival E2E driver
    #[arg(long)]
    play_v09_shard_e2e: bool,
    /// Verify restored v0.9 live dual-shard Master + Caves parity after cold restart
    #[arg(long)]
    play_v09_reconnect_check: bool,
    /// Run the real UDP and Vulkan v1.0 multi-character, Alchemy/Magic, minimap & anim E2E driver
    #[arg(long)]
    play_v10_e2e: bool,
    /// Verify restored v1.0 live state & Schema v8 digest parity after cold restart
    #[arg(long)]
    play_v10_reconnect_check: bool,
    /// Run the real UDP and Vulkan v2.0 playable client UX E2E driver
    #[arg(long)]
    play_v20_e2e: bool,
    /// Verify restored v2.0 live state & ODSV v9 digest parity after cold restart
    #[arg(long)]
    play_v20_reconnect_check: bool,
    /// Run the real UDP and Vulkan v2.1-v2.3 Phase 2 E2E driver
    #[arg(long)]
    play_v21_v23_e2e: bool,
    /// Verify restored v2.1-v2.3 Phase 2 ODSV v9 digest parity after cold restart
    #[arg(long)]
    play_v21_v23_reconnect_check: bool,
    /// Run the Phase 3 (`v3.0-v3.3`) live E2E driver (18-char, LAN, Crockpot, Map, Boss HUD, Vorbis)
    #[arg(long)]
    play_v30_e2e: bool,
    /// Verify cold-restarted Phase 3 (`v3.0-v3.3`) digest match & real Steam FSB5 Vorbis PCM
    #[arg(long)]
    play_v30_reconnect_check: bool,
    /// Optional expected hex digest checked by `--play-v30-reconnect-check`
    #[arg(long)]
    expected_digest: Option<String>,
    /// Live server UDP LAN beacon address probed by `--play-v30-e2e`
    #[arg(long)]
    lan_probe_addr: Option<String>,
    /// Output directory for E2E PNG captures
    #[arg(long, alias = "screenshot-dir")]
    screenshots_dir: Option<PathBuf>,
    /// Output PNG path for the reconnect check
    #[arg(long)]
    screenshot_out: Option<PathBuf>,
    /// Run decoupled 30Hz -> 240Hz+ interpolation & dynamic night lighting verification benchmark
    #[arg(long)]
    verify_240hz: bool,
    /// Output JSON report path for `--verify-240hz`
    #[arg(long)]
    verify_240hz_out_json: Option<PathBuf>,
    /// Output 1280x720 night-lighting PNG screenshot path for `--verify-240hz`
    #[arg(long)]
    verify_240hz_out_png: Option<PathBuf>,
    /// Run live M4.2 Phase B 30Hz LuaJIT OfficialSimHost -> 240Hz+ Vulkan + FEV audio verifier
    #[arg(long)]
    verify_hybrid_240hz: bool,
    /// Run interactive live M4.2 hybrid mode (30Hz OfficialSimHost + 240Hz+ Vulkan + live audio)
    #[arg(long)]
    hybrid_live: bool,
    /// Output PNG path for `--verify-hybrid-240hz`
    #[arg(long)]
    output: Option<PathBuf>,
    /// Output JSON report path for `--verify-hybrid-240hz`
    #[arg(long)]
    json_out: Option<PathBuf>,
    /// Optional Steam DST install root override for hybrid modes
    #[arg(long)]
    data_root: Option<PathBuf>,
    /// Run Stage M4.3 end-to-end Vulkan official UI verification harness
    #[arg(long)]
    verify_ui_e2e: bool,
    /// Output PNG path for `--verify-ui-e2e`
    #[arg(long)]
    out_png: Option<PathBuf>,
    /// Output JSON report path for `--verify-ui-e2e`
    #[arg(long)]
    out_json: Option<PathBuf>,
}

fn cluster_label(cluster: &SaveClusterInfo) -> String {
    cluster
        .cluster_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&cluster.name)
        .to_uppercase()
}

fn resolve_cluster_dir(query: &str) -> Result<PathBuf, String> {
    let q = query.trim();
    let candidate = Path::new(q);
    if candidate.is_dir() {
        return Ok(candidate.to_path_buf());
    }
    let saves = discover_local_saves();
    let q_lower = q.to_ascii_lowercase();
    let exact = saves.iter().find(|c| {
        let dir_name = c
            .cluster_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        dir_name.eq_ignore_ascii_case(q)
            || c.name.eq_ignore_ascii_case(q)
            || c.cluster_dir.to_string_lossy().eq_ignore_ascii_case(q)
    });
    let matched = exact.or_else(|| {
        saves.iter().find(|c| {
            let dir_name = c
                .cluster_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let cname = c.name.to_ascii_lowercase();
            let full = c.cluster_dir.to_string_lossy().to_ascii_lowercase();
            dir_name.contains(&q_lower) || cname.contains(&q_lower) || full.contains(&q_lower)
        })
    });
    match matched {
        Some(cluster) => Ok(cluster.cluster_dir.clone()),
        None => {
            let available: Vec<String> = saves
                .iter()
                .map(|c| {
                    let dir = c
                        .cluster_dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("?");
                    format!("{dir} ({})", c.name)
                })
                .collect();
            if available.is_empty() {
                Err(format!("未找到任何本机 Steam DST 存档集群（请求: '{q}'）"))
            } else {
                Err(format!(
                    "未找到匹配的存档集群 '{q}'，本机可用集群: {}",
                    available.join(", ")
                ))
            }
        }
    }
}

fn find_cluster_save(query: &str) -> Result<(PathBuf, String), String> {
    let saves = discover_local_saves();
    let q = query.trim();
    let matched = saves.iter().find(|c| {
        let dir_name = c
            .cluster_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        dir_name.eq_ignore_ascii_case(q)
            || c.name.eq_ignore_ascii_case(q)
            || c.cluster_dir.to_string_lossy().eq_ignore_ascii_case(q)
    });
    match matched {
        Some(cluster) => {
            let save_path = cluster
                .master_save
                .clone()
                .or_else(|| cluster.caves_save.clone())
                .ok_or_else(|| format!("存档集群 '{}' 中未找到有效的 Master/Caves 会话快照", q))?;
            Ok((save_path, cluster_label(cluster)))
        }
        None => {
            let available: Vec<String> = saves
                .iter()
                .map(|c| {
                    let dir = c
                        .cluster_dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("?");
                    format!("{dir} ({})", c.name)
                })
                .collect();
            if available.is_empty() {
                Err(format!("未找到任何本机 Steam DST 存档集群（请求: '{}'）", q))
            } else {
                Err(format!(
                    "未找到匹配的存档集群 '{}'，本机可用集群: {}",
                    q,
                    available.join(", ")
                ))
            }
        }
    }
}

fn load_scene(vfs: Arc<VirtualFs>, args: &Args) -> Result<(WorldScene, CameraMode), String> {
    let requested_mode: CameraMode = args.camera_mode.into();
    if args.showcase
        || (requested_mode == CameraMode::Showcase && args.save.is_none() && args.cluster.is_none())
    {
        return Ok((WorldScene::build_showcase_scene(vfs), CameraMode::Showcase));
    }

    let save_selection = if let Some(ref p) = args.save {
        let label = p
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| format!("SAVE_{}", s.to_uppercase()))
            .unwrap_or_else(|| "CUSTOM_SAVE".to_string());
        Some((p.clone(), label))
    } else if let Some(ref cluster_query) = args.cluster {
        Some(find_cluster_save(cluster_query)?)
    } else {
        discover_local_saves().into_iter().find_map(|c| {
            let label = cluster_label(&c);
            c.master_save
                .or(c.caves_save)
                .map(|p| (p, label))
        })
    };

    if let Some((path, label)) = save_selection {
        let bytes =
            std::fs::read(&path).map_err(|e| format!("读取存档失败 {}: {e}", path.display()))?;
        let map = parse_dst_save_bytes(&bytes)
            .map_err(|e| format!("解析存档失败 {}: {e}", path.display()))?;
        let scene = WorldScene::load_from_world_map(vfs, map, label);
        eprintln!(
            "[OpenDST] 已加载真实 Steam DST 存档 {} ({}x{}, {} 实体, 聚焦 ({:.1}, {:.1}))",
            path.display(),
            (scene.world_span / 4.0).round() as u32,
            (scene.world_span / 4.0).round() as u32,
            scene.total_entity_count(),
            scene.default_focus.0,
            scene.default_focus.1
        );
        return Ok((scene, requested_mode));
    }

    Ok((WorldScene::build_showcase_scene(vfs), CameraMode::Showcase))
}

fn init_camera(scene: &WorldScene, mode: CameraMode) -> DstCamera {
    let mut cam = DstCamera::new(scene.default_focus.0, scene.default_focus.1);
    cam.set_mode_immediate(mode, scene.default_focus, scene.world_span);
    cam
}

fn save_rgba_png(rgba: Vec<u8>, w: u32, h: u32, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建截图目录失败: {e}"))?;
        }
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
    let pkt = scene.build_frame_packet(&camera, aspect, time_of_day, DEFAULT_ANIM_TIME_SEC, mode);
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
        gameplay: None,
    };
    for _ in 0..5 {
        let _ = renderer.render_headless_no_readback(&pkt, &hud_pre)?;
    }

    let t0 = Instant::now();
    let (_warm_rgba, dc, tris) = renderer.render_headless_rgba(&pkt, &hud_pre)?;
    let frame_ms = t0.elapsed().as_secs_f32() * 1000.0;
    let measured_fps = if frame_ms > 0.0 { 1000.0 / frame_ms } else { 0.0 };
    let hud = HudStats {
        fps: measured_fps,
        p1_low_fps: measured_fps,
        frame_ms,
        visible_entities: pkt.visible_entities,
        total_entities: pkt.total_entities,
        draw_calls: dc,
        triangles: tris,
        heading_deg: camera.heading_deg,
        zoom: camera.distance,
        time_of_day,
        world_label: scene.world_label.clone(),
        gameplay: None,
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

fn run_verify_240hz(args: &Args) -> Result<(), String> {
    const TOTAL_TICKS: u64 = 60;
    const MIN_FRAMES: usize = 480;
    const SIM_STEP: Duration = Duration::from_nanos(33_333_333);

    let width = args.width.max(320);
    let height = args.height.max(240);
    let aspect = width as f32 / height as f32;

    let mut scene = WorldScene::build_day1_ground_scene(args.dst_dir.as_deref());
    scene.enable_skeleton_rendering();

    let mut renderer = WgpuRenderer::new_headless(width, height)?;
    let ground = scene.take_ground_textures();
    renderer.upload_ground_textures(&ground);
    renderer.upload_terrain_mesh(scene.terrain_vertices());

    let mut camera = DstCamera::new(0.0, 0.0);
    camera.set_mode_immediate(CameraMode::Base, (0.0, 0.0), scene.world_span);
    camera.distance = 24.0;
    camera.pitch_deg = 38.0;

    let (mut producer, mut consumer) = RenderSnapshotChannel::split();

    let build_tick_snapshot = |tick: u64| -> RenderSnapshot {
        let t = tick as f32 / WORLD_SIM_HZ as f32;
        let orbit_angle = t * 1.45;
        let wilson_x = orbit_angle.cos() * 4.4;
        let wilson_z = orbit_angle.sin() * 4.4;
        let pig_x = (t * 0.72 + 2.1).cos() * 8.6;
        let pig_z = (t * 0.72 + 2.1).sin() * 8.6;
        let beefalo_x = -6.2 + (t * 0.55).sin() * 3.0;
        let beefalo_z = -4.6 + (t * 0.55).cos() * 1.6;
        let hound_x = 9.4 + (t * 1.2).sin() * 2.2;
        let hound_z = -3.8 + (t * 1.2).cos() * 2.4;

        let mut entities = vec![
            SnapshotEntity {
                entity_id: 1,
                prefab_id: 1, // wilson carrying torch
                pos: [wilson_x, 0.0, wilson_z],
                facing_rad: orbit_angle + std::f32::consts::FRAC_PI_2,
                scale: 1.05,
                anim_speed: 1.0,
                tint: [1.0; 4],
            },
            SnapshotEntity {
                entity_id: 2,
                prefab_id: 41, // firepit center
                pos: [0.0, 0.0, 0.0],
                facing_rad: 0.0,
                scale: 1.15,
                anim_speed: 0.0,
                tint: [1.0; 4],
            },
            SnapshotEntity {
                entity_id: 3,
                prefab_id: 94, // ground_lantern
                pos: [5.8, 0.0, 2.8],
                facing_rad: 0.0,
                scale: 1.1,
                anim_speed: 0.0,
                tint: [1.0; 4],
            },
            SnapshotEntity {
                entity_id: 4,
                prefab_id: 46, // pigman patrolling
                pos: [pig_x, 0.0, pig_z],
                facing_rad: t * 0.72 + std::f32::consts::FRAC_PI_2,
                scale: 1.0,
                anim_speed: 0.9,
                tint: [1.0; 4],
            },
            SnapshotEntity {
                entity_id: 5,
                prefab_id: 125, // beefalo
                pos: [beefalo_x, 0.0, beefalo_z],
                facing_rad: (t * 0.55).cos().atan2(-(t * 0.55).sin()),
                scale: 1.0,
                anim_speed: 0.5,
                tint: [1.0; 4],
            },
            SnapshotEntity {
                entity_id: 6,
                prefab_id: 47, // hound near darkness rim
                pos: [hound_x, 0.0, hound_z],
                facing_rad: t * 1.2,
                scale: 0.95,
                anim_speed: 1.1,
                tint: [0.95, 0.95, 1.0, 1.0],
            },
        ];

        // Framing evergreens, bushes, rocks and structures around the campfire clearing
        let props: &[(u64, u16, f32, f32, f32)] = &[
            (10, 42, -3.4, -2.6, 1.0),  // cookpot
            (11, 40, 3.6, -4.0, 1.0),   // researchlab
            (12, 63, -2.6, 3.0, 1.0),   // treasurechest
            (13, 64, 2.2, -3.4, 1.0),   // icebox
            (14, 2, -9.2, -6.4, 1.1),   // evergreen
            (15, 2, -10.8, 1.2, 1.05),  // evergreen
            (16, 2, -7.8, 6.8, 1.0),    // evergreen
            (17, 2, 10.2, -5.8, 1.15),  // evergreen
            (18, 2, 11.4, 3.2, 1.05),   // evergreen
            (19, 2, 7.2, 8.6, 1.0),     // evergreen
            (20, 6, -5.6, 4.4, 1.0),    // berrybush
            (21, 6, 4.8, 5.4, 1.0),     // berrybush
            (22, 3, -6.2, -1.0, 1.0),   // sapling
            (23, 4, 6.8, -0.8, 1.0),    // grass
            (24, 4, -3.8, 6.2, 1.0),    // grass
            (25, 39, -9.6, -2.6, 1.0),  // rock1
            (26, 39, 8.8, 6.2, 1.0),    // rock1
            (27, 44, -10.2, -8.8, 1.0), // pighouse
        ];
        for &(id, prefab_id, x, z, scale) in props {
            entities.push(SnapshotEntity {
                entity_id: id,
                prefab_id,
                pos: [x, 0.0, z],
                facing_rad: 0.0,
                scale,
                anim_speed: 0.0,
                tint: [1.0; 4],
            });
        }

        let lights = vec![
            DynamicLightSpec::campfire(1, [0.0, 1.5, 0.0]),
            DynamicLightSpec::torch(2, [wilson_x, 1.6, wilson_z]),
            DynamicLightSpec::lantern(3, [5.8, 1.3, 2.8]),
        ];

        RenderSnapshot {
            sim_tick: tick,
            sim_time_sec: tick as f64 / WORLD_SIM_HZ,
            day_phase_01: 0.96, // Deep DST night with warm golden firelight pools
            camera_target: [0.0, 0.0, 0.0],
            camera_yaw: 0.0,
            camera_zoom: 24.0,
            entities,
            lights,
            ..Default::default()
        }
    };

    // Seed tick 0 and warm up GPU pipelines & sprite texture caches before timing.
    producer.publish(build_tick_snapshot(0));
    consumer.poll_latest();
    let warm_frame = consumer.sample(1.0, 1.0 / 240.0);
    let warm_light_state = DayNightLightingCurve::evaluate(warm_frame.day_phase_01, false);
    let warm_packed = pack_dynamic_lights(&warm_frame.lights, [0.0, 0.0], 0.0);
    scene.apply_interpolated_frame(&warm_frame, warm_light_state, warm_packed);
    let warm_pkt = scene.build_frame_packet(&camera, aspect, TimeOfDay::Night, 0.1, CameraMode::Base);
    let uploads = scene.drain_pending_sprite_textures();
    if !uploads.is_empty() {
        renderer.upload_sprite_textures(&uploads);
    }
    let base_hud = HudStats {
        fps: 240.0,
        p1_low_fps: 240.0,
        frame_ms: 4.16,
        visible_entities: warm_pkt.visible_entities,
        total_entities: warm_pkt.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: camera.heading_deg,
        zoom: camera.distance,
        time_of_day: TimeOfDay::Night,
        world_label: "M40_NIGHT_240HZ".to_string(),
        gameplay: None,
    };
    for _ in 0..8 {
        let _ = renderer.render_headless_no_readback(&warm_pkt, &base_hud)?;
    }

    // Spawn real 30Hz authoritative producer thread emitting 60 ticks.
    let producer_handle = std::thread::spawn(move || {
        let start = Instant::now();
        for tick in 1..=TOTAL_TICKS {
            let target_time = start + SIM_STEP.mul_f64(tick as f64);
            let now = Instant::now();
            if target_time > now {
                std::thread::sleep(target_time - now);
            }
            producer.publish(build_tick_snapshot(tick));
        }
    });

    let ts_batch = 512usize;
    renderer.configure_benchmark_timestamps(ts_batch);
    let ts_capacity = renderer.benchmark_timestamp_capacity().max(1);
    let mut gpu_times_ms: Vec<f64> = Vec::with_capacity(1024);
    let mut tracker = FrameTimeTracker::new(4096);
    let mut distinct_positions: BTreeSet<(i64, i64)> = BTreeSet::new();
    let mut last_tick_seen_at = Instant::now();
    let mut frames_rendered = 0usize;
    let mut gpu_batch_count = 0usize;
    let mut last_active_lights = 0usize;
    let mut last_lit_radiance = 0.0f32;
    let mut last_unlit_radiance = 0.0f32;
    let mut last_safe_fire = false;
    let mut last_safe_far = true;
    let mut last_frame_pkt = warm_pkt;
    let mut last_hud = base_hud;
    let mut prev_frame_start = Instant::now();
    let loop_start = Instant::now();

    while (frames_rendered < MIN_FRAMES || consumer.current_tick() < TOTAL_TICKS)
        && loop_start.elapsed() < Duration::from_secs(15)
    {
        if consumer.poll_latest() {
            last_tick_seen_at = Instant::now();
        }
        let frame_start = Instant::now();
        let wall_dt = frame_start.duration_since(prev_frame_start).as_secs_f32();
        let wall_ms = wall_dt as f64 * 1000.0;
        prev_frame_start = frame_start;

        let alpha = (last_tick_seen_at.elapsed().as_secs_f32() * WORLD_SIM_HZ as f32).clamp(0.0, 1.0);
        let interp = consumer.sample(alpha, wall_dt.max(1.0 / 2400.0));
        if let Some(wilson) = interp.entities.iter().find(|e| e.entity_id == 1) {
            distinct_positions.insert((
                (wilson.pos[0] * 1000.0).round() as i64,
                (wilson.pos[2] * 1000.0).round() as i64,
            ));
        }

        let light_state = DayNightLightingCurve::evaluate(interp.day_phase_01, false);
        let packed = pack_dynamic_lights(
            &interp.lights,
            [interp.camera_target[0], interp.camera_target[2]],
            interp.anim_phase_sec as f32,
        );
        last_active_lights = packed.active_count;
        last_lit_radiance = sample_light_level([0.8, 0.4], light_state.ambient_rgb, &packed.gpu_lights);
        last_unlit_radiance = sample_light_level([45.0, 45.0], light_state.ambient_rgb, &packed.gpu_lights);
        last_safe_fire = is_safe_from_charlie([0.8, 0.4], light_state.ambient_rgb, &packed.gpu_lights);
        last_safe_far = is_safe_from_charlie([45.0, 45.0], light_state.ambient_rgb, &packed.gpu_lights);

        scene.apply_interpolated_frame(&interp, light_state, packed);
        camera.target_x = interp.camera_target[0];
        camera.target_z = interp.camera_target[2];
        camera.distance = interp.camera_zoom;

        let pkt = scene.build_frame_packet(
            &camera,
            aspect,
            TimeOfDay::Night,
            interp.anim_phase_sec as f32,
            CameraMode::Base,
        );
        let uploads = scene.drain_pending_sprite_textures();
        if !uploads.is_empty() {
            renderer.upload_sprite_textures(&uploads);
        }

        let hud_i = HudStats {
            fps: if wall_ms > 0.0 { (1000.0 / wall_ms) as f32 } else { 0.0 },
            p1_low_fps: 0.0,
            frame_ms: wall_ms as f32,
            visible_entities: pkt.visible_entities,
            total_entities: pkt.total_entities,
            draw_calls: 0,
            triangles: 0,
            heading_deg: camera.heading_deg,
            zoom: camera.distance,
            time_of_day: TimeOfDay::Night,
            world_label: format!("M40_NIGHT_T{}", interp.curr_tick),
            gameplay: None,
        };

        if gpu_batch_count >= ts_capacity {
            gpu_times_ms.extend(renderer.read_benchmark_gpu_times_ms(gpu_batch_count)?);
            renderer.configure_benchmark_timestamps(ts_batch);
            gpu_batch_count = 0;
        }
        let (_rgba, _dc, _tris, _cpu_ms, _fence_ms, latency_ms) =
            renderer.render_headless_bench(&pkt, &hud_i, gpu_batch_count, false, frame_start)?;
        gpu_batch_count += 1;

        tracker.record_ms(latency_ms);
        frames_rendered += 1;
        last_frame_pkt = pkt;
        last_hud = hud_i;
    }

    producer_handle
        .join()
        .map_err(|_| "30Hz producer thread panicked".to_string())?;
    if gpu_batch_count > 0 {
        gpu_times_ms.extend(renderer.read_benchmark_gpu_times_ms(gpu_batch_count)?);
    }

    let frame_pct = tracker.percentiles();
    last_hud.p1_low_fps = if frame_pct.p99.is_finite() && frame_pct.p99 > 0.0 {
        (1000.0 / frame_pct.p99) as f32
    } else {
        0.0
    };

    // Capture a real 1280x720 night-lighting frame right after the timed loop so readback never skews pacing.
    let (png_rgba, _dc, _tris) = renderer.render_headless_rgba(&last_frame_pkt, &last_hud)?;
    let pixel_count = (width * height) as usize;
    let mut luma_sum = 0.0f64;
    let mut max_luma = 0.0f32;
    let mut bright_pixels = 0usize;
    for px in png_rgba.chunks_exact(4) {
        let luma = 0.299 * (px[0] as f32 / 255.0)
            + 0.587 * (px[1] as f32 / 255.0)
            + 0.114 * (px[2] as f32 / 255.0);
        luma_sum += luma as f64;
        if luma > max_luma {
            max_luma = luma;
        }
        if luma > 0.20 {
            bright_pixels += 1;
        }
    }
    let mean_luma = if pixel_count > 0 { luma_sum / pixel_count as f64 } else { 0.0 };
    if bright_pixels < 64 || max_luma < 0.25 {
        return Err(format!(
            "verify-240hz night screenshot appears blank/black (mean_luma={mean_luma:.4}, max_luma={max_luma:.4}, bright_pixels={bright_pixels})"
        ));
    }

    if let Some(ref out_png) = args.verify_240hz_out_png {
        save_rgba_png(png_rgba, width, height, out_png)?;
    }

    let gpu_pct = percentile_summary(&gpu_times_ms);
    let ticks_produced = consumer.current_tick();
    let subframe_ok =
        ticks_produced >= TOTAL_TICKS && distinct_positions.len() as u64 > ticks_produced * 3;
    let effective_fps = tracker.effective_fps();

    let report = serde_json::json!({
        "adapter": renderer.adapter_name(),
        "resolution": format!("{width}x{height}"),
        "frames_rendered": frames_rendered,
        "sim_ticks_produced": ticks_produced,
        "effective_fps": effective_fps,
        "frame_ms_p50": frame_pct.p50,
        "frame_ms_p95": frame_pct.p95,
        "frame_ms_p99": frame_pct.p99,
        "frame_ms_max": frame_pct.max,
        "frame_misses_240hz": tracker.miss_count_for_hz(240.0),
        "gpu_timing_method": renderer.gpu_timing_method(),
        "gpu_ms_p50": gpu_pct.p50,
        "gpu_ms_p95": gpu_pct.p95,
        "gpu_ms_p99": gpu_pct.p99,
        "gpu_ms_max": gpu_pct.max,
        "distinct_interpolated_positions": distinct_positions.len(),
        "subframe_interpolation_verified": subframe_ok,
        "active_lights": last_active_lights,
        "lit_radiance_at_fire": last_lit_radiance,
        "unlit_radiance_far": last_unlit_radiance,
        "charlie_safe_at_fire": last_safe_fire,
        "charlie_safe_far": last_safe_far,
        "png_path": args.verify_240hz_out_png.as_ref().map(|p| p.to_string_lossy().replace('\\', "/")),
        "png_mean_luma": mean_luma,
        "png_max_luma": max_luma,
        "png_bright_pixels": bright_pixels,
    });

    let serialized = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("serialize verify-240hz JSON failed: {e}"))?;
    if let Some(ref out_json) = args.verify_240hz_out_json {
        if let Some(parent) = out_json.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create JSON dir failed: {e}"))?;
            }
        }
        std::fs::write(out_json, &serialized)
            .map_err(|e| format!("write verify-240hz JSON failed: {e}"))?;
    }
    println!("{serialized}");

    if ticks_produced < TOTAL_TICKS {
        return Err(format!(
            "verify-240hz timed out before completing all ticks: produced={ticks_produced} < required={TOTAL_TICKS}"
        ));
    }
    if !subframe_ok {
        return Err(format!(
            "sub-frame interpolation failed: distinct_positions={} <= ticks*3={}",
            distinct_positions.len(),
            ticks_produced * 3
        ));
    }
    if !last_safe_fire || last_safe_far {
        return Err(format!(
            "night lighting safety check failed: safe_fire={last_safe_fire}, safe_far={last_safe_far}"
        ));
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
    let initial_camera = if args.fixed_camera_path {
        let mut path_camera = fixed_camera_path(0.0);
        path_camera.target_x += scene.default_focus.0;
        path_camera.target_z += scene.default_focus.1;
        path_camera
    } else {
        camera.clone()
    };
    let pkt0 = scene.build_frame_packet(&initial_camera, aspect, time_of_day, DEFAULT_ANIM_TIME_SEC, mode);
    let uploads = scene.drain_pending_sprite_textures();
    if !uploads.is_empty() {
        renderer.upload_sprite_textures(&uploads);
    }
    let hud = HudStats {
        fps: 0.0,
        p1_low_fps: 0.0,
        frame_ms: 0.0,
        visible_entities: pkt0.visible_entities,
        total_entities: pkt0.total_entities,
        draw_calls: 0,
        triangles: 0,
        heading_deg: initial_camera.heading_deg,
        zoom: initial_camera.distance,
        time_of_day,
        world_label: scene.world_label.clone(),
        gameplay: None,
    };
    for _ in 0..8 {
        let _ = renderer.render_headless_no_readback(&pkt0, &hud)?;
    }

    renderer.configure_benchmark_timestamps(frames);
    let timestamp_capacity = renderer.benchmark_timestamp_capacity();
    let mut gpu_times = Vec::with_capacity(frames);
    let mut cpu_submit_ms = Vec::with_capacity(frames);
    let mut fence_completion_ms = Vec::with_capacity(frames);
    let mut input_latency_ms = Vec::with_capacity(frames);
    let mut screenshots = Vec::with_capacity(3);
    let mut interpolation_frames = 0usize;
    let mut new_world_frames = 0usize;
    let mut repeated_present_frames = 0usize;
    let mut last_dc = 0;
    let mut last_tris = 0;
    let mut last_vis = 0;
    let total_start = Instant::now();
    let mut previous_frame_started: Option<Instant> = None;
    let mut previous_world_time: Option<f64> = None;
    let mut previous_camera: Option<DstCamera> = None;
    let mut clock = PresentationClock::default();
    let midpoint = frames / 2;
    for i in 0..frames {
        if timestamp_capacity > 0 && i > 0 && i % timestamp_capacity == 0 {
            gpu_times.extend(renderer.read_benchmark_gpu_times_ms(timestamp_capacity)?);
            renderer.configure_benchmark_timestamps(frames - i);
        }
        let input_started = Instant::now();
        let measured_frame_ms = previous_frame_started
            .map(|previous| input_started.duration_since(previous).as_secs_f32() * 1000.0)
            .unwrap_or(0.0);
        if let Some(previous) = previous_frame_started {
            clock.advance_wall_time(input_started.duration_since(previous).as_secs_f64());
        }
        previous_frame_started = Some(input_started);
        let t = if frames <= 1 { 0.0 } else { i as f32 / (frames - 1) as f32 };
        let frame_camera = if args.fixed_camera_path {
            let mut path_camera = fixed_camera_path(t);
            path_camera.target_x += scene.default_focus.0;
            path_camera.target_z += scene.default_focus.1;
            path_camera
        } else {
            camera.clone()
        };
        let world_time = clock.presentation_time_seconds();
        let camera_changed = previous_camera.as_ref().is_none_or(|previous| {
            previous.target_x != frame_camera.target_x
                || previous.target_z != frame_camera.target_z
                || previous.heading_deg != frame_camera.heading_deg
                || previous.pitch_deg != frame_camera.pitch_deg
                || previous.distance != frame_camera.distance
        });
        let world_time_changed = previous_world_time.is_none_or(|previous| world_time > previous);
        let is_new_world_frame = camera_changed || world_time_changed;
        previous_camera = Some(frame_camera.clone());
        previous_world_time = Some(world_time);
        let anim_time = DEFAULT_ANIM_TIME_SEC + world_time as f32;
        let pkt = scene.build_frame_packet(
            &frame_camera,
            aspect,
            time_of_day,
            anim_time,
            mode,
        );
        let uploads = scene.drain_pending_sprite_textures();
        if !uploads.is_empty() {
            renderer.upload_sprite_textures(&uploads);
        }
        last_vis = pkt.visible_entities;
        let measured_frame_hz = if measured_frame_ms > 0.0 { 1000.0 / measured_frame_ms } else { 0.0 };
        let hud_i = HudStats {
            fps: measured_frame_hz,
            p1_low_fps: measured_frame_hz,
            frame_ms: measured_frame_ms,
            visible_entities: last_vis,
            total_entities: pkt.total_entities,
            draw_calls: last_dc,
            triangles: last_tris,
            heading_deg: frame_camera.heading_deg,
            zoom: frame_camera.distance,
            time_of_day,
            world_label: scene.world_label.clone(),
            gameplay: None,
        };
        let take_start = args.screenshot_start.as_ref().filter(|_| i == 0);
        let take_mid = args.screenshot_mid.as_ref().filter(|_| i == midpoint);
        let take_end = args.screenshot_end.as_ref().filter(|_| i + 1 == frames);
        let capture_pixels = take_start.is_some() || take_mid.is_some() || take_end.is_some();
        let (rgba, dc, tris, cpu_ms, fence_ms, latency_ms) = renderer.render_headless_bench(
            &pkt,
            &hud_i,
            i,
            capture_pixels,
            input_started,
        )?;
        for path in [take_start, take_mid, take_end].into_iter().flatten() {
            screenshots.push((path.clone(), rgba.clone()));
        }
        last_dc = dc;
        last_tris = tris;
        cpu_submit_ms.push(cpu_ms);
        fence_completion_ms.push(fence_ms);
        input_latency_ms.push(latency_ms);
        if clock.interpolation_alpha() > 0.0 {
            interpolation_frames += 1;
        }
        if is_new_world_frame {
            new_world_frames += 1;
        } else {
            repeated_present_frames += 1;
        }
    }
    let total_seconds = total_start.elapsed().as_secs_f64();
    let frames_completed = cpu_submit_ms.len();
    let measured_hz = if total_seconds > 0.0 { frames_completed as f64 / total_seconds } else { 0.0 };
    let new_world_frame_hz = if total_seconds > 0.0 { new_world_frames as f64 / total_seconds } else { 0.0 };
    let cpu_percentiles = percentile_summary(&cpu_submit_ms);
    if timestamp_capacity > 0 {
        let remainder = frames_completed % timestamp_capacity;
        let final_batch_frames = if remainder == 0 { timestamp_capacity } else { remainder };
        gpu_times.extend(renderer.read_benchmark_gpu_times_ms(final_batch_frames)?);
    }
    let gpu_samples = if gpu_times.len() == frames_completed { &gpu_times } else { &fence_completion_ms };
    let gpu_percentiles = percentile_summary(gpu_samples);
    let input_latency_average = if input_latency_ms.is_empty() {
        0.0
    } else {
        input_latency_ms.iter().sum::<f64>() / input_latency_ms.len() as f64
    };
    let path_string = |path: &Option<PathBuf>| {
        path.as_ref().map(|p| p.to_string_lossy().replace('\\', "/"))
    };
    for (path, rgba) in screenshots {
        save_rgba_png(rgba, args.width, args.height, &path)?;
    }

    let report = if args.fixed_camera_path {
        serde_json::json!({
            "fixed_camera_path": true,
            "resolution": format!("{}x{}", args.width, args.height),
            "entity_count": scene.total_entity_count(),
            "renderer": renderer.adapter_name(),
            "gpu_timing_method": renderer.gpu_timing_method(),
            "frames_completed": frames_completed,
            "world_sim_hz": WORLD_SIM_HZ,
            "new_world_frame_hz": new_world_frame_hz,
            "present_hz": measured_hz,
            "interpolation_frames": interpolation_frames,
            "repeated_present_frames": repeated_present_frames,
            "input_latency_ms": input_latency_average,
            "vram_peak_mb": renderer.vram_peak_mb(),
            "cpu_submit_ms": {
                "p50": cpu_percentiles.p50,
                "p95": cpu_percentiles.p95,
                "p99": cpu_percentiles.p99,
                "max": cpu_percentiles.max
            },
            "gpu_pass_ms": {
                "p50": gpu_percentiles.p50,
                "p95": gpu_percentiles.p95,
                "p99": gpu_percentiles.p99,
                "max": gpu_percentiles.max
            },
            "screenshots": {
                "start": path_string(&args.screenshot_start),
                "mid": path_string(&args.screenshot_mid),
                "end": path_string(&args.screenshot_end)
            }
        })
    } else {
        serde_json::json!({
            "mode": "benchmark",
            "adapter": renderer.adapter_name(),
            "world": scene.world_label,
            "frames": frames,
            "width": args.width,
            "height": args.height,
            "avg_fps": measured_hz,
            "visible_entities": last_vis,
            "total_entities": scene.total_entity_count(),
            "draw_calls": last_dc,
            "triangles": last_tris,
        })
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report).map_err(|e| format!("JSON encoding failed: {e}"))?);
    } else {
        println!("{report}");
    }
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
    sim_clock: PresentationClock,
    last_frame: Instant,
    frame_times_ms: VecDeque<f32>,
    last_draw_calls: usize,
    last_triangles: usize,
    keys_held: [bool; 4], // W, S, A, D
    network: Option<NetworkClient>,
    v07_minimap: Option<(ServerMap, MinimapFogOfWar)>,
    show_minimap: bool,
    last_move_sent: Instant,
    ui: UiState,
    last_ui_layout: UiLayout,
    icons: IconAtlasCatalog,
    colour_cubes: ColourCubeManager,
    weather_fx: WeatherFxSystem,
    mouse_ctrl: MouseInputController,
    audio: AudioEngine,
    last_v10_audio_emitted: u32,
    hybrid_sim: Option<opendst_client::hybrid_runner::HybridSimHandle>,
    hybrid_pending: Option<opendst_client::hybrid_runner::HybridSimPending>,
    hybrid_vfs: Option<Arc<VirtualFs>>,
    hybrid_boot_started: Option<Instant>,
    hybrid_consumer: Option<opendst_client::interp::SnapshotConsumer>,
    hybrid_fev_router: Option<opendst_client::fev_audio::FevAudioRouter>,
    hybrid_ui: Option<opendst_client::ui_runtime::HybridUiBridge>,
    hybrid_last_draw_list: Option<opendst_lua::UiDrawList>,
    hybrid_ui_gen: u64,
    hybrid_ui_cached_vp: (u32, u32),
    hybrid_cached_batch: Option<opendst_client::ui_batcher::UiCompiledBatch>,
    hybrid_cached_active_atlases: std::collections::HashSet<u32>,
    hybrid_cached_active_anims: std::collections::HashSet<u32>,
    hybrid_pending_evict_atlases: std::collections::BTreeSet<u32>,
    hybrid_pending_evict_anims: std::collections::BTreeSet<u32>,
    hybrid_ime_enabled: bool,
    hybrid_last_tick_at: Instant,
    last_title_update: Instant,
    last_mem_diag: Instant,
    lan_browser: Option<LanServerBrowser>,
    last_lan_poll: Instant,
    use_v20_ui: bool,
    _host_server: Option<JoinHandle<()>>,
    window: Option<Arc<Window>>,
    renderer: Option<WgpuRenderer>,
}

fn resolve_live_weather_telemetry(hud: Option<&opendst_net::PlayerHudSnapshot>) -> (u8, i16, u8, u8) {
    hud.map(|snap| (snap.season, snap.ambient_temp_c_x10, snap.wetness_u8, snap.rain_rate_u8))
        .unwrap_or((0, 180, 0, 0))
}

impl InteractiveApp {
    fn current_player_xz(&self) -> (f32, f32) {
        self.network
            .as_ref()
            .and_then(|n| n.last_hud.as_ref())
            .map(|hud| opendst_net::QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16))
            .unwrap_or((self.camera.target_x, self.camera.target_z))
    }

    fn is_water_at(&self, wx: f32, wz: f32, player_xz: (f32, f32)) -> bool {
        self.v07_minimap
            .as_ref()
            .is_some_and(|(map, _)| map.is_ocean_tile_at_point(wx, 0.0, wz))
            || (self
                .network
                .as_ref()
                .and_then(|n| n.last_hud.as_ref())
                .is_some_and(|hud| opendst_world::worldsim::is_ocean_tile(hud.current_tile_id))
                && (wx - player_xz.0).hypot(wz - player_xz.1) < 1.5)
    }

    fn existing_structure_positions(&self, player_xz: (f32, f32)) -> Vec<(f32, f32)> {
        self.network
            .as_ref()
            .map(|net| {
                net.client_replica
                    .values()
                    .filter(|e| e.prefab_id != 0)
                    .map(|e| opendst_net::QuantizedEntityNetState::to_world_pos(e.x_q16, e.z_q16))
                    .filter(|&(ex, ez)| (ex - player_xz.0).hypot(ez - player_xz.1) >= 0.45)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn prepare_connected_scene(&mut self, character_id: u8) {
        self.scene = WorldScene::build_day1_ground_scene(None);
        self.scene.enable_skeleton_rendering();
        self.scene.set_active_character(character_id, 1);
        if let Some(ref mut r) = self.renderer {
            let ground = self.scene.take_ground_textures();
            r.upload_ground_textures(&ground);
            r.upload_terrain_mesh(self.scene.terrain_vertices());
        }
    }

    fn start_host_and_connect(&mut self, character_id: u8) {
        match spawn_host_server(1337) {
            Ok((address, handle)) => {
                match NetworkClient::connect(&address.to_string(), "opendst-client", Duration::from_secs(12)) {
                    Ok(mut cli) => {
                        let _ = cli.send_command(opendst_net::NetCommandKind::SelectFullCharacter { character_id });
                        self.prepare_connected_scene(character_id);
                        self._host_server = Some(handle);
                        self.network = Some(cli);
                        self.ui.status_message = None;
                        self.ui.screen = ClientScreen::InGame;
                        self.audio.play_ui_click();
                    }
                    Err(e) => {
                        eprintln!("[OpenDST] host connect failed: {e}");
                        self.ui.status_message = Some(format!("HOST CONNECT FAILED: {e}"));
                    }
                }
            }
            Err(e) => {
                eprintln!("[OpenDST] spawn_host_server failed: {e}");
                self.ui.status_message = Some(format!("HOST START FAILED: {e}"));
            }
        }
    }

    fn connect_to_server(&mut self, addr: &str) {
        let trimmed = addr.trim();
        match NetworkClient::connect(trimmed, "opendst-client", Duration::from_secs(12)) {
            Ok(cli) => {
                self.prepare_connected_scene(self.ui.selected_character);
                self.network = Some(cli);
                self.ui.status_message = None;
                self.ui.screen = ClientScreen::InGame;
                self.audio.play_ui_click();
            }
            Err(e) => {
                eprintln!("[OpenDST] connect {trimmed} failed: {e}");
                self.ui.status_message = Some(format!("CONNECT FAILED: {e}"));
            }
        }
    }

    fn sync_discovered_servers_from_browser(&mut self) {
        let Some(browser) = self.lan_browser.as_mut() else {
            return;
        };
        let _ = browser.poll();
        let entries: Vec<DiscoveredServerEntry> = browser
            .servers()
            .into_iter()
            .map(|srv| DiscoveredServerEntry {
                name: srv.info.server_name,
                addr: srv.game_addr.to_string(),
                scenario: srv.info.scenario_name,
                players: srv.info.players_online.min(u8::MAX as u16) as u8,
                max_players: srv.info.max_players.min(u8::MAX as u16) as u8,
                day: srv.info.world_day,
                ping_ms: srv.ping_ms.round().clamp(0.0, u16::MAX as f32) as u16,
            })
            .collect();
        self.ui.discovered_servers = entries;
        if self.ui.discovered_servers.is_empty() {
            self.ui.selected_server = None;
        } else if self
            .ui
            .selected_server
            .is_none_or(|idx| idx >= self.ui.discovered_servers.len())
        {
            self.ui.selected_server = Some(0);
        }
    }

    fn refresh_lan_servers(&mut self) {
        if self.lan_browser.is_none() {
            match LanServerBrowser::bind("0.0.0.0:0") {
                Ok(browser) => self.lan_browser = Some(browser),
                Err(e) => {
                    eprintln!("[OpenDST] LanServerBrowser bind failed: {e}");
                    self.ui.status_message = Some(format!("LAN SCAN FAILED: {e}"));
                    return;
                }
            }
        }
        if let Some(browser) = self.lan_browser.as_mut() {
            let loopback = std::net::SocketAddr::from(([127, 0, 0, 1], LAN_DISCOVERY_DEFAULT_PORT));
            let _ = browser.send_probe_to(loopback);
            let _ = browser.send_broadcast_probe(LAN_DISCOVERY_DEFAULT_PORT);
        }
        self.last_lan_poll = Instant::now();
        self.sync_discovered_servers_from_browser();
    }

    fn dispatch_extended_ui_actions(&mut self) {
        for ext in self.ui.take_extended_actions() {
            match ext {
                ExtendedUiAction::SelectFullCharacter(id) => {
                    let cid = id.min(17);
                    self.ui.selected_character = cid;
                    if self.network.is_none() {
                        self.start_host_and_connect(cid);
                    } else {
                        self.scene.set_active_character(cid, 1);
                        if let Some(net) = &mut self.network {
                            let _ = net.send_command(
                                opendst_net::NetCommandKind::SelectFullCharacter {
                                    character_id: cid,
                                },
                            );
                        }
                        self.ui.status_message = None;
                        self.ui.screen = ClientScreen::InGame;
                        self.audio.play_ui_click();
                    }
                }
                ExtendedUiAction::CookCrockpot(slots) => {
                    match (
                        item_code_to_cooking_index(slots[0]),
                        item_code_to_cooking_index(slots[1]),
                        item_code_to_cooking_index(slots[2]),
                        item_code_to_cooking_index(slots[3]),
                    ) {
                        (Some(ing0), Some(ing1), Some(ing2), Some(ing3)) => {
                            let Some(net) = self.network.as_mut() else {
                                self.ui.crockpot.cooking = false;
                                self.ui.status_message =
                                    Some("Connect to a server to cook".to_string());
                                continue;
                            };
                            match net.send_command(opendst_net::NetCommandKind::CookFullPot {
                                ing0,
                                ing1,
                                ing2,
                                ing3,
                                portable: self.ui.selected_character == 12,
                            }) {
                                Ok(()) => {
                                    self.ui.finish_crockpot_cook();
                                    let px = self.current_player_xz();
                                    self.audio.play_foley(FoleyKind::CookFinish, px, px, 0.9);
                                }
                                Err(e) => {
                                    self.ui.crockpot.cooking = false;
                                    self.ui.status_message = Some(format!("Cook failed: {e}"));
                                }
                            }
                        }
                        _ => {
                            self.ui.crockpot.cooking = false;
                            self.ui.status_message =
                                Some("INVALID CROCKPOT INGREDIENTS".to_string());
                        }
                    }
                }
                ExtendedUiAction::TransferContainerSlot {
                    slot,
                    from_container,
                } => {
                    if let Some(net) = &mut self.network {
                        let _ = net.send_command(opendst_net::NetCommandKind::ContainerTransfer {
                            container_id: 0,
                            slot: slot.min(u8::MAX as usize) as u8,
                            to_container: !from_container,
                        });
                    }
                    self.audio.play_ui_click();
                }
                ExtendedUiAction::RefreshLanServers => {
                    self.refresh_lan_servers();
                }
                ExtendedUiAction::ConnectServer(addr) => {
                    self.connect_to_server(&addr);
                }
            }
        }
    }

    fn dispatch_ui_actions(&mut self, actions: Vec<UiAction>, event_loop: &ActiveEventLoop) {
        for action in actions {
            match action {
                UiAction::StartHostPlay => {
                    if self.network.is_none() {
                        self.start_host_and_connect(self.ui.selected_character);
                    } else {
                        self.ui.status_message = None;
                        self.ui.screen = ClientScreen::InGame;
                    }
                }
                UiAction::ConnectServer(addr) => {
                    self.connect_to_server(&addr);
                }
                UiAction::SelectCharacter(cid) => {
                    self.ui.selected_character = cid;
                    if self.network.is_none() {
                        self.start_host_and_connect(cid);
                    } else {
                        self.scene.set_active_character(cid, 1);
                        if let Some(net) = &mut self.network {
                            let _ = net.send_command(opendst_net::NetCommandKind::SelectFullCharacter { character_id: cid });
                        }
                        self.ui.status_message = None;
                        self.ui.screen = ClientScreen::InGame;
                        self.audio.play_ui_click();
                    }
                }
                UiAction::CraftRecipe(recipe_id) => {
                    if let Some(net) = &mut self.network {
                        let _ = net.send_command(opendst_net::NetCommandKind::CraftRecipe { recipe_id });
                    }
                    self.audio.play_foley(FoleyKind::Craft, (self.camera.target_x, self.camera.target_z), (self.camera.target_x, self.camera.target_z), 0.8);
                }
                UiAction::StartPlacement(recipe_code) => {
                    let player_xz = self.current_player_xz();
                    if self.mouse_ctrl.begin_placement_code(recipe_code, player_xz, 6.0, 1.5) {
                        self.ui.placement_ghost = self.mouse_ctrl.placement_ghost().cloned();
                    } else {
                        self.ui.placement_ghost = None;
                    }
                    self.audio.play_ui_click();
                }
                UiAction::DeployAt { recipe_code, x, z } => {
                    if let Some(net) = &mut self.network {
                        let _ = net.send_command(opendst_net::NetCommandKind::DeployStructureAt { recipe_id: recipe_code, x, z });
                    }
                    self.audio.play_foley(FoleyKind::Craft, (x, z), (self.camera.target_x, self.camera.target_z), 0.9);
                }
                UiAction::UseInventorySlot(slot) => {
                    if let Some(net) = &mut self.network {
                        let _ = net.send_command(opendst_net::NetCommandKind::UseItem { slot });
                    }
                    self.audio.play_ui_click();
                }
                UiAction::TriggerSave => {
                    if let Some(net) = &mut self.network {
                        let _ = net.send_command(opendst_net::NetCommandKind::RequestSave);
                    }
                    self.audio.play_ui_click();
                }
                UiAction::ToggleMute => {
                    let muted = !self.audio.is_muted();
                    self.audio.set_muted(muted);
                    self.ui.muted = muted;
                }
                UiAction::ToggleMinimap => {
                    self.show_minimap = !self.show_minimap;
                    self.ui.minimap_open = self.show_minimap;
                }
                UiAction::ReturnToMenu => {
                    if let Some(mut net) = self.network.take() {
                        let _ = net.disconnect();
                    }
                    self._host_server = None;
                    self.mouse_ctrl = MouseInputController::new();
                    self.ui.placement_ghost = None;
                    self.ui.active_drag = None;
                    self.ui.open_container = None;
                    self.ui.close_crockpot();
                    self.ui.container.open = false;
                    self.ui.world_map.open = false;
                    self.ui.active_boss = None;
                    self.ui.status_message = None;
                    self.last_v10_audio_emitted = 0;
                    self.ui.screen = ClientScreen::MainMenu;
                    self.audio.play_ui_click();
                }
                UiAction::QuitApp => event_loop.exit(),
                UiAction::WorldClick { x, y, button } => {
                    if let Some(ref r) = self.renderer {
                        let (vw, vh) = r.size();
                        if let Some((wx, wz)) = screen_to_world_ground(x, y, vw as f32, vh as f32, &self.camera) {
                            if button == PointerButton::Left {
                                self.mouse_ctrl.set_click_waypoint(MoveWaypoint { x: wx, z: wz, stop_dist: 0.4 });
                            } else if let Some(net) = &mut self.network {
                                let _ = net.send_command(opendst_net::NetCommandKind::SmartAction);
                            }
                        }
                    }
                }
                UiAction::EquipOrSwapSlots { .. }
                | UiAction::TransferContainerSlot { .. }
                | UiAction::TakeContainerSlot { .. } => {}
            }
        }
        self.dispatch_extended_ui_actions();
    }

    fn poll_hybrid_pending(&mut self) {
        let outcome = match self.hybrid_pending.as_mut() {
            Some(pending) => pending.try_finish(),
            None => return,
        };
        match outcome {
            Some(Ok(sim)) => {
                self.hybrid_pending = None;
                let elapsed = self
                    .hybrid_boot_started
                    .take()
                    .map(|t| t.elapsed().as_secs_f32())
                    .unwrap_or(0.0);
                let init = sim.init().clone();
                let vfs = self
                    .hybrid_vfs
                    .clone()
                    .expect("hybrid_vfs must be set while hybrid_pending is active");
                let focus_xz = [
                    (init.player_xz[0] + init.campfire_xz[0]) * 0.5,
                    (init.player_xz[1] + init.campfire_xz[1]) * 0.5,
                ];
                let mut h_scene = WorldScene::from_hybrid_terrain(
                    Arc::clone(&vfs),
                    init.terrain.width,
                    init.terrain.height,
                    init.terrain.tile_scale,
                    init.terrain.tiles,
                    focus_xz,
                    init.world_label,
                );
                h_scene.enable_skeleton_rendering();
                self.scene = h_scene;
                self.camera = init_camera(&self.scene, CameraMode::Base);
                self.camera.target_x = init.player_xz[0];
                self.camera.target_z = init.player_xz[1];
                let (vw, vh) = if let Some(ref mut r) = self.renderer {
                    let ground = self.scene.take_ground_textures();
                    r.upload_ground_textures(&ground);
                    r.upload_terrain_mesh(self.scene.terrain_vertices());
                    r.size()
                } else {
                    (self.width, self.height)
                };
                let _ = sim.set_ui_viewport(vw as f32, vh as f32);
                let mut router = opendst_client::fev_audio::FevAudioRouter::new();
                router.mount_vfs(&vfs);
                self.hybrid_fev_router = Some(router);
                self.hybrid_ui = Some(opendst_client::ui_runtime::HybridUiBridge::new(vfs));
                self.hybrid_last_tick_at = Instant::now();
                self.hybrid_sim = Some(sim);
                self.last_title_update = Instant::now() - Duration::from_secs(1);
                eprintln!(
                    "[OpenDST] hybrid-live ready in {:.1}s (player=({:.1},{:.1}) guid={})",
                    elapsed, init.player_xz[0], init.player_xz[1], init.player_guid
                );
            }
            Some(Err(e)) => {
                self.hybrid_pending = None;
                eprintln!("[OpenDST] hybrid-live OfficialSimHost boot failed: {e}");
                std::process::exit(8);
            }
            None => {
                if self.last_title_update.elapsed() >= Duration::from_millis(150) {
                    if let (Some(ref win), Some(ref pending)) =
                        (&self.window, &self.hybrid_pending)
                    {
                        let elapsed = self
                            .hybrid_boot_started
                            .map(|t| t.elapsed().as_secs_f32())
                            .unwrap_or(0.0);
                        win.set_title(&format!(
                            "OpenDST — Loading: {} ({elapsed:.1}s)",
                            pending.status_text()
                        ));
                    }
                    self.last_title_update = Instant::now();
                }
            }
        }
    }
}

impl ApplicationHandler for InteractiveApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(WINDOW_TITLE)
            .with_inner_size(PhysicalSize::new(self.width, self.height));
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let surface = instance.create_surface(window.clone()).expect("create surface");
        let sz = window.inner_size();
        let mut renderer =
            WgpuRenderer::new_for_surface(&instance, surface, sz.width, sz.height, self.unlocked_fps)
                .expect("init wgpu surface renderer");
        let ground = self.scene.take_ground_textures();
        renderer.upload_ground_textures(&ground);
        renderer.upload_terrain_mesh(self.scene.terrain_vertices());
        renderer.upload_ui_icon_textures(self.icons.texture_uploads());
        let init_lut = self.colour_cubes.snap_to(self.time_of_day, 0, false, 1.0).clone();
        renderer.upload_colour_cube(&init_lut, 1.0);
        eprintln!("[OpenDST] Vulkan GPU 就绪: {}", renderer.adapter_name());
        if let Some(ref sim) = self.hybrid_sim {
            let _ = sim.set_ui_viewport(sz.width as f32, sz.height as f32);
        }
        self.renderer = Some(renderer);
        self.window = Some(window);
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if self.hybrid_pending.is_some() {
            self.poll_hybrid_pending();
            if let Some(ref win) = self.window {
                win.request_redraw();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.hybrid_pending = None;
                if let Some(ref mut sim) = self.hybrid_sim {
                    match sim.shutdown() {
                        Ok(summary) => eprintln!(
                            "[OpenDST] hybrid-live sim shutdown cleanly: ticks={} sounds_fwd={} sounds_drop={} phase={}",
                            summary.ticks_executed,
                            summary.sound_events_forwarded,
                            summary.sound_events_dropped,
                            summary.final_phase
                        ),
                        Err(e) => eprintln!("[OpenDST] hybrid-live sim shutdown error: {e}"),
                    }
                }
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(ref mut r) = self.renderer {
                    r.resize(new_size.width, new_size.height);
                }
                if let Some(ref sim) = self.hybrid_sim {
                    let _ = sim.set_ui_viewport(new_size.width as f32, new_size.height as f32);
                }
            }
            WindowEvent::Ime(winit::event::Ime::Commit(text)) => {
                if let Some(ref sim) = self.hybrid_sim {
                    let (vw, vh) = self
                        .renderer
                        .as_ref()
                        .map(|r| r.size())
                        .unwrap_or((self.width, self.height));
                    let _ = sim.send_ui_input(
                        vw as f32,
                        vh as f32,
                        opendst_lua::UiInputEvent::TextInput(text),
                    );
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (mx, my) = (position.x as f32, position.y as f32);
                self.ui.pointer_position = Some((mx, my));
                if let Some(ref sim) = self.hybrid_sim {
                    let (vw, vh) = self
                        .renderer
                        .as_ref()
                        .map(|r| r.size())
                        .unwrap_or((self.width, self.height));
                    if let Some((wx, wz)) = screen_to_world_ground(mx, my, vw as f32, vh as f32, &self.camera) {
                        let hover_guid = self.scene.pick_world_entity_at_screen(
                            mx,
                            my,
                            vw as f32,
                            vh as f32,
                            &self.camera,
                            Some(sim.init().player_guid),
                        );
                        sim.update_world_pointer(wx, wz, hover_guid);
                    }
                    if let Err(e) = sim.send_ui_input(
                        vw as f32,
                        vh as f32,
                        opendst_lua::UiInputEvent::MouseMove { x: mx, y: my },
                    ) {
                        eprintln!("[OpenDST] hybrid-live MouseMove send error: {e}");
                    }
                    // Single authoritative input owner in --hybrid-live: never fall through to legacy MainMenu UI.
                    return;
                }
                let actions = self.ui.handle_pointer_move(mx, my, &self.last_ui_layout);
                if let Some(recipe_code) = self.ui.placement_ghost.as_ref().map(|g| g.recipe_code) {
                    if let Some(ref r) = self.renderer {
                        let (vw, vh) = r.size();
                        if let Some((wx, wz)) = screen_to_world_ground(mx, my, vw as f32, vh as f32, &self.camera) {
                            let player_xz = self.current_player_xz();
                            let in_water = self.is_water_at(wx, wz, player_xz);
                            let existing = self.existing_structure_positions(player_xz);
                            self.mouse_ctrl.begin_placement_code(recipe_code, player_xz, 6.0, 1.5);
                            if let Some(ghost) = self.mouse_ctrl.update_placement((wx, wz), in_water, &existing) {
                                self.ui.set_placement_position(ghost.world_x, ghost.world_z, ghost.valid, ghost.reason.clone());
                            } else {
                                self.ui.set_placement_position(wx, wz, false, Some("Placement is unavailable".to_string()));
                            }
                        }
                    }
                }
                self.dispatch_ui_actions(actions, event_loop);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(ref sim) = self.hybrid_sim {
                    let (vw, vh) = self
                        .renderer
                        .as_ref()
                        .map(|r| r.size())
                        .unwrap_or((self.width, self.height));
                    let (mx, my) = self.ui.pointer_position.unwrap_or((0.0, 0.0));
                    if let Some((wx, wz)) = screen_to_world_ground(mx, my, vw as f32, vh as f32, &self.camera) {
                        let hover_guid = self.scene.pick_world_entity_at_screen(
                            mx,
                            my,
                            vw as f32,
                            vh as f32,
                            &self.camera,
                            Some(sim.init().player_guid),
                        );
                        sim.update_world_pointer(wx, wz, hover_guid);
                    }
                    // P2-02: Preserve exact mouse button identity (left=1000, right=1001, middle=1002).
                    let dst_btn = match button {
                        MouseButton::Left => 1000,
                        MouseButton::Right => 1001,
                        MouseButton::Middle => 1002,
                        _ => return,
                    };
                    if let Err(e) = sim.send_ui_input(
                        vw as f32,
                        vh as f32,
                        opendst_lua::UiInputEvent::MouseButton {
                            button: dst_btn,
                            down: state == ElementState::Pressed,
                            x: mx,
                            y: my,
                        },
                    ) {
                        eprintln!("[OpenDST] hybrid-live MouseButton send error: {e}");
                    }
                    // Single authoritative input owner in --hybrid-live.
                    return;
                }
                let btn = match button {
                    MouseButton::Left => PointerButton::Left,
                    MouseButton::Right => PointerButton::Right,
                    _ => return,
                };
                let (mx, my) = self.ui.pointer_position.unwrap_or((0.0, 0.0));
                let actions = if state == ElementState::Pressed {
                    self.ui.handle_pointer_down(btn, mx, my, &self.last_ui_layout)
                } else {
                    self.ui.handle_pointer_up(btn, mx, my, &self.last_ui_layout)
                };
                self.dispatch_ui_actions(actions, event_loop);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => (p.y as f32) * 0.05,
                };
                if let Some(ref sim) = self.hybrid_sim {
                    let (vw, vh) = self
                        .renderer
                        .as_ref()
                        .map(|r| r.size())
                        .unwrap_or((self.width, self.height));
                    // Route wheel natively through Lua TheInput -> UI scroll or CONTROL_ZOOM_IN/OUT -> FollowCamera.
                    if let Err(e) = sim.send_ui_input(
                        vw as f32,
                        vh as f32,
                        opendst_lua::UiInputEvent::Scroll { delta_y: y },
                    ) {
                        eprintln!("[OpenDST] hybrid-live Scroll send error: {e}");
                    }
                    return;
                }
                if self.ui.screen == ClientScreen::InGame && self.ui.world_map.open {
                    self.ui.handle_scroll(y);
                } else if y > 0.0 {
                    self.camera.zoom_by(0.86);
                } else if y < 0.0 {
                    self.camera.zoom_by(1.16);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if let Some(ref sim) = self.hybrid_sim {
                    let (vw, vh) = self
                        .renderer
                        .as_ref()
                        .map(|r| r.size())
                        .unwrap_or((self.width, self.height));
                    if let PhysicalKey::Code(code) = event.physical_key {
                        let mapped_key = match code {
                            KeyCode::Backspace => Some(opendst_lua::KEY_BACKSPACE),
                            KeyCode::Enter | KeyCode::NumpadEnter => Some(opendst_lua::KEY_ENTER),
                            KeyCode::Escape => Some(opendst_lua::KEY_ESCAPE),
                            KeyCode::Tab => Some(9),
                            KeyCode::Space => Some(32),
                            KeyCode::Delete => Some(127),
                            KeyCode::ArrowUp => Some(273),
                            KeyCode::ArrowDown => Some(274),
                            KeyCode::ArrowRight => Some(275),
                            KeyCode::ArrowLeft => Some(276),
                            KeyCode::Home => Some(278),
                            KeyCode::End => Some(279),
                            KeyCode::ShiftLeft => Some(304),
                            KeyCode::ShiftRight => Some(303),
                            KeyCode::ControlLeft => Some(306),
                            KeyCode::ControlRight => Some(305),
                            KeyCode::AltLeft => Some(308),
                            KeyCode::AltRight => Some(307),
                            KeyCode::KeyA => Some(b'a' as i32),
                            KeyCode::KeyB => Some(b'b' as i32),
                            KeyCode::KeyC => Some(b'c' as i32),
                            KeyCode::KeyD => Some(b'd' as i32),
                            KeyCode::KeyE => Some(b'e' as i32),
                            KeyCode::KeyF => Some(b'f' as i32),
                            KeyCode::KeyG => Some(b'g' as i32),
                            KeyCode::KeyH => Some(b'h' as i32),
                            KeyCode::KeyI => Some(b'i' as i32),
                            KeyCode::KeyJ => Some(b'j' as i32),
                            KeyCode::KeyK => Some(b'k' as i32),
                            KeyCode::KeyL => Some(b'l' as i32),
                            KeyCode::KeyM => Some(b'm' as i32),
                            KeyCode::KeyN => Some(b'n' as i32),
                            KeyCode::KeyO => Some(b'o' as i32),
                            KeyCode::KeyP => Some(b'p' as i32),
                            KeyCode::KeyQ => Some(b'q' as i32),
                            KeyCode::KeyR => Some(b'r' as i32),
                            KeyCode::KeyS => Some(b's' as i32),
                            KeyCode::KeyT => Some(b't' as i32),
                            KeyCode::KeyU => Some(b'u' as i32),
                            KeyCode::KeyV => Some(b'v' as i32),
                            KeyCode::KeyW => Some(b'w' as i32),
                            KeyCode::KeyX => Some(b'x' as i32),
                            KeyCode::KeyY => Some(b'y' as i32),
                            KeyCode::KeyZ => Some(b'z' as i32),
                            KeyCode::Digit0 => Some(b'0' as i32),
                            KeyCode::Digit1 => Some(b'1' as i32),
                            KeyCode::Digit2 => Some(b'2' as i32),
                            KeyCode::Digit3 => Some(b'3' as i32),
                            KeyCode::Digit4 => Some(b'4' as i32),
                            KeyCode::Digit5 => Some(b'5' as i32),
                            KeyCode::Digit6 => Some(b'6' as i32),
                            KeyCode::Digit7 => Some(b'7' as i32),
                            KeyCode::Digit8 => Some(b'8' as i32),
                            KeyCode::Digit9 => Some(b'9' as i32),
                            _ => None,
                        };
                        // WASD / Q / E / Space / F / 1..0 route directly through Lua TheInput -> PlayerController -> FollowCamera.
                        let fallback = match code {
                            KeyCode::KeyT if pressed => {
                                Some(opendst_client::hybrid_runner::HybridGameplayAction::CycleTimeOfDay)
                            }
                            _ => None,
                        };
                        if let Some(key) = mapped_key {
                            if let Err(e) = sim.send_ui_input_with_action(
                                vw as f32,
                                vh as f32,
                                opendst_lua::UiInputEvent::Key { key, down: pressed },
                                fallback,
                            ) {
                                eprintln!("[OpenDST] hybrid-live Key send error: {e}");
                            }
                        }
                        if pressed {
                            if let Some(txt) = event.text.as_ref() {
                                if !txt.chars().all(char::is_control) {
                                    if let Err(e) = sim.send_ui_input(
                                        vw as f32,
                                        vh as f32,
                                        opendst_lua::UiInputEvent::TextInput(txt.to_string()),
                                    ) {
                                        eprintln!("[OpenDST] hybrid-live TextInput send error: {e}");
                                    }
                                }
                            }
                        }
                    }
                    // Never fall through to legacy MainMenu/network handlers in --hybrid-live.
                    return;
                }
                if let PhysicalKey::Code(code) = event.physical_key {
                    match code {
                        KeyCode::KeyW | KeyCode::ArrowUp => self.keys_held[0] = pressed,
                        KeyCode::KeyS | KeyCode::ArrowDown => self.keys_held[1] = pressed,
                        KeyCode::KeyA | KeyCode::ArrowLeft => self.keys_held[2] = pressed,
                        KeyCode::KeyD | KeyCode::ArrowRight => self.keys_held[3] = pressed,
                        KeyCode::KeyQ if pressed => self.camera.rotate_step(-45.0),
                        KeyCode::KeyE if pressed => self.camera.rotate_step(45.0),
                        KeyCode::KeyT if pressed => self.time_of_day = self.time_of_day.next(),
                        KeyCode::Space if pressed => {
                            if let Some(network) = &mut self.network {
                                if let Err(error) = network.send_command(opendst_net::NetCommandKind::SmartAction) {
                                    eprintln!("[OpenDST] SmartAction send failed: {error}");
                                }
                            } else {
                                self.paused = !self.paused;
                            }
                        }
                        KeyCode::KeyF if pressed => {
                            if let Some(network) = &mut self.network {
                                if let Err(error) = network.send_command(opendst_net::NetCommandKind::AttackNearest) {
                                    eprintln!("[OpenDST] AttackNearest send failed: {error}");
                                }
                            }
                        }
                        KeyCode::KeyZ | KeyCode::KeyX | KeyCode::KeyC | KeyCode::KeyR | KeyCode::KeyY
                        | KeyCode::KeyV | KeyCode::KeyB | KeyCode::KeyG | KeyCode::KeyN | KeyCode::KeyK
                        | KeyCode::KeyH | KeyCode::KeyJ | KeyCode::KeyL
                            if pressed =>
                        {
                            if let Some(network) = &mut self.network {
                                let recipe_id = match code {
                                    KeyCode::KeyZ => 1,  // Axe
                                    KeyCode::KeyX => 2,  // Campfire
                                    KeyCode::KeyC => 3,  // Pickaxe
                                    KeyCode::KeyR => 4,  // Torch
                                    KeyCode::KeyY => 5,  // ArmorGrass
                                    KeyCode::KeyV => 6,  // ResearchLab
                                    KeyCode::KeyB => 7,  // Firepit
                                    KeyCode::KeyG => 8,  // Rope
                                    KeyCode::KeyN => 9,  // Boards
                                    KeyCode::KeyK => 10, // CutStone
                                    KeyCode::KeyH => 11, // Spear
                                    KeyCode::KeyJ => 12, // ArmorWood
                                    KeyCode::KeyL => 13, // Cookpot
                                    _ => 0,
                                };
                                if recipe_id != 0 {
                                    if let Err(error) = network.send_command(opendst_net::NetCommandKind::CraftRecipe { recipe_id }) {
                                        eprintln!("[OpenDST] CraftRecipe({recipe_id}) send failed: {error}");
                                    }
                                }
                            }
                        }
                        KeyCode::Digit1 | KeyCode::Digit2 | KeyCode::Digit3 | KeyCode::Digit4 | KeyCode::Digit5
                        | KeyCode::Digit6 | KeyCode::Digit7 | KeyCode::Digit8 | KeyCode::Digit9 if pressed => {
                            if let Some(network) = &mut self.network {
                                let slot = match code {
                                    KeyCode::Digit1 => 0,
                                    KeyCode::Digit2 => 1,
                                    KeyCode::Digit3 => 2,
                                    KeyCode::Digit4 => 3,
                                    KeyCode::Digit5 => 4,
                                    KeyCode::Digit6 => 5,
                                    KeyCode::Digit7 => 6,
                                    KeyCode::Digit8 => 7,
                                    KeyCode::Digit9 => 8,
                                    _ => 0,
                                };
                                if let Err(error) = network.send_command(opendst_net::NetCommandKind::UseItem { slot }) {
                                    eprintln!("[OpenDST] UseItem({slot}) send failed: {error}");
                                }
                            }
                        }
                        KeyCode::F5 if pressed => {
                            if let Some(network) = &mut self.network {
                                if let Err(error) = network.send_command(opendst_net::NetCommandKind::RequestSave) {
                                    eprintln!("[OpenDST] RequestSave send failed: {error}");
                                }
                            }
                        }
                        KeyCode::KeyM if pressed => {
                            if self.use_v20_ui && self.ui.screen == ClientScreen::InGame {
                                self.ui.toggle_world_map();
                                if self.v07_minimap.is_some() {
                                    self.show_minimap = self.ui.world_map.open;
                                }
                            } else if self.v07_minimap.is_some() {
                                self.show_minimap = !self.show_minimap;
                                self.ui.minimap_open = self.show_minimap;
                            } else {
                                self.mode = match self.mode {
                                    CameraMode::Base => CameraMode::Overview,
                                    CameraMode::Overview => CameraMode::Base,
                                    CameraMode::Showcase => CameraMode::Base,
                                };
                                self.camera
                                    .set_mode(self.mode, self.scene.default_focus, self.scene.world_span);
                            }
                        }
                        KeyCode::KeyV if pressed && self.ui.screen == ClientScreen::InGame => {
                            let acts = self.ui.handle_key_down(UiKey::V);
                            self.dispatch_ui_actions(acts, event_loop);
                        }
                        KeyCode::Escape if pressed => {
                            let acts = self.ui.handle_key_down(UiKey::Escape);
                            self.dispatch_ui_actions(acts, event_loop);
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                if self.hybrid_pending.is_some() {
                    self.poll_hybrid_pending();
                }
                let now = Instant::now();
                let wall_dt = now.duration_since(self.last_frame).as_secs_f64();
                let dt = (wall_dt as f32).clamp(0.0001, 0.1);
                self.last_frame = now;
                if !self.paused {
                    self.sim_clock.advance_wall_time(wall_dt);
                }
                if self.ui.screen == ClientScreen::ServerBrowser
                    && self.last_lan_poll.elapsed() >= Duration::from_millis(250)
                {
                    self.sync_discovered_servers_from_browser();
                    self.last_lan_poll = Instant::now();
                }

                if let Some(hybrid_sim) = &self.hybrid_sim {
                    if let Some(ref mut router) = self.hybrid_fev_router {
                        hybrid_sim.drain_sounds(router, &mut self.audio);
                    }
                    for act in hybrid_sim.drain_gameplay_actions() {
                        match act {
                            opendst_client::hybrid_runner::HybridGameplayAction::ClearMoveKeys => {
                                self.keys_held = [false; 4];
                            }
                            opendst_client::hybrid_runner::HybridGameplayAction::CycleTimeOfDay => {
                                self.time_of_day = self.time_of_day.next();
                            }
                            _ => {}
                        }
                    }
                    if let Some(ref mut consumer) = self.hybrid_consumer {
                        if consumer.poll_latest() {
                            self.hybrid_last_tick_at = Instant::now();
                        }
                        if consumer.has_snapshot() {
                            let alpha = (self.hybrid_last_tick_at.elapsed().as_secs_f32() * WORLD_SIM_HZ as f32)
                                .clamp(0.0, 1.0);
                            let interp = consumer.sample(alpha, dt.max(1.0 / 2400.0));
                            // Drive DstCamera directly from vanilla Lua FollowCamera (zero free-camera pan).
                            self.camera.target_x = interp.camera_target[0];
                            self.camera.target_z = interp.camera_target[2];
                            self.camera.target_heading_deg = interp.camera_yaw;
                            self.camera.target_distance = interp.camera_zoom.clamp(12.0, 60.0);
                            self.audio.set_listener((self.camera.target_x, self.camera.target_z));
                            self.time_of_day = if interp.day_phase_01 >= 0.75 {
                                TimeOfDay::Night
                            } else if interp.day_phase_01 >= 0.50 {
                                TimeOfDay::Dusk
                            } else {
                                TimeOfDay::Day
                            };
                            let ls = DayNightLightingCurve::evaluate(interp.day_phase_01, false);
                            let packed = pack_dynamic_lights(
                                &interp.lights,
                                [self.camera.target_x, self.camera.target_z],
                                interp.anim_phase_sec as f32,
                            );
                            self.scene.apply_hybrid_interpolated_frame(&interp, ls, packed);
                            if let (Some((mx, my)), Some(ref r)) = (self.ui.pointer_position, self.renderer.as_ref()) {
                                let (vw, vh) = r.size();
                                if let Some((wx, wz)) = screen_to_world_ground(mx, my, vw as f32, vh as f32, &self.camera) {
                                    let hover_guid = self.scene.pick_world_entity_at_screen(
                                        mx,
                                        my,
                                        vw as f32,
                                        vh as f32,
                                        &self.camera,
                                        Some(hybrid_sim.init().player_guid),
                                    );
                                    hybrid_sim.update_world_pointer(wx, wz, hover_guid);
                                }
                            }
                        }
                    }
                } else if let Some(network) = &mut self.network {
                    if let Err(error) = network.pump() {
                        eprintln!("[OpenDST] UDP receive failed: {error}");
                    }
                    if let Some(ack) = network.last_save_ack.take() {
                        if ack.saved_ok {
                            eprintln!("[OpenDST] Save succeeded at tick {}", ack.server_tick);
                        } else {
                            eprintln!("[OpenDST] Save rejected by server at tick {}", ack.server_tick);
                        }
                    }
                    if self.last_move_sent.elapsed() >= Duration::from_millis(33) {
                        let screen_right = (self.keys_held[3] as i32 - self.keys_held[2] as i32) as f32;
                        let screen_forward = (self.keys_held[0] as i32 - self.keys_held[1] as i32) as f32;
                        if screen_right != 0.0 || screen_forward != 0.0 {
                            self.mouse_ctrl.clear_click_waypoint();
                        }
                        let (mx, mz) = if screen_right != 0.0 || screen_forward != 0.0 {
                            let right = self.camera.camera_right();
                            let heading = self.camera.heading_deg.to_radians();
                            let fwd_x = -heading.sin();
                            let fwd_z = -heading.cos();
                            let wx = right.x * screen_right + fwd_x * screen_forward;
                            let wz = right.z * screen_right + fwd_z * screen_forward;
                            let len = (wx * wx + wz * wz).sqrt().max(1.0);
                            (wx / len, wz / len)
                        } else if let (Some(wp), Some(hud)) = (self.mouse_ctrl.click_waypoint(), network.last_hud.as_ref()) {
                            let (px, pz) = opendst_net::QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
                            let dx = wp.x - px;
                            let dz = wp.z - pz;
                            let dist = dx.hypot(dz);
                            if dist <= wp.stop_dist.max(0.3) {
                                self.mouse_ctrl.clear_click_waypoint();
                                (0.0, 0.0)
                            } else {
                                (dx / dist, dz / dist)
                            }
                        } else {
                            (0.0, 0.0)
                        };
                        if let Err(error) = network.send_command(opendst_net::NetCommandKind::MoveIntent { x: mx, z: mz }) {
                            eprintln!("[OpenDST] MoveIntent send failed: {error}");
                        }
                        self.last_move_sent = Instant::now();
                    }
                    if let Some(hud) = &network.last_hud {
                        self.time_of_day = phase_time(hud.phase);
                        let (px, pz) = opendst_net::QuantizedEntityNetState::to_world_pos(hud.player_x_q16, hud.player_z_q16);
                        let blend = 1.0 - (-8.0 * dt).exp();
                        self.camera.target_x += (px - self.camera.target_x) * blend;
                        self.camera.target_z += (pz - self.camera.target_z) * blend;
                        self.audio.set_listener((px, pz));
                        if let Some((map, fog)) = &mut self.v07_minimap {
                            fog.reveal_world_radius(map, px, pz, 28.0);
                        }
                        if let Some(p2) = &network.last_phase2 {
                            self.scene.set_active_character(p2.full_character_id, 1);
                        } else if let Some(v10) = &network.last_v10 {
                            self.scene.set_active_character(v10.character_id, v10.wolfgang_form);
                        }
                        if let Some(v10) = &network.last_v10 {
                            self.audio.ingest_v10_delta(
                                self.last_v10_audio_emitted,
                                v10.audio_events_emitted,
                                v10.last_audio_event_kind,
                                (px, pz),
                            );
                            self.last_v10_audio_emitted = v10.audio_events_emitted;
                        }
                        self.scene.set_player_equipment(hud.hands_item, hud.body_item, 0);
                        sync_ui_state_from_hud(&mut self.ui, hud, network.last_v10.as_ref());
                        sync_boss_hud_from_phase2(&mut self.ui, network.last_phase2.as_ref());
                        sync_world_map_markers(
                            &mut self.ui,
                            hud,
                            network.last_phase2.as_ref(),
                            &network.client_replica,
                        );
                        self.scene.sync_from_net_entities(&network.client_replica);
                    }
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
                let avg_ms =
                    self.frame_times_ms.iter().sum::<f32>() / self.frame_times_ms.len().max(1) as f32;
                let mut sorted: Vec<f32> = self.frame_times_ms.iter().copied().collect();
                sorted.sort_by(|a, b| a.total_cmp(b));
                let p99_ms = sorted
                    .get((sorted.len() * 99) / 100)
                    .copied()
                    .unwrap_or(avg_ms);

                if let Some(ref mut r) = self.renderer {
                    let (w, h) = r.size();
                    let aspect = w as f32 / h.max(1) as f32;
                    let mut pkt = self.scene.build_frame_packet(
                        &self.camera,
                        aspect,
                        self.time_of_day,
                        DEFAULT_ANIM_TIME_SEC + self.sim_clock.presentation_time_seconds() as f32,
                        self.mode,
                    );
                    let sanity_ratio = self.ui.vitals.sanity;
                    let is_cave = self.network.as_ref().and_then(|n| n.last_cave.as_ref()).is_some_and(|c| c.shard_kind == 1);
                    let (season, ambient_temp_c_x10, wetness_u8, rain_rate_u8) =
                        resolve_live_weather_telemetry(self.network.as_ref().and_then(|n| n.last_hud.as_ref()));
                    let lut = self.colour_cubes.resolve_blended(self.time_of_day, season, is_cave, sanity_ratio, dt).clone();
                    r.upload_colour_cube(&lut, 1.0);
                    let w_env = WeatherEnv::from_hud(season, ambient_temp_c_x10, wetness_u8, rain_rate_u8, is_cave, self.camera.target_x, self.camera.target_z);
                    let mut w_verts = Vec::new();
                    self.weather_fx.step_and_emit(dt, &w_env, &pkt.point_lights, [self.camera.camera_right().x, 0.0, self.camera.camera_right().z], &mut w_verts);
                    WorldScene::append_particle_batch(&mut pkt, &w_verts);
                    let evicted = self.scene.drain_evicted_sprite_textures();
                    if !evicted.is_empty() {
                        r.remove_sprite_textures(&evicted);
                    }
                    let uploads = self.scene.drain_pending_sprite_textures();
                    if !uploads.is_empty() {
                        r.upload_sprite_textures(&uploads);
                    }
                    let gameplay = self.network.as_ref().and_then(|network| {
                        network.last_hud.as_ref().map(|hud| {
                            if let Some(v10) = &network.last_v10 {
                                let minimap_verts = if self.show_minimap {
                                    self.v07_minimap
                                        .as_ref()
                                        .map(|(map, fog)| {
                                            build_v10_minimap_overlay(
                                                map,
                                                fog,
                                                &network.client_replica,
                                                hud,
                                                w,
                                                h,
                                            )
                                        })
                                        .unwrap_or_default()
                                } else {
                                    Vec::new()
                                };
                                gameplay_hud_v10(hud, v10, minimap_verts, self.show_minimap, false)
                            } else if let Some(cave) = &network.last_cave {
                                gameplay_hud_v09(hud, cave, false)
                            } else if let Some(raid) = &network.last_raid {
                                gameplay_hud_v08(hud, raid, &network.client_replica, false)
                            } else if let Some((map, fog)) = &self.v07_minimap {
                                let minimap_verts = if self.show_minimap {
                                    build_v07_minimap_overlay(
                                        map,
                                        fog,
                                        &network.client_replica,
                                        hud,
                                        w,
                                        h,
                                    )
                                } else {
                                    Vec::new()
                                };
                                gameplay_hud_v07(hud, minimap_verts, false)
                            } else {
                                gameplay_hud(hud)
                            }
                        })
                    });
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
                        gameplay,
                    };
                    let cpu_resident_atlases = if let (Some(ref sim), Some(ref mut ui_bridge)) =
                        (&self.hybrid_sim, &mut self.hybrid_ui)
                    {
                        let cap = sim.ui_capture_state();
                        let ime_now = cap.captures_keyboard;
                        if ime_now {
                            self.keys_held = [false; 4];
                        }
                        if ime_now != self.hybrid_ime_enabled {
                            if let Some(ref win) = self.window {
                                win.set_ime_allowed(ime_now);
                            }
                            self.hybrid_ime_enabled = ime_now;
                        }
                        // Only clone & recompile UI when 30Hz sim published a new UiDrawList generation or viewport changed.
                        let mut needs_recompile = self.hybrid_ui_cached_vp != (w, h);
                        if let Some(poll) = sim.poll_ui_draw_list_if_newer(&mut self.hybrid_ui_gen) {
                            match poll {
                                opendst_client::hybrid_runner::UiSnapshotPoll::Updated(dl) => {
                                    self.hybrid_last_draw_list = if dl.commands.is_empty() {
                                        None
                                    } else {
                                        Some(dl)
                                    };
                                    needs_recompile = true;
                                }
                                opendst_client::hybrid_runner::UiSnapshotPoll::Contended => {}
                            }
                        }
                        if needs_recompile {
                            self.hybrid_ui_cached_vp = (w, h);
                            if let Some(dl) = self.hybrid_last_draw_list.as_ref() {
                                let frame = ui_bridge.compile_draw_list(dl, w, h, &[]);
                                let _ = r.upload_ui_batch_resources(
                                    &frame.batch,
                                    &frame.evicted_atlas_ids,
                                    ui_bridge.font(),
                                );
                                for extra_font in ui_bridge.extra_fonts() {
                                    let _ = r.upload_ui_font_if_needed(extra_font);
                                }
                                let _ = r.upload_ui_anim_textures(&frame.anim_uploads);
                                self.hybrid_pending_evict_atlases
                                    .extend(frame.evicted_atlas_ids.iter().copied());
                                self.hybrid_pending_evict_anims
                                    .extend(frame.anim_evicted_ids.iter().copied());
                                self.hybrid_cached_active_atlases =
                                    frame.batch.retained_atlases.keys().copied().collect();
                                self.hybrid_cached_active_anims = frame.active_anim_tex_ids;
                                self.hybrid_cached_batch = Some(frame.batch);
                            } else {
                                self.hybrid_cached_batch = None;
                                self.hybrid_cached_active_atlases.clear();
                                self.hybrid_cached_active_anims.clear();
                            }
                        }
                        ui_bridge.atlas_resident_ids()
                    } else {
                        std::collections::HashSet::new()
                    };
                    let render_res = if self.hybrid_sim.is_some() {
                        let res = r.render_to_surface_with_ui_batch(
                            &pkt,
                            &hud,
                            self.hybrid_cached_batch.as_ref(),
                        );
                        // P1-04: Persist deferred GPU atlas/anim retirements strictly AFTER queue.submit().
                        if !self.hybrid_pending_evict_atlases.is_empty() {
                            let evict_atlases: Vec<u32> =
                                self.hybrid_pending_evict_atlases.iter().copied().collect();
                            let still_atlases = r.retire_pending_ui_atlas_textures(
                                &evict_atlases,
                                &self.hybrid_cached_active_atlases,
                                &cpu_resident_atlases,
                            );
                            self.hybrid_pending_evict_atlases = still_atlases.into_iter().collect();
                        }
                        if !self.hybrid_pending_evict_anims.is_empty() {
                            let evict_anims: Vec<u32> =
                                self.hybrid_pending_evict_anims.iter().copied().collect();
                            r.retire_ui_anim_textures(&evict_anims, &self.hybrid_cached_active_anims);
                            self.hybrid_pending_evict_anims
                                .retain(|id| self.hybrid_cached_active_anims.contains(id));
                        }
                        res
                    } else {
                        let ui_opt = if self.use_v20_ui {
                            self.last_ui_layout = build_ui_layout(&self.ui, w, h, Some(&self.icons));
                            Some(&self.last_ui_layout)
                        } else {
                            None
                        };
                        r.render_to_surface_with_ui(&pkt, &hud, ui_opt, &[], self.use_v20_ui)
                    };
                    if let Ok((dc, tris)) = render_res {
                        self.last_draw_calls = dc;
                        self.last_triangles = tris;
                    }
                    if self.hybrid_pending.is_none()
                        && self.last_title_update.elapsed() >= Duration::from_millis(300)
                    {
                        if let Some(ref win) = self.window {
                            win.set_title(&format!(
                                "OpenDST — 240Hz Native Rust | {:.0} FPS (P1: {:.0}) | {:.1} ms | {} ents",
                                hud.fps, hud.p1_low_fps, hud.frame_ms, hud.visible_entities
                            ));
                        }
                        self.last_title_update = Instant::now();
                    }
                    if self.hybrid_sim.is_some()
                        && std::env::var_os("OPENDST_MEM_DIAG").is_some()
                        && self.last_mem_diag.elapsed() >= Duration::from_secs(3)
                    {
                        let ui_cpu_mb = self
                            .hybrid_ui
                            .as_ref()
                            .map(|u| u.atlas_cache_bytes() as f64 / (1024.0 * 1024.0))
                            .unwrap_or(0.0);
                        let (fev_banks, _fev_pcm_clips, fev_pcm_bytes, fev_dec) = self
                            .hybrid_fev_router
                            .as_ref()
                            .map(|router| router.cache_diag())
                            .unwrap_or((0, 0, 0, 0));
                        let fev_pcm_mb = fev_pcm_bytes as f64 / (1024.0 * 1024.0);
                        eprintln!(
                            "[MEM_DIAG] fps={:.1} vram_mb={:.1} ui_cpu_mb={:.1} sprite_gpu={} ui_atlas_gpu={} ui_anim_gpu={} ui_gen={} ents={} dc={} cam=({:.2},{:.2}) head={:.1} dist={:.1} fev_banks={} fev_pcm_mb={:.1} fev_dec={}",
                            hud.fps,
                            r.tracked_gpu_bytes() as f64 / (1024.0 * 1024.0),
                            ui_cpu_mb,
                            r.sprite_gpu_count(),
                            r.ui_atlas_gpu_count(),
                            r.ui_anim_gpu_count(),
                            self.hybrid_ui_gen,
                            hud.visible_entities,
                            self.last_draw_calls,
                            self.camera.target_x,
                            self.camera.target_z,
                            self.camera.heading_deg,
                            self.camera.distance,
                            fev_banks,
                            fev_pcm_mb,
                            fev_dec,
                        );
                        self.last_mem_diag = Instant::now();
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

#[cfg(test)]
mod main_tests {
    use super::*;

    #[test]
    fn live_weather_telemetry_uses_defaults_offline_and_hud_online() {
        assert_eq!(resolve_live_weather_telemetry(None), (0, 180, 0, 0));
        let hud = opendst_net::PlayerHudSnapshot {
            server_tick: 1,
            player_entity_id: 2,
            player_x_q16: 0,
            player_z_q16: 0,
            health: 150.0,
            max_health: 150.0,
            hunger: 150.0,
            max_hunger: 150.0,
            sanity: 200.0,
            max_sanity: 200.0,
            day_count: 1,
            phase: 0,
            phase_progress_u16: 0,
            charlie_warning: false,
            in_light: true,
            alive: true,
            hands_item: 0,
            hands_uses: 0,
            body_item: 0,
            body_uses: 0,
            tech_tier: 0,
            charlie_hits: 0,
            craftable_mask: 0,
            prototyped_mask: 0,
            prompt_kind: 0,
            prompt_target_id: 0,
            slots: [(0, 0); 15],
            cookpot_slots: [0; 4],
            cookpot_progress_u8: 0,
            cookpot_result: 0,
            kills: 0,
            world_digest: [0; 16],
            season: 1,
            season_day: 7,
            ambient_temp_c_x10: -65,
            player_temp_c_x10: 215,
            wetness_u8: 128,
            rain_rate_u8: 200,
            current_tile_id: 2,
            head_item: 0,
            head_uses: 0,
            backpack_item_count: 0,
            chest_item_count: 0,
            farm_stage: 0,
            farm_growth_u8: 0,
            biomes_visited_mask: 1,
        };
        assert_eq!(resolve_live_weather_telemetry(Some(&hud)), (1, -65, 128, 200));
    }
}

fn main() {
    env_logger::init();
    let args = Args::parse();
    let has_fixed_screenshots = args.screenshot_start.is_some()
        || args.screenshot_mid.is_some()
        || args.screenshot_end.is_some();
    if args.fixed_camera_path && args.bench_frames.is_none_or(|frames| frames == 0) {
        eprintln!("[OpenDST] --fixed-camera-path requires --bench-frames greater than zero");
        std::process::exit(2);
    }
    if has_fixed_screenshots && (!args.fixed_camera_path || args.bench_frames.unwrap_or(0) == 0) {
        eprintln!("[OpenDST] --screenshot-start/mid/end require a non-empty fixed-path benchmark");
        std::process::exit(2);
    }

    let driver_count = usize::from(args.play_day1_e2e)
        + usize::from(args.play_day1_reconnect_check)
        + usize::from(args.play_v06_e2e)
        + usize::from(args.play_v06_reconnect_check)
        + usize::from(args.play_v07_e2e)
        + usize::from(args.play_v07_reconnect_check)
        + usize::from(args.play_v08_coop_p1)
        + usize::from(args.play_v08_coop_p2)
        + usize::from(args.play_v08_reconnect_check)
        + usize::from(args.play_v09_shard_e2e)
        + usize::from(args.play_v09_reconnect_check)
        + usize::from(args.play_v10_e2e)
        + usize::from(args.play_v10_reconnect_check)
        + usize::from(args.play_v20_e2e)
        + usize::from(args.play_v20_reconnect_check)
        + usize::from(args.play_v21_v23_e2e)
        + usize::from(args.play_v21_v23_reconnect_check)
        + usize::from(args.play_v30_e2e)
        + usize::from(args.play_v30_reconnect_check);
    if driver_count > 1 {
        eprintln!("[OpenDST] choose only one E2E driver mode");
        std::process::exit(2);
    }
    if driver_count == 1 && args.connect.is_none() {
        eprintln!("[OpenDST] E2E driver modes require --connect <ADDR>");
        std::process::exit(2);
    }
    if args.play_v30_e2e && args.lan_probe_addr.is_none() {
        eprintln!("[OpenDST] --play-v30-e2e requires --lan-probe-addr <ADDR>");
        std::process::exit(2);
    }
    if (args.play_day1_e2e
        || args.play_v06_e2e
        || args.play_v07_e2e
        || args.play_v08_coop_p1
        || args.play_v09_shard_e2e
        || args.play_v10_e2e
        || args.play_v20_e2e
        || args.play_v21_v23_e2e
        || args.play_v30_e2e)
        && args.screenshots_dir.is_none()
    {
        eprintln!("[OpenDST] E2E playthrough mode requires --screenshots-dir <PATH>");
        std::process::exit(2);
    }
    if args.play_day1_reconnect_check && args.screenshot_out.is_none() {
        eprintln!("[OpenDST] --play-day1-reconnect-check requires --screenshot-out <PATH>");
        std::process::exit(2);
    }
    if args.play_v06_reconnect_check && args.screenshots_dir.is_none() && args.screenshot_out.is_none() {
        eprintln!("[OpenDST] --play-v06-reconnect-check requires --screenshots-dir <PATH> or --screenshot-out <PATH>");
        std::process::exit(2);
    }
    if args.play_v07_reconnect_check && args.screenshots_dir.is_none() && args.screenshot_out.is_none() {
        eprintln!("[OpenDST] --play-v07-reconnect-check requires --screenshots-dir <PATH> or --screenshot-out <PATH>");
        std::process::exit(2);
    }
    if args.play_v08_reconnect_check && args.screenshots_dir.is_none() && args.screenshot_out.is_none() {
        eprintln!("[OpenDST] --play-v08-reconnect-check requires --screenshots-dir <PATH> or --screenshot-out <PATH>");
        std::process::exit(2);
    }
    if args.play_v09_reconnect_check && args.screenshots_dir.is_none() && args.screenshot_out.is_none() {
        eprintln!("[OpenDST] --play-v09-reconnect-check requires --screenshots-dir <PATH> or --screenshot-out <PATH>");
        std::process::exit(2);
    }
    if args.play_v10_reconnect_check && args.screenshots_dir.is_none() && args.screenshot_out.is_none() {
        eprintln!("[OpenDST] --play-v10-reconnect-check requires --screenshots-dir <PATH> or --screenshot-out <PATH>");
        std::process::exit(2);
    }
    if (args.play_v20_reconnect_check
        || args.play_v21_v23_reconnect_check
        || args.play_v30_reconnect_check)
        && args.screenshots_dir.is_none()
        && args.screenshot_out.is_none()
    {
        eprintln!("[OpenDST] v2.0/v2.1-v2.3/v3.0 reconnect check requires --screenshot-dir <PATH> or --screenshot-out <PATH>");
        std::process::exit(2);
    }
    if args.host_play && args.connect.is_some() {
        eprintln!("[OpenDST] --host-play and --connect are mutually exclusive");
        std::process::exit(2);
    }
    if args.host_play && driver_count > 0 {
        eprintln!("[OpenDST] --host-play is interactive and cannot be combined with an E2E driver");
        std::process::exit(2);
    }

    if args.play_day1_e2e {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_day1_e2e(address, args.screenshots_dir.as_deref().unwrap()) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] Day-1 E2E failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_day1_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_day1_reconnect_check(address, args.screenshot_out.as_deref().unwrap()) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] Day-1 reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v06_e2e {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_v06_e2e(address, args.screenshots_dir.as_deref().unwrap()) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] v0.6 E2E failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v06_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        let shot_path = args.screenshot_out.clone().unwrap_or_else(|| {
            args.screenshots_dir
                .as_ref()
                .expect("checked above")
                .join("06_reconnected_v06.png")
        });
        match opendst_client::network::run_v06_reconnect_check(address, &shot_path) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] v0.6 reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v07_e2e {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_v07_e2e(address, args.screenshots_dir.as_deref().unwrap()) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v0.7 E2E failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v07_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        let shot_path = args.screenshot_out.clone().unwrap_or_else(|| {
            args.screenshots_dir
                .as_ref()
                .expect("checked above")
                .join("06_reconnected_v07.png")
        });
        match opendst_client::network::run_v07_reconnect_check(address, &shot_path) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v0.7 reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v08_coop_p1 {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_v08_coop_p1(address, args.screenshots_dir.as_deref().unwrap()) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v0.8 co-op P1 failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v08_coop_p2 {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_v08_coop_p2(address) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v0.8 co-op P2 failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v08_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        let shot_path = args.screenshot_out.clone().unwrap_or_else(|| {
            args.screenshots_dir
                .as_ref()
                .expect("checked above")
                .join("06_reconnected_v08.png")
        });
        match opendst_client::network::run_v08_reconnect_check(address, &shot_path) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v0.8 reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v09_shard_e2e {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_v09_shard_e2e(address, args.screenshots_dir.as_deref().unwrap()) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v0.9 dual-shard E2E failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v09_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        let shot_path = args.screenshot_out.clone().unwrap_or_else(|| {
            args.screenshots_dir
                .as_ref()
                .expect("checked above")
                .join("06_reconnected_dual_shard.png")
        });
        match opendst_client::network::run_v09_reconnect_check(address, &shot_path) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v0.9 dual-shard reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v10_e2e {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_v10_e2e(address, args.screenshots_dir.as_deref().unwrap()) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v1.0 parity E2E failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v10_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        let shot_path = args.screenshot_out.clone().unwrap_or_else(|| {
            args.screenshots_dir
                .as_ref()
                .expect("checked above")
                .join("06_reconnected_v10.png")
        });
        match opendst_client::network::run_v10_reconnect_check(address, &shot_path) {
            Ok(report) => println!("{}", report),
            Err(error) => {
                eprintln!("[OpenDST] v1.0 reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v20_e2e {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_v20_e2e(address, args.screenshots_dir.as_deref().unwrap(), args.mute) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] v2.0 E2E failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v20_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        let shot_path = args.screenshot_out.clone().unwrap_or_else(|| {
            args.screenshots_dir
                .as_ref()
                .expect("checked above")
                .join("06_reconnected_v20.png")
        });
        match opendst_client::network::run_v20_reconnect_check(address, &shot_path, args.mute) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] v2.0 reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v21_v23_e2e {
        let address = args.connect.as_deref().unwrap_or_default();
        match opendst_client::network::run_v21_v23_e2e(address, args.screenshots_dir.as_deref().unwrap(), args.mute) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] v2.1-v2.3 E2E failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v21_v23_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        let shot_path = args.screenshot_out.clone().unwrap_or_else(|| {
            args.screenshots_dir
                .as_ref()
                .expect("checked above")
                .join("06_reconnected_phase2.png")
        });
        match opendst_client::network::run_v21_v23_reconnect_check(address, &shot_path, args.mute) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] v2.1-v2.3 reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v30_e2e {
        let address = args.connect.as_deref().unwrap_or_default();
        let lan_probe = args.lan_probe_addr.as_deref().unwrap_or_default();
        match opendst_client::network::run_v30_e2e(
            address,
            lan_probe,
            args.screenshots_dir.as_deref().unwrap(),
            args.mute,
        ) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] v3.0 E2E failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }
    if args.play_v30_reconnect_check {
        let address = args.connect.as_deref().unwrap_or_default();
        let shot_path = args.screenshot_out.clone().unwrap_or_else(|| {
            args.screenshots_dir
                .as_ref()
                .expect("checked above")
                .join("06_vorbis_audio_reconnected.png")
        });
        match opendst_client::network::run_v30_reconnect_check(
            address,
            &shot_path,
            args.mute,
            args.expected_digest.as_deref(),
        ) {
            Ok(report) => println!("{}", if args.json { serde_json::to_string_pretty(&report).unwrap_or_else(|_| report.to_string()) } else { report.to_string() }),
            Err(error) => {
                eprintln!("[OpenDST] v3.0 reconnect check failed: {error}");
                std::process::exit(6);
            }
        }
        return;
    }

    if args.verify_ui_e2e {
        let out_png = args
            .out_png
            .clone()
            .or_else(|| args.output.clone())
            .unwrap_or_else(|| PathBuf::from("v43_official_ui_e2e.png"));
        let out_json = args
            .out_json
            .clone()
            .or_else(|| args.json_out.clone())
            .unwrap_or_else(|| PathBuf::from("v43_official_ui_e2e.json"));
        let data_root = args.data_root.clone().or_else(|| args.dst_dir.clone());
        match opendst_client::ui_runtime::run_verify_ui_e2e(&out_png, &out_json, data_root.as_deref()) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
            }
            Err(e) => {
                eprintln!("[OpenDST] verify-ui-e2e failed: {e}");
                std::process::exit(9);
            }
        }
        return;
    }

    if args.verify_hybrid_240hz {
        let out_png = args
            .output
            .clone()
            .unwrap_or_else(|| PathBuf::from("v42_hybrid_240hz_6frame.png"));
        let json_out = args
            .json_out
            .clone()
            .unwrap_or_else(|| PathBuf::from("v42_hybrid_240hz_report.json"));
        let data_root = args.data_root.clone().or_else(|| args.dst_dir.clone());
        let cfg = opendst_client::hybrid_runner::VerifyHybridConfig::new(out_png, json_out, data_root);
        match opendst_client::hybrid_runner::run_verify_hybrid_240hz(&cfg) {
            Ok(report) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
            }
            Err(e) => {
                eprintln!("[OpenDST] verify-hybrid-240hz failed: {e}");
                std::process::exit(8);
            }
        }
        return;
    }

    if args.verify_240hz {
        if let Err(e) = run_verify_240hz(&args) {
            eprintln!("[OpenDST] verify-240hz failed: {e}");
            std::process::exit(7);
        }
        return;
    }

    let legacy_render = args.screenshot.is_some() || args.bench_frames.is_some();
    let networked_window = !legacy_render && !args.hybrid_live && (args.host_play || args.connect.is_some());
    let mut host_server = None;
    let mut network = None;
    let mut v07_minimap = None;
    let hybrid_sim = None;
    let mut hybrid_pending = None;
    let mut hybrid_boot_started = None;
    let mut hybrid_consumer = None;
    let hybrid_fev_router = None;
    let mut hybrid_vfs: Option<Arc<VirtualFs>> = None;
    let (scene, mode) = if args.hybrid_live {
        let root_opt = args.data_root.as_ref().or(args.dst_dir.as_ref());
        let install = match root_opt {
            Some(root) => DstInstallation::from_root(root),
            None => DstInstallation::discover(),
        }
        .unwrap_or_else(|e| {
            eprintln!("[OpenDST] hybrid-live failed to locate Steam DST: {e}");
            std::process::exit(2);
        });
        let vfs = Arc::new(VirtualFs::open(install).unwrap_or_else(|e| {
            eprintln!("[OpenDST] hybrid-live failed to open VFS: {e}");
            std::process::exit(2);
        }));
        let source = if let Some(ref query) = args.cluster {
            let cluster_dir = resolve_cluster_dir(query).unwrap_or_else(|e| {
                eprintln!("[OpenDST] hybrid-live cluster resolution failed: {e}");
                std::process::exit(2);
            });
            opendst_client::hybrid_runner::HybridBootSource::SteamCluster {
                cluster_dir,
                shard: args.shard.clone(),
            }
        } else {
            opendst_client::hybrid_runner::HybridBootSource::WorldGen {
                seed: opendst_client::hybrid_runner::DEFAULT_HYBRID_SEED,
            }
        };
        let (producer, consumer) = RenderSnapshotChannel::split();
        let pending = opendst_client::hybrid_runner::HybridSimPending::spawn_async(
            Arc::clone(&vfs),
            source,
            producer,
        )
        .unwrap_or_else(|e| {
            eprintln!("[OpenDST] hybrid-live OfficialSimHost spawn failed: {e}");
            std::process::exit(8);
        });
        // Instant zero-IO placeholder scene so the Vulkan window opens in <1s while sim boots.
        let loading_scene =
            WorldScene::build_day1_ground_scene(Some(Path::new("__opendst_loading__")));
        hybrid_vfs = Some(vfs);
        hybrid_pending = Some(pending);
        hybrid_boot_started = Some(Instant::now());
        hybrid_consumer = Some(consumer);
        (loading_scene, CameraMode::Base)
    } else if networked_window {
        let address = if args.host_play {
            let (address, server) = spawn_host_server(1337).unwrap_or_else(|error| {
                eprintln!("[OpenDST] host-play server failed: {error}");
                std::process::exit(3);
            });
            host_server = Some(server);
            address.to_string()
        } else {
            args.connect.clone().unwrap_or_default()
        };
        let client = NetworkClient::connect(&address, "opendst-client", Duration::from_secs(20)).unwrap_or_else(|error| {
            eprintln!("[OpenDST] UDP connect failed: {error}");
            std::process::exit(3);
        });
        let scene = if let Some(cave) = &client.last_cave {
            if cave.shard_kind == 1 {
                WorldScene::build_v09_caves_scene(args.dst_dir.as_deref())
            } else {
                WorldScene::build_v09_master_scene(args.dst_dir.as_deref())
            }
        } else if client.last_raid.is_some() {
            WorldScene::build_v08_raid_scene(args.dst_dir.as_deref())
        } else if let Some(welcome) = client.welcome.as_ref().filter(|w| w.world_w == 128 && w.world_h == 128) {
            let (mut v07_scene, server_map, (sx, sz)) = WorldScene::build_v07_world_scene(
                welcome.world_seed,
                welcome.world_w,
                welcome.world_h,
                args.dst_dir.as_deref(),
            );
            if client.last_v10.is_some() {
                v07_scene.world_label = format!("V10_PARITY_{}", welcome.world_seed);
            }
            let mut fog = MinimapFogOfWar::for_map(&server_map);
            fog.reveal_world_radius(&server_map, sx, sz, 28.0);
            v07_minimap = Some((server_map, fog));
            v07_scene
        } else {
            WorldScene::build_day1_ground_scene(args.dst_dir.as_deref())
        };
        network = Some(client);
        (scene, CameraMode::Base)
    } else {
        let install = match args.dst_dir {
            Some(ref root) => DstInstallation::from_root(root),
            None => DstInstallation::discover(),
        }
        .unwrap_or_else(|e| {
            eprintln!("[OpenDST] 无法定位本地正版饥荒联机版目录: {e}");
            eprintln!("请确保已安装 Steam DST，或通过 --dst-dir 指定资源目录。 ");
            std::process::exit(2);
        });
        let vfs = Arc::new(VirtualFs::open(install).unwrap_or_else(|e| {
            eprintln!("[OpenDST] 打开只读 VFS 失败: {e}");
            std::process::exit(2);
        }));
        load_scene(vfs, &args).unwrap_or_else(|e| {
            eprintln!("[OpenDST] 场景加载失败: {e}");
            std::process::exit(3);
        })
    };
    let camera = init_camera(&scene, mode);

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
    let optional_vfs: Option<Arc<VirtualFs>> = if let Some(ref h_vfs) = hybrid_vfs {
        Some(Arc::clone(h_vfs))
    } else {
        args.data_root
            .as_ref()
            .or(args.dst_dir.as_ref())
            .and_then(|p| DstInstallation::from_root(p).ok())
            .or_else(|| {
                if args.data_root.is_none() && args.dst_dir.is_none() {
                    DstInstallation::discover().ok()
                } else {
                    None
                }
            })
            .and_then(|inst| VirtualFs::open(inst).ok())
            .map(Arc::new)
    };
    let icons = if args.hybrid_live {
        IconAtlasCatalog::procedural_fallback()
    } else {
        optional_vfs
            .as_deref()
            .map(IconAtlasCatalog::load)
            .unwrap_or_else(IconAtlasCatalog::procedural_fallback)
    };
    let colour_cubes = ColourCubeManager::new(optional_vfs.as_deref());
    let mut audio = AudioEngine::new(args.mute);
    if let Some(ref fs) = optional_vfs {
        audio.mount_vfs(fs);
    }
    audio.set_ambient(AmbientBed::DayBreeze, 0.45);
    let mut ui = UiState::default();
    ui.muted = args.mute;
    ui.minimap_open = true;
    ui.screen = if args.menu {
        ClientScreen::MainMenu
    } else if networked_window {
        ClientScreen::InGame
    } else {
        ClientScreen::MainMenu
    };
    let ui_screen_is_legacy_menu = !args.hybrid_live && args.menu;
    let use_v20_ui = networked_window || ui_screen_is_legacy_menu;
    let mut scene = scene;
    if use_v20_ui {
        scene.enable_skeleton_rendering();
    }
    let last_ui_layout = build_ui_layout(&ui, args.width, args.height, Some(&icons));
    let hybrid_ui = None;
    let mut app = InteractiveApp {
        scene,
        camera,
        mode,
        time_of_day: args.time.into(),
        unlocked_fps: !args.vsync,
        width: args.width,
        height: args.height,
        paused: false,
        sim_clock: PresentationClock::default(),
        last_frame: Instant::now(),
        frame_times_ms: VecDeque::with_capacity(256),
        last_draw_calls: 0,
        last_triangles: 0,
        keys_held: [false; 4],
        network,
        v07_minimap,
        show_minimap: true,
        last_move_sent: Instant::now() - Duration::from_millis(33),
        ui,
        last_ui_layout,
        icons,
        colour_cubes,
        weather_fx: WeatherFxSystem::new(1337),
        mouse_ctrl: MouseInputController::new(),
        audio,
        last_v10_audio_emitted: 0,
        hybrid_sim,
        hybrid_pending,
        hybrid_vfs,
        hybrid_boot_started,
        hybrid_consumer,
        hybrid_fev_router,
        hybrid_ui,
        hybrid_last_draw_list: None,
        hybrid_ui_gen: 0,
        hybrid_ui_cached_vp: (0, 0),
        hybrid_cached_batch: None,
        hybrid_cached_active_atlases: std::collections::HashSet::new(),
        hybrid_cached_active_anims: std::collections::HashSet::new(),
        hybrid_pending_evict_atlases: std::collections::BTreeSet::new(),
        hybrid_pending_evict_anims: std::collections::BTreeSet::new(),
        hybrid_ime_enabled: false,
        hybrid_last_tick_at: Instant::now(),
        last_title_update: Instant::now() - Duration::from_secs(1),
        last_mem_diag: Instant::now(),
        lan_browser: None,
        last_lan_poll: Instant::now() - Duration::from_secs(1),
        use_v20_ui,
        _host_server: host_server,
        window: None,
        renderer: None,
    };
    event_loop
        .run_app(&mut app)
        .expect("run OpenDST interactive client");
}
