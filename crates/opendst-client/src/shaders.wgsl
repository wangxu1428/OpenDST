// SPDX-License-Identifier: LicenseRef-Freeware-Non-Commercial
// OpenDST v4.0 — wgpu v24 Unified 2.5D Terrain, Dynamic Night Lighting, Colour-Cube LUT, Shadow, Skeleton & HUD Shaders

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    camera_right: vec4<f32>,
    ambient_color: vec4<f32>, // rgb = ambient tint, w = time_sec
    sun_dir_shadow: vec4<f32>, // xyz = sun dir, w = shadow alpha
    // x = active point light count (<= 16), y = colour_cube strength (0..1000),
    // z = night/cave darkness veil strength (0..1000), w = firelight halo strength (0..1000)
    light_count_pad: vec4<u32>,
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
@group(0) @binding(2) var colour_cube_tex: texture_2d<f32>;
@group(0) @binding(3) var colour_cube_sampler: sampler;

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

fn compute_point_light_mask(world_pos: vec3<f32>) -> f32 {
    var coverage = 0.0;
    let count = min(cam.light_count_pad.x, 16u);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let lp = point_lights.lights[i].pos_radius;
        let lc = point_lights.lights[i].color_intensity;
        let radius = max(lp.w, 0.001);
        let d = length(world_pos.xz - lp.xz);
        if (d < radius) {
            let t = 1.0 - smoothstep(0.0, radius, d);
            let contrib = clamp(lc.w * t * t * 1.15, 0.0, 1.0);
            coverage = max(coverage, contrib);
        }
    }
    return clamp(coverage, 0.0, 1.0);
}

fn compute_fire_halo(world_pos: vec3<f32>) -> vec3<f32> {
    var halo = vec3<f32>(0.0, 0.0, 0.0);
    let halo_strength = clamp(f32(cam.light_count_pad.w) * 0.001, 0.0, 1.0);
    if (halo_strength <= 0.001) {
        return halo;
    }
    let count = min(cam.light_count_pad.x, 16u);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let lp = point_lights.lights[i].pos_radius;
        let lc = point_lights.lights[i].color_intensity;
        let radius = max(lp.w, 0.001);
        let d = length(world_pos.xz - lp.xz);
        if (d < radius * 1.15) {
            let core = exp(-(d * d) / max(radius * radius * 0.24, 0.35));
            let rim = 1.0 - smoothstep(0.0, radius * 1.15, d);
            halo = halo + lc.rgb * (lc.w * (core * 0.14 + rim * rim * 0.08));
        }
    }
    return halo * halo_strength;
}

// Official Steam DST 1024x32 colour-cube strip sampling (matches colour_cube::COLOUR_CUBE_WGSL_FN)
fn apply_colour_cube(rgb: vec3<f32>, lut_tex: texture_2d<f32>, lut_samp: sampler) -> vec3<f32> {
    let c = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let scale = 31.0 / 32.0;
    let offset = 0.5 / 32.0;
    let b_coord = c.b * 31.0;
    let b0 = floor(b_coord);
    let b1 = min(b0 + 1.0, 31.0);
    let bf = b_coord - b0;
    let u_in_slice = (c.r * scale + offset) / 32.0;
    let v = c.g * scale + offset;
    let s0 = textureSample(lut_tex, lut_samp, vec2<f32>(b0 / 32.0 + u_in_slice, v)).rgb;
    let s1 = textureSample(lut_tex, lut_samp, vec2<f32>(b1 / 32.0 + u_in_slice, v)).rgb;
    return mix(s0, s1, bf);
}

fn grade_with_colour_cube(rgb: vec3<f32>) -> vec3<f32> {
    let strength = clamp(f32(cam.light_count_pad.y) * 0.001, 0.0, 1.0);
    if (strength <= 0.001) {
        return rgb;
    }
    let graded = apply_colour_cube(rgb, colour_cube_tex, colour_cube_sampler);
    return mix(rgb, graded, strength);
}

