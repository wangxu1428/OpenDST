use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use clap::{Parser, ValueEnum};
use opendst_client::camera::{fixed_camera_path, DstCamera};
use opendst_client::minimap::MinimapFogOfWar;
use opendst_client::network::{
    build_v07_minimap_overlay, build_v10_minimap_overlay, gameplay_hud, gameplay_hud_v07,
    gameplay_hud_v08, gameplay_hud_v09, gameplay_hud_v10, phase_time, spawn_host_server,
    NetworkClient,
};
use opendst_client::renderer::WgpuRenderer;
use opendst_client::scene::WorldScene;
use opendst_client::timing::{percentile_summary, PresentationClock, WORLD_SIM_HZ};
use opendst_client::types::{CameraMode, HudStats, TimeOfDay};
use opendst_formats::save::parse_dst_save_bytes;
use opendst_vfs::{discover_local_saves, DstInstallation, SaveClusterInfo, VirtualFs};
use opendst_world::ServerMap;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

const WINDOW_TITLE: &str = "OpenDST v0.6 Playable Vulkan Client";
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
    /// 指定要加载的本机 DST 存档集群名或目录名（例如 Cluster_1）
    #[arg(long)]
    cluster: Option<String>,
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
    /// Output directory for E2E PNG captures
    #[arg(long)]
    screenshots_dir: Option<PathBuf>,
    /// Output PNG path for the reconnect check
    #[arg(long)]
    screenshot_out: Option<PathBuf>,
}

fn cluster_label(cluster: &SaveClusterInfo) -> String {
    cluster
        .cluster_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&cluster.name)
        .to_uppercase()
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
    _host_server: Option<JoinHandle<()>>,
    window: Option<Arc<Window>>,
    renderer: Option<WgpuRenderer>,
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
        eprintln!("[OpenDST] Vulkan GPU 就绪: {}", renderer.adapter_name());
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
                            if self.v07_minimap.is_some() {
                                self.show_minimap = !self.show_minimap;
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
                        KeyCode::Escape if pressed => event_loop.exit(),
                        _ => {}
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let wall_dt = now.duration_since(self.last_frame).as_secs_f64();
                let dt = (wall_dt as f32).clamp(0.0001, 0.1);
                self.last_frame = now;
                if !self.paused {
                    self.sim_clock.advance_wall_time(wall_dt);
                }

                if let Some(network) = &mut self.network {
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
                        let right = self.camera.camera_right();
                        let heading = self.camera.heading_deg.to_radians();
                        let fwd_x = -heading.sin();
                        let fwd_z = -heading.cos();
                        let wx = right.x * screen_right + fwd_x * screen_forward;
                        let wz = right.z * screen_right + fwd_z * screen_forward;
                        let len = (wx * wx + wz * wz).sqrt().max(1.0);
                        if let Err(error) = network.send_command(opendst_net::NetCommandKind::MoveIntent { x: wx / len, z: wz / len }) {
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
                        if let Some((map, fog)) = &mut self.v07_minimap {
                            fog.reveal_world_radius(map, px, pz, 28.0);
                        }
                        if let Some(v10) = &network.last_v10 {
                            self.scene.set_active_character(v10.character_id, v10.wolfgang_form);
                        }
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
                    let pkt = self.scene.build_frame_packet(
                        &self.camera,
                        aspect,
                        self.time_of_day,
                        DEFAULT_ANIM_TIME_SEC + self.sim_clock.presentation_time_seconds() as f32,
                        self.mode,
                    );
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
                    if let Ok((dc, tris)) = r.render_to_surface(&pkt, &hud) {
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
        + usize::from(args.play_v10_reconnect_check);
    if driver_count > 1 {
        eprintln!("[OpenDST] choose only one E2E driver mode");
        std::process::exit(2);
    }
    if driver_count == 1 && args.connect.is_none() {
        eprintln!("[OpenDST] E2E driver modes require --connect <ADDR>");
        std::process::exit(2);
    }
    if (args.play_day1_e2e
        || args.play_v06_e2e
        || args.play_v07_e2e
        || args.play_v08_coop_p1
        || args.play_v09_shard_e2e
        || args.play_v10_e2e)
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

    let legacy_render = args.screenshot.is_some() || args.bench_frames.is_some();
    let networked_window = !legacy_render && (args.host_play || args.connect.is_some());
    let mut host_server = None;
    let mut network = None;
    let mut v07_minimap = None;
    let (scene, mode) = if networked_window {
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
        _host_server: host_server,
        window: None,
        renderer: None,
    };
    event_loop
        .run_app(&mut app)
        .expect("run OpenDST interactive client");
}
