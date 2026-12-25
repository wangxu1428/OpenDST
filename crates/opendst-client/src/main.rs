use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use clap::{Parser, ValueEnum};
use opendst_client::camera::DstCamera;
use opendst_client::renderer::WgpuRenderer;
use opendst_client::scene::WorldScene;
use opendst_client::types::{CameraMode, HudStats, TimeOfDay};
use opendst_formats::save::parse_dst_save_bytes;
use opendst_vfs::{discover_local_saves, DstInstallation, SaveClusterInfo, VirtualFs};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

const WINDOW_TITLE: &str = "OpenDST v0.3 Client (Vulkan Real-Asset Engine)";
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
    about = "OpenDST v0.3 Client — Vulkan Real-Asset Engine & Steam DST Save Viewer"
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

    let pkt0 = scene.build_frame_packet(&camera, aspect, time_of_day, DEFAULT_ANIM_TIME_SEC, mode);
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
        let pkt = scene.build_frame_packet(
            &camera,
            aspect,
            time_of_day,
            DEFAULT_ANIM_TIME_SEC + (i as f32) * (1.0 / 60.0),
            mode,
        );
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
                        KeyCode::Space if pressed => self.paused = !self.paused,
                        KeyCode::KeyM if pressed => {
                            self.mode = match self.mode {
                                CameraMode::Base => CameraMode::Overview,
                                CameraMode::Overview => CameraMode::Base,
                                CameraMode::Showcase => CameraMode::Base,
                            };
                            self.camera
                                .set_mode(self.mode, self.scene.default_focus, self.scene.world_span);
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

                let pan_speed = self.camera.distance * 0.85 * dt;
                let fwd = (self.keys_held[0] as i32 - self.keys_held[1] as i32) as f32 * pan_speed;
                let right = (self.keys_held[3] as i32 - self.keys_held[2] as i32) as f32 * pan_speed;
                if fwd != 0.0 || right != 0.0 {
                    self.camera.pan_screen(right, fwd);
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
                        self.anim_time,
                        self.mode,
                    );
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

    let install = match args.dst_dir {
        Some(ref root) => DstInstallation::from_root(root),
        None => DstInstallation::discover(),
    }
    .unwrap_or_else(|e| {
        eprintln!("[OpenDST] 无法定位本地正版饥荒联机版目录: {e}");
        eprintln!(
            "请确保已安装正版 Don't Starve Together，或通过 --dst-dir / OPENDST_DST_ROOT 指定路径。"
        );
        std::process::exit(2);
    });

    let vfs = Arc::new(VirtualFs::open(install).unwrap_or_else(|e| {
        eprintln!("[OpenDST] 打开只读 VFS 失败: {e}");
        std::process::exit(2);
    }));

    let (scene, mode) = load_scene(vfs, &args).unwrap_or_else(|e| {
        eprintln!("[OpenDST] 场景加载失败: {e}");
        std::process::exit(3);
    });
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
        anim_time: DEFAULT_ANIM_TIME_SEC,
        last_frame: Instant::now(),
        frame_times_ms: VecDeque::with_capacity(256),
        last_draw_calls: 0,
        last_triangles: 0,
        keys_held: [false; 4],
        window: None,
        renderer: None,
    };
    event_loop
        .run_app(&mut app)
        .expect("run OpenDST interactive client");
}