// Organic turf variation helpers (matches terrain_blend::TERRAIN_BLEND_WGSL)
fn terrain_hash21(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn terrain_value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = terrain_hash21(i + vec2<f32>(0.0, 0.0));
    let b = terrain_hash21(i + vec2<f32>(1.0, 0.0));
    let c = terrain_hash21(i + vec2<f32>(0.0, 1.0));
    let d = terrain_hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn terrain_organic_tint(base_rgb: vec3<f32>, world_xz: vec2<f32>) -> vec3<f32> {
    let macro_n = terrain_value_noise(world_xz * 0.14);
    let micro_n = terrain_value_noise(world_xz * 0.72);
    let var_mul = mix(0.90, 1.10, macro_n * 0.65 + micro_n * 0.35);
    return base_rgb * var_mul;
}

// ============================================================================
// 1. Terrain Pipeline (4-layer real Klei ground noise Texture2DArray + Blend + Ocean)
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
        // Blend genuine Klei hand-drawn noise texture grain + organic world-space variation
        let grain = mix(0.76, 1.18, luma);
        base_rgb = terrain_organic_tint(in.color.rgb * grain, in.world_pos.xz);
    } else {
        // Stylized DST ocean waves + shoreline foam highlight for feathered skirt quads
        let wave1 = sin(in.world_pos.x * 0.28 + in.world_pos.z * 0.14 + time * 1.6);
        let wave2 = cos(in.world_pos.z * 0.32 - in.world_pos.x * 0.12 + time * 1.1);
        let crest = smoothstep(0.65, 0.96, (wave1 + wave2) * 0.5);
        let water_grain = mix(0.84, 1.12, luma);
        base_rgb = in.color.rgb * water_grain + vec3<f32>(0.10, 0.18, 0.22) * crest;
    }

    let pt_light = compute_point_lighting(in.world_pos);
    let darkness_veil = clamp(f32(cam.light_count_pad.z) * 0.001, 0.0, 1.0);
    let cam_dist = length(in.world_pos - cam.camera_pos.xyz);

    var lit: vec3<f32>;
    if (darkness_veil > 0.001) {
        let light_mask = compute_point_light_mask(in.world_pos);
        let fire_halo = compute_fire_halo(in.world_pos);
        let unlit_tint = base_rgb * cam.ambient_color.rgb;
        // Preserve hand-drawn Klei ground grain inside warm amber firelight without clipping to white-yellow
        let raw_warm = base_rgb * (cam.ambient_color.rgb + pt_light * 0.92) + fire_halo * 0.22;
        let warm_lit = raw_warm / (vec3<f32>(1.0) + max(raw_warm - vec3<f32>(0.65), vec3<f32>(0.0)) * 0.65);
        let pooled = mix(unlit_tint, warm_lit, light_mask);
        // Carve crisp golden circles out of cool indigo pitch-dark DST night / Charlie veil
        let night_shadow = vec3<f32>(0.016, 0.022, 0.044);
        let edge_vignette = smoothstep(18.0, 62.0, cam_dist) * 0.32;
        let veil_alpha = clamp((darkness_veil + edge_vignette) * (1.0 - smoothstep(0.05, 0.56, light_mask)), 0.0, 0.92);
        lit = mix(pooled, night_shadow, veil_alpha);
    } else {
        lit = base_rgb * (cam.ambient_color.rgb + pt_light * 1.15);
    }

    // Subtle distance atmospheric haze
    let fog = smoothstep(140.0, 340.0, cam_dist) * 0.42;
    let fog_color = cam.ambient_color.rgb * vec3<f32>(0.18, 0.28, 0.34);
    let final_rgb = grade_with_colour_cube(mix(lit, fog_color, fog));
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
// 3. 2.5D Cutout Skeletal Animation Sprite & Weather Particle Pipeline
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
    let darkness_veil = clamp(f32(cam.light_count_pad.z) * 0.001, 0.0, 1.0);
    var lit: vec3<f32>;
    if (darkness_veil > 0.001) {
        let light_mask = compute_point_light_mask(in.world_pos);
        let fire_halo = compute_fire_halo(in.world_pos);
        let dark_ambient = mix(vec3<f32>(0.14, 0.17, 0.26), cam.ambient_color.rgb, 0.65);
        let unlit_sprite = tex.rgb * in.color.rgb * dark_ambient * (1.0 - darkness_veil * 0.62);
        let raw_sprite = tex.rgb * in.color.rgb * (max(cam.ambient_color.rgb, vec3<f32>(0.20, 0.22, 0.30)) + pt_light * 0.95) + fire_halo * 0.10;
        let lit_sprite = raw_sprite / (vec3<f32>(1.0) + max(raw_sprite - vec3<f32>(0.85), vec3<f32>(0.0)) * 0.55);
        lit = mix(unlit_sprite, lit_sprite, light_mask);
    } else {
        // Keep hand-drawn sprites crisp and readable even at dusk/night near firelight
        let ambient = max(cam.ambient_color.rgb, vec3<f32>(0.26, 0.30, 0.42));
        lit = tex.rgb * in.color.rgb * (ambient + pt_light * 1.25);
    }
    let graded = grade_with_colour_cube(clamp(lit, vec3<f32>(0.0), vec3<f32>(1.2)));
    return vec4<f32>(clamp(graded, vec3<f32>(0.0), vec3<f32>(1.2)), alpha);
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
