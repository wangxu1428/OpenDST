// OpenDST M1 — wgpu v24 Unified 2.5D Terrain, Dynamic Shadow, Cutout Skeleton & HUD Shaders

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    camera_right: vec4<f32>,
    ambient_color: vec4<f32>, // rgb = ambient tint, w = time_sec
    sun_dir_shadow: vec4<f32>, // xyz = sun dir, w = shadow alpha
    light_count_pad: vec4<u32>, // x = active point light count (<= 16)
};

struct PointLightGpu {
    pos_radius: vec4<f32>,      // xyz = world pos, w = radius
    color_intensity: vec4<f32>, // rgb = color, w = intensity
};

struct PointLightArray {
    lights: array<PointLightGpu, 16>,
};

@group(0) @binding(0) var<uniform> cam: CameraUniform;
@group(0) @binding(1) var<uniform> point_lights: PointLightArray;

fn compute_point_lighting(world_pos: vec3<f32>) -> vec3<f32> {
    var accum = vec3<f32>(0.0, 0.0, 0.0);
    let count = min(cam.light_count_pad.x, 16u);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let lp = point_lights.lights[i].pos_radius;
        let lc = point_lights.lights[i].color_intensity;
        let radius = max(lp.w, 0.001);
        let d = length(world_pos.xz - lp.xz);
        if (d < radius) {
            let t = 1.0 - smoothstep(0.0, radius, d);
            accum = accum + lc.rgb * (lc.w * t * t);
        }
    }
    return accum;
}

// ============================================================================
// 1. Terrain Pipeline (4-layer real Klei ground noise Texture2DArray + Ocean)
// ============================================================================
@group(1) @binding(0) var ground_tex_array: texture_2d_array<f32>;
@group(1) @binding(1) var ground_sampler: sampler;

struct TerrainVsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) tex_layer: u32,
};

struct TerrainVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) @interpolate(flat) tex_layer: u32,
};

@vertex
fn vs_terrain(in: TerrainVsIn) -> TerrainVsOut {
    var out: TerrainVsOut;
    out.clip_pos = cam.view_proj * vec4<f32>(in.pos, 1.0);
    out.world_pos = in.pos;
    out.uv = in.uv;
    out.color = in.color;
    out.tex_layer = in.tex_layer;
    return out;
}

@fragment
fn fs_terrain(in: TerrainVsOut) -> @location(0) vec4<f32> {
    let time = cam.ambient_color.w;
    let is_land = in.color.a > 0.5;
    let layer = min(in.tex_layer, 3u);
    var sample_uv = in.uv;
    if (!is_land) {
        sample_uv = sample_uv + vec2<f32>(time * 0.015, sin(in.world_pos.x * 0.08 + time * 1.1) * 0.02);
    }
    let tex = textureSample(ground_tex_array, ground_sampler, sample_uv, i32(layer));
    let luma = dot(tex.rgb, vec3<f32>(0.299, 0.587, 0.114));

    var base_rgb: vec3<f32>;
    if (is_land) {
        // Blend genuine Klei hand-drawn noise texture grain with biome tint
        let grain = mix(0.76, 1.18, luma);
        base_rgb = in.color.rgb * grain;
    } else {
        // Stylized DST ocean waves
        let wave1 = sin(in.world_pos.x * 0.28 + in.world_pos.z * 0.14 + time * 1.6);
        let wave2 = cos(in.world_pos.z * 0.32 - in.world_pos.x * 0.12 + time * 1.1);
        let crest = smoothstep(0.65, 0.96, (wave1 + wave2) * 0.5);
        let water_grain = mix(0.84, 1.12, luma);
        base_rgb = in.color.rgb * water_grain + vec3<f32>(0.10, 0.18, 0.22) * crest;
    }

    let pt_light = compute_point_lighting(in.world_pos);
    let lit = base_rgb * (cam.ambient_color.rgb + pt_light * 1.15);

    // Subtle distance atmospheric haze
    let cam_dist = length(in.world_pos - cam.camera_pos.xyz);
    let fog = smoothstep(140.0, 340.0, cam_dist) * 0.42;
    let fog_color = cam.ambient_color.rgb * vec3<f32>(0.18, 0.28, 0.34);
    let final_rgb = mix(lit, fog_color, fog);
    return vec4<f32>(clamp(final_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// ============================================================================
// 2. Dynamic Directional Ground Shadow Pipeline
// ============================================================================
struct SpriteVsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct ShadowVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_shadow(in: SpriteVsIn) -> ShadowVsOut {
    var out: ShadowVsOut;
    out.clip_pos = cam.view_proj * vec4<f32>(in.pos, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_shadow(in: ShadowVsOut) -> @location(0) vec4<f32> {
    return in.color;
}

// ============================================================================
// 3. 2.5D Cutout Skeletal Animation Sprite Pipeline
// ============================================================================
@group(1) @binding(0) var sprite_tex: texture_2d<f32>;
@group(1) @binding(1) var sprite_sampler: sampler;

struct SpriteVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

@vertex
fn vs_sprite(in: SpriteVsIn) -> SpriteVsOut {
    var out: SpriteVsOut;
    out.clip_pos = cam.view_proj * vec4<f32>(in.pos, 1.0);
    out.world_pos = in.pos;
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_sprite(in: SpriteVsOut) -> @location(0) vec4<f32> {
    let tex = textureSample(sprite_tex, sprite_sampler, in.uv);
    let alpha = tex.a * in.color.a;
    if (alpha < 0.08) {
        discard;
    }
    let pt_light = compute_point_lighting(in.world_pos);
    // Keep hand-drawn sprites crisp and readable even at dusk/night near firelight
    let ambient = max(cam.ambient_color.rgb, vec3<f32>(0.26, 0.30, 0.42));
    let lit = tex.rgb * in.color.rgb * (ambient + pt_light * 1.25);
    return vec4<f32>(clamp(lit, vec3<f32>(0.0), vec3<f32>(1.2)), alpha);
}

// ============================================================================
// 4. Screen-Space Zero-Dependency Bitmap HUD Overlay Pipeline
// ============================================================================
struct HudVsIn {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct HudVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_hud(in: HudVsIn) -> HudVsOut {
    var out: HudVsOut;
    out.clip_pos = vec4<f32>(in.pos, 0.0, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_hud(in: HudVsOut) -> @location(0) vec4<f32> {
    return in.color;
}
