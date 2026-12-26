//! Deterministic GPU billboard particle simulation for DST weather effects
//! (rain streaks + splashes, drifting snow, summer heat embers, campfire sparks)
//! and gameplay action impact bursts (chop wood chips, mine rock sparks, combat hit flash).
//!
//! Zero heap allocations occur inside [`WeatherFxSystem::step_and_emit`] when the
//! caller supplies a pre-reserved `Vec<SpriteVertex>`.

use crate::types::{PointLightGpu, SpriteVertex};

/// Hard upper bound on simultaneously active particles.
pub const MAX_PARTICLES: usize = 1024;

/// Number of vertices emitted per active particle quad (2 triangles).
pub const VERTS_PER_PARTICLE: usize = 6;

/// Visual particle category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParticleKind {
    Rain,
    RainSplash,
    Snow,
    Ember,
    WoodChip,
    RockSpark,
    HitFlash,
}

/// One-shot impact burst category spawned from gameplay actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BurstKind {
    ChopWood,
    MineRock,
    CombatHit,
}

/// Per-frame atmospheric parameters driving particle emission and motion.
#[derive(Debug, Clone, Copy)]
pub struct WeatherEnv {
    pub season: u8,
    pub rain_intensity: f32,
    pub wetness: f32,
    pub temperature_c: f32,
    pub is_cave: bool,
    pub focus_x: f32,
    pub focus_z: f32,
    pub wind_x: f32,
    pub wind_z: f32,
}

impl Default for WeatherEnv {
    fn default() -> Self {
        Self {
            season: 0,
            rain_intensity: 0.0,
            wetness: 0.0,
            temperature_c: 20.0,
            is_cave: false,
            focus_x: 0.0,
            focus_z: 0.0,
            wind_x: 0.8,
            wind_z: 0.25,
        }
    }
}

impl WeatherEnv {
    /// Builds a [`WeatherEnv`] from replicated `V07HudState` telemetry values.
    pub fn from_hud(
        season: u8,
        ambient_temp_c_x10: i16,
        wetness_u8: u8,
        rain_rate_u8: u8,
        is_cave: bool,
        focus_x: f32,
        focus_z: f32,
    ) -> Self {
        let rain_intensity = (rain_rate_u8 as f32 / 255.0).clamp(0.0, 1.0);
        let wetness = (wetness_u8 as f32 / 255.0).clamp(0.0, 1.0);
        Self {
            season,
            rain_intensity,
            wetness,
            temperature_c: ambient_temp_c_x10 as f32 * 0.1,
            is_cave,
            focus_x: sanitize(focus_x, 0.0),
            focus_z: sanitize(focus_z, 0.0),
            wind_x: 0.8 + rain_intensity * 1.4,
            wind_z: 0.25,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Particle {
    active: bool,
    kind: ParticleKind,
    pos: [f32; 3],
    vel: [f32; 3],
    age: f32,
    life: f32,
    size_w: f32,
    size_h: f32,
    phase: f32,
    color: [f32; 4],
}

impl Default for Particle {
    fn default() -> Self {
        Self {
            active: false,
            kind: ParticleKind::Rain,
            pos: [0.0; 3],
            vel: [0.0; 3],
            age: 0.0,
            life: 1.0,
            size_w: 0.1,
            size_h: 0.1,
            phase: 0.0,
            color: [1.0; 4],
        }
    }
}

/// Pure deterministic PRNG (xorshift64) with zero global state.
#[derive(Debug, Clone, Copy)]
struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed })
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) * (1.0 / ((1u64 << 24) as f32))
    }

    #[inline]
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

#[inline]
fn sanitize(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

/// Bounded, deterministic weather and impact billboard particle system.
pub struct WeatherFxSystem {
    particles: Box<[Particle; MAX_PARTICLES]>,
    rng: XorShift64,
    active_count: usize,
    spawn_cursor: usize,
    time_sec: f32,
    rain_accum: f32,
    snow_accum: f32,
    ember_accum: f32,
    heat_accum: f32,
}

impl WeatherFxSystem {
    /// Creates a new particle system seeded deterministically.
    pub fn new(seed: u64) -> Self {
        Self {
            particles: Box::new([Particle::default(); MAX_PARTICLES]),
            rng: XorShift64::new(seed),
            active_count: 0,
            spawn_cursor: 0,
            time_sec: 0.0,
            rain_accum: 0.0,
            snow_accum: 0.0,
            ember_accum: 0.0,
            heat_accum: 0.0,
        }
    }

    /// Clears all active particles and resets the PRNG and accumulators.
    pub fn reset(&mut self, seed: u64) {
        for p in self.particles.iter_mut() {
            p.active = false;
        }
        self.rng = XorShift64::new(seed);
        self.active_count = 0;
        self.spawn_cursor = 0;
        self.time_sec = 0.0;
        self.rain_accum = 0.0;
        self.snow_accum = 0.0;
        self.ember_accum = 0.0;
        self.heat_accum = 0.0;
    }

    pub fn active_count(&self) -> usize {
        self.active_count
    }

    pub fn count_by_kind(&self, kind: ParticleKind) -> usize {
        self.particles.iter().filter(|p| p.active && p.kind == kind).count()
    }

    /// Spawns an action impact burst (chop wood chips, mine rock sparks, or combat hit flash).
    pub fn spawn_burst(&mut self, kind: BurstKind, x: f32, z: f32) {
        let bx = sanitize(x, 0.0);
        let bz = sanitize(z, 0.0);
        match kind {
            BurstKind::ChopWood => {
                for _ in 0..10 {
                    let angle = self.rng.range(0.0, std::f32::consts::TAU);
                    let speed = self.rng.range(1.8, 4.4);
                    let vy = self.rng.range(2.6, 5.2);
                    let tone = self.rng.range(0.75, 1.05);
                    let p = Particle {
                        active: true,
                        kind: ParticleKind::WoodChip,
                        pos: [bx, 0.9 + self.rng.range(-0.2, 0.4), bz],
                        vel: [angle.cos() * speed, vy, angle.sin() * speed],
                        age: 0.0,
                        life: self.rng.range(0.32, 0.58),
                        size_w: 0.14,
                        size_h: 0.09,
                        phase: self.rng.range(0.0, std::f32::consts::TAU),
                        color: [0.58 * tone, 0.37 * tone, 0.19 * tone, 1.0],
                    };
                    self.alloc_slot(p);
                }
            }
            BurstKind::MineRock => {
                for _ in 0..12 {
                    let angle = self.rng.range(0.0, std::f32::consts::TAU);
                    let speed = self.rng.range(2.5, 6.0);
                    let vy = self.rng.range(2.2, 5.8);
                    let spark = self.rng.next_f32() > 0.35;
                    let color = if spark {
                        [1.0, self.rng.range(0.72, 0.94), 0.32, 1.0]
                    } else {
                        [0.64, 0.62, 0.58, 1.0]
                    };
                    let p = Particle {
                        active: true,
                        kind: ParticleKind::RockSpark,
                        pos: [bx, 0.75 + self.rng.range(-0.15, 0.35), bz],
                        vel: [angle.cos() * speed, vy, angle.sin() * speed],
                        age: 0.0,
                        life: self.rng.range(0.22, 0.46),
                        size_w: if spark { 0.11 } else { 0.13 },
                        size_h: if spark { 0.11 } else { 0.12 },
                        phase: self.rng.range(0.0, std::f32::consts::TAU),
                        color,
                    };
                    self.alloc_slot(p);
                }
            }
            BurstKind::CombatHit => {
                // Bright central flash quad + crisp hit sparks.
                self.alloc_slot(Particle {
                    active: true,
                    kind: ParticleKind::HitFlash,
                    pos: [bx, 1.15, bz],
                    vel: [0.0, 0.4, 0.0],
                    age: 0.0,
                    life: 0.16,
                    size_w: 0.85,
                    size_h: 0.85,
                    phase: 0.0,
                    color: [1.0, 0.92, 0.62, 0.95],
                });
                for _ in 0..8 {
                    let angle = self.rng.range(0.0, std::f32::consts::TAU);
                    let speed = self.rng.range(3.0, 7.2);
                    let vy = self.rng.range(1.2, 4.0);
                    let p = Particle {
                        active: true,
                        kind: ParticleKind::HitFlash,
                        pos: [bx, 1.0, bz],
                        vel: [angle.cos() * speed, vy, angle.sin() * speed],
                        age: 0.0,
                        life: self.rng.range(0.18, 0.32),
                        size_w: 0.18,
                        size_h: 0.08,
                        phase: angle,
                        color: [1.0, 0.48, 0.24, 1.0],
                    };
                    self.alloc_slot(p);
                }
            }
        }
    }

    /// Advances the simulation by `dt_sec`, emits weather/campfire particles, and appends
    /// billboard `SpriteVertex` quads (6 vertices per active particle) to `out`.
    ///
    /// Returns the number of vertices appended. Performs zero heap allocations if `out`
    /// already has room for `MAX_PARTICLES * VERTS_PER_PARTICLE` vertices.
    pub fn step_and_emit(
        &mut self,
        dt_sec: f32,
        env: &WeatherEnv,
        lights: &[PointLightGpu],
        camera_right: [f32; 3],
        out: &mut Vec<SpriteVertex>,
    ) -> usize {
        let dt = sanitize(dt_sec, 0.0).clamp(0.0, 0.1);
        self.time_sec += dt;

        let fx = sanitize(env.focus_x, 0.0);
        let fz = sanitize(env.focus_z, 0.0);
        let wind_x = sanitize(env.wind_x, 0.0);
        let wind_z = sanitize(env.wind_z, 0.0);
        let rain_rate = sanitize(env.rain_intensity, 0.0).clamp(0.0, 1.0);
        let wetness = sanitize(env.wetness, 0.0).clamp(0.0, 1.0);
        let temp_c = sanitize(env.temperature_c, 20.0);

        // 1. Emit rain streaks (surface Spring or active rain/high wetness).
        if !env.is_cave {
            let effective_rain = if env.season == 2 {
                rain_rate.max((wetness - 0.15).max(0.0) * 0.85)
            } else {
                rain_rate
            };
            if effective_rain > 0.02 && temp_c >= 5.0 {
                self.rain_accum += dt * (90.0 + effective_rain * 260.0);
                while self.rain_accum >= 1.0 {
                    self.rain_accum -= 1.0;
                    let x = fx + self.rng.range(-22.0, 22.0);
                    let z = fz + self.rng.range(-18.0, 18.0);
                    let y = self.rng.range(11.0, 16.5);
                    let p = Particle {
                        active: true,
                        kind: ParticleKind::Rain,
                        pos: [x, y, z],
                        vel: [wind_x * 2.4 - 2.6, -24.0 - effective_rain * 6.0, wind_z * 1.2],
                        age: 0.0,
                        life: 0.9,
                        size_w: 0.045,
                        size_h: 0.72,
                        phase: 0.0,
                        color: [0.68, 0.84, 1.0, 0.58 + effective_rain * 0.25],
                    };
                    self.alloc_slot(p);
                }
            }

            // 2. Emit drifting snowflakes (Winter or cold < 5°C).
            if temp_c < 5.0 || env.season == 1 {
                let chill = ((5.0 - temp_c) / 20.0).clamp(0.25, 1.0);
                self.snow_accum += dt * (45.0 + chill * 85.0);
                while self.snow_accum >= 1.0 {
                    self.snow_accum -= 1.0;
                    let x = fx + self.rng.range(-22.0, 22.0);
                    let z = fz + self.rng.range(-18.0, 18.0);
                    let y = self.rng.range(8.0, 14.0);
                    let sz = self.rng.range(0.09, 0.19);
                    let p = Particle {
                        active: true,
                        kind: ParticleKind::Snow,
                        pos: [x, y, z],
                        vel: [wind_x * 0.55, -self.rng.range(1.4, 2.8), wind_z * 0.35],
                        age: 0.0,
                        life: self.rng.range(4.2, 6.8),
                        size_w: sz,
                        size_h: sz,
                        phase: self.rng.range(0.0, std::f32::consts::TAU),
                        color: [0.95, 0.98, 1.0, 0.86],
                    };
                    self.alloc_slot(p);
                }
            }

            // 3. Emit subtle rising summer heat-shimmer embers.
            if env.season == 3 && temp_c > 25.0 {
                let heat = ((temp_c - 25.0) / 30.0).clamp(0.2, 1.0);
                self.heat_accum += dt * (12.0 + heat * 26.0);
                while self.heat_accum >= 1.0 {
                    self.heat_accum -= 1.0;
                    let x = fx + self.rng.range(-18.0, 18.0);
                    let z = fz + self.rng.range(-16.0, 16.0);
                    let p = Particle {
                        active: true,
                        kind: ParticleKind::Ember,
                        pos: [x, 0.15, z],
                        vel: [wind_x * 0.35, self.rng.range(1.2, 2.5), wind_z * 0.25],
                        age: 0.0,
                        life: self.rng.range(1.4, 2.6),
                        size_w: 0.09,
                        size_h: 0.09,
                        phase: self.rng.range(0.0, std::f32::consts::TAU),
                        color: [1.0, self.rng.range(0.55, 0.82), 0.22, 0.65],
                    };
                    self.alloc_slot(p);
                }
            }
        }

        // 4. Emit warm rising embers around active campfire/firepit lights.
        if !lights.is_empty() {
            self.ember_accum += dt * 18.0;
            while self.ember_accum >= 1.0 {
                self.ember_accum -= 1.0;
                for light in lights {
                    let r = light.color_intensity[0];
                    let g = light.color_intensity[1];
                    let b = light.color_intensity[2];
                    let intensity = light.color_intensity[3];
                    // Emit sparks only from warm fire-like point lights.
                    if intensity < 0.25 || r < b * 1.35 || r < 0.45 {
                        continue;
                    }
                    if !light.pos_radius[0].is_finite() || !light.pos_radius[2].is_finite() {
                        continue;
                    }
                    let ox = self.rng.range(-0.45, 0.45);
                    let oz = self.rng.range(-0.45, 0.45);
                    let p = Particle {
                        active: true,
                        kind: ParticleKind::Ember,
                        pos: [light.pos_radius[0] + ox, 0.45 + self.rng.range(0.0, 0.5), light.pos_radius[2] + oz],
                        vel: [
                            self.rng.range(-0.45, 0.45) + wind_x * 0.25,
                            self.rng.range(1.8, 3.8),
                            self.rng.range(-0.45, 0.45) + wind_z * 0.15,
                        ],
                        age: 0.0,
                        life: self.rng.range(0.75, 1.55),
                        size_w: 0.10,
                        size_h: 0.10,
                        phase: self.rng.range(0.0, std::f32::consts::TAU),
                        color: [1.0, (g * 1.15).clamp(0.45, 0.92), 0.18, 0.95],
                    };
                    self.alloc_slot(p);
                }
            }
        }

        // Normalize horizontal billboard camera-right basis safely.
        let mut rx = sanitize(camera_right[0], 1.0);
        let mut rz = sanitize(camera_right[2], 0.0);
        let rlen = (rx * rx + rz * rz).sqrt();
        if rlen > 1e-4 {
            rx /= rlen;
            rz /= rlen;
        } else {
            rx = 1.0;
            rz = 0.0;
        }

        // 5. Integrate particles and emit billboard quads into `out`.
        let start_len = out.len();
        let mut alive = 0usize;
        let t_now = self.time_sec;
        // Collect ground-hit rain splashes inside a tiny stack buffer (zero heap alloc).
        let mut splash_positions: [(f32, f32); 32] = [(0.0, 0.0); 32];
        let mut splash_count = 0usize;

        for p in self.particles.iter_mut() {
            if !p.active {
                continue;
            }
            p.age += dt;
            if p.age >= p.life {
                p.active = false;
                continue;
            }

            match p.kind {
                ParticleKind::Rain => {
                    p.pos[0] += p.vel[0] * dt;
                    p.pos[1] += p.vel[1] * dt;
                    p.pos[2] += p.vel[2] * dt;
                    if p.pos[1] <= 0.02 {
                        if splash_count < splash_positions.len() {
                            splash_positions[splash_count] = (p.pos[0], p.pos[2]);
                            splash_count += 1;
                        }
                        p.active = false;
                        continue;
                    }
                }
                ParticleKind::RainSplash => {
                    let frac = (p.age / p.life).clamp(0.0, 1.0);
                    p.size_w = 0.14 + frac * 0.42;
                    p.size_h = 0.14 + frac * 0.42;
                }
                ParticleKind::Snow => {
                    let sway = (t_now * 2.1 + p.phase).sin() * 0.9;
                    p.pos[0] += (p.vel[0] + sway) * dt;
                    p.pos[1] += p.vel[1] * dt;
                    p.pos[2] += (p.vel[2] + (t_now * 1.6 + p.phase).cos() * 0.45) * dt;
                    if p.pos[1] <= 0.02 {
                        p.active = false;
                        continue;
                    }
                }
                ParticleKind::Ember => {
                    let sway = (t_now * 5.0 + p.phase).sin() * 0.65;
                    p.pos[0] += (p.vel[0] + sway) * dt;
                    p.pos[1] += p.vel[1] * dt;
                    p.pos[2] += p.vel[2] * dt;
                }
                ParticleKind::WoodChip | ParticleKind::RockSpark => {
                    p.vel[1] -= 13.5 * dt;
                    p.pos[0] += p.vel[0] * dt;
                    p.pos[1] += p.vel[1] * dt;
                    p.pos[2] += p.vel[2] * dt;
                    if p.pos[1] < 0.03 {
                        p.pos[1] = 0.03;
                        p.vel[1] *= -0.35;
                        p.vel[0] *= 0.65;
                        p.vel[2] *= 0.65;
                    }
                }
                ParticleKind::HitFlash => {
                    p.pos[0] += p.vel[0] * dt;
                    p.pos[1] += p.vel[1] * dt;
                    p.pos[2] += p.vel[2] * dt;
                }
            }

            let life_frac = (p.age / p.life).clamp(0.0, 1.0);
            let fade = match p.kind {
                ParticleKind::Rain => 1.0,
                ParticleKind::RainSplash => (1.0 - life_frac).powi(2),
                ParticleKind::Snow => (1.0 - life_frac * 0.65).clamp(0.0, 1.0),
                ParticleKind::Ember => (1.0 - life_frac).clamp(0.0, 1.0),
                ParticleKind::WoodChip | ParticleKind::RockSpark => (1.0 - life_frac * 0.85).clamp(0.0, 1.0),
                ParticleKind::HitFlash => (1.0 - life_frac).clamp(0.0, 1.0),
            };
            let color = [p.color[0], p.color[1], p.color[2], (p.color[3] * fade).clamp(0.0, 1.0)];

            if p.kind == ParticleKind::RainSplash {
                // Ground-flat ripple quad.
                let hw = p.size_w * 0.5;
                let hh = p.size_h * 0.5;
                let y = 0.03;
                let (cx, cz) = (p.pos[0], p.pos[2]);
                out.push(SpriteVertex { pos: [cx - hw, y, cz - hh], uv: [0.0, 0.0], color });
                out.push(SpriteVertex { pos: [cx - hw, y, cz + hh], uv: [0.0, 1.0], color });
                out.push(SpriteVertex { pos: [cx + hw, y, cz + hh], uv: [1.0, 1.0], color });
                out.push(SpriteVertex { pos: [cx - hw, y, cz - hh], uv: [0.0, 0.0], color });
                out.push(SpriteVertex { pos: [cx + hw, y, cz + hh], uv: [1.0, 1.0], color });
                out.push(SpriteVertex { pos: [cx + hw, y, cz - hh], uv: [1.0, 0.0], color });
            } else {
                // Camera-facing vertical billboard quad (rain slanted slightly along velocity).
                let hw = p.size_w * 0.5;
                let hh = p.size_h * 0.5;
                let slant = if p.kind == ParticleKind::Rain {
                    (p.vel[0] / p.vel[1].abs().max(1.0)).clamp(-0.5, 0.5) * p.size_h
                } else {
                    0.0
                };
                let (cx, cy, cz) = (p.pos[0], p.pos[1], p.pos[2]);
                let bl = [cx - rx * hw, cy - hh, cz - rz * hw];
                let br = [cx + rx * hw, cy - hh, cz + rz * hw];
                let tl = [cx - rx * hw - slant, cy + hh, cz - rz * hw];
                let tr = [cx + rx * hw - slant, cy + hh, cz + rz * hw];
                out.push(SpriteVertex { pos: tl, uv: [0.0, 0.0], color });
                out.push(SpriteVertex { pos: bl, uv: [0.0, 1.0], color });
                out.push(SpriteVertex { pos: br, uv: [1.0, 1.0], color });
                out.push(SpriteVertex { pos: tl, uv: [0.0, 0.0], color });
                out.push(SpriteVertex { pos: br, uv: [1.0, 1.0], color });
                out.push(SpriteVertex { pos: tr, uv: [1.0, 0.0], color });
            }
            alive += 1;
        }

        // Spawn queued ground splashes without mutating while iterating above.
        for &(sx, sz) in &splash_positions[..splash_count] {
            if self.alloc_slot(Particle {
                active: true,
                kind: ParticleKind::RainSplash,
                pos: [sx, 0.03, sz],
                vel: [0.0; 3],
                age: 0.0,
                life: 0.22,
                size_w: 0.14,
                size_h: 0.14,
                phase: 0.0,
                color: [0.76, 0.90, 1.0, 0.52],
            }) {
                alive += 1;
            }
        }

        self.active_count = self.particles.iter().filter(|p| p.active).count();
        let _ = alive;
        out.len() - start_len
    }

    /// Writes a particle into the first free slot, or overwrites oldest cursor slot
    /// once `MAX_PARTICLES` is saturated. Returns `true` if a previously inactive slot
    /// was occupied.
    fn alloc_slot(&mut self, particle: Particle) -> bool {
        for offset in 0..MAX_PARTICLES {
            let idx = (self.spawn_cursor + offset) % MAX_PARTICLES;
            if !self.particles[idx].active {
                self.particles[idx] = particle;
                self.spawn_cursor = (idx + 1) % MAX_PARTICLES;
                self.active_count = (self.active_count + 1).min(MAX_PARTICLES);
                return true;
            }
        }
        let idx = self.spawn_cursor;
        self.particles[idx] = particle;
        self.spawn_cursor = (idx + 1) % MAX_PARTICLES;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_no_nan_inf(verts: &[SpriteVertex]) {
        for v in verts {
            for &c in v.pos.iter().chain(v.uv.iter()).chain(v.color.iter()) {
                assert!(c.is_finite(), "non-finite vertex attribute: {v:?}");
            }
        }
    }

    #[test]
    fn rain_snow_and_embers_emit_bounded_finite_vertices() {
        let mut sys = WeatherFxSystem::new(42);
        let mut verts = Vec::with_capacity(MAX_PARTICLES * VERTS_PER_PARTICLE);

        let spring_rain = WeatherEnv {
            season: 2,
            rain_intensity: 0.9,
            wetness: 0.8,
            temperature_c: 14.0,
            ..Default::default()
        };
        for _ in 0..30 {
            verts.clear();
            let count = sys.step_and_emit(0.033, &spring_rain, &[], [1.0, 0.0, 0.0], &mut verts);
            assert_eq!(count, verts.len());
            assert_eq!(count % VERTS_PER_PARTICLE, 0);
            assert!(sys.active_count() <= MAX_PARTICLES);
            assert_no_nan_inf(&verts);
        }
        assert!(sys.count_by_kind(ParticleKind::Rain) > 0, "expected active rain particles");

        // Winter snow
        sys.reset(99);
        let winter_snow = WeatherEnv {
            season: 1,
            temperature_c: -8.0,
            ..Default::default()
        };
        for _ in 0..20 {
            verts.clear();
            sys.step_and_emit(0.05, &winter_snow, &[], [1.0, 0.0, 0.0], &mut verts);
            assert!(sys.active_count() <= MAX_PARTICLES);
            assert_no_nan_inf(&verts);
        }
        assert!(sys.count_by_kind(ParticleKind::Snow) > 0, "expected active snow particles");

        // Campfire embers
        sys.reset(7);
        let fire = PointLightGpu {
            pos_radius: [2.0, 1.0, -3.0, 14.0],
            color_intensity: [1.0, 0.62, 0.24, 1.6],
        };
        for _ in 0..15 {
            verts.clear();
            sys.step_and_emit(0.05, &WeatherEnv::default(), &[fire], [1.0, 0.0, 0.0], &mut verts);
            assert!(sys.active_count() <= MAX_PARTICLES);
            assert_no_nan_inf(&verts);
        }
        assert!(sys.count_by_kind(ParticleKind::Ember) > 0, "expected campfire embers");
    }

    #[test]
    fn burst_emission_and_strict_determinism() {
        let mut a = WeatherFxSystem::new(1337);
        let mut b = WeatherFxSystem::new(1337);
        a.spawn_burst(BurstKind::ChopWood, 1.0, 2.0);
        a.spawn_burst(BurstKind::MineRock, -3.0, 4.0);
        a.spawn_burst(BurstKind::CombatHit, 0.5, -1.5);
        b.spawn_burst(BurstKind::ChopWood, 1.0, 2.0);
        b.spawn_burst(BurstKind::MineRock, -3.0, 4.0);
        b.spawn_burst(BurstKind::CombatHit, 0.5, -1.5);

        let mut va = Vec::with_capacity(MAX_PARTICLES * VERTS_PER_PARTICLE);
        let mut vb = Vec::with_capacity(MAX_PARTICLES * VERTS_PER_PARTICLE);
        let env = WeatherEnv { season: 2, rain_intensity: 0.5, ..Default::default() };
        a.step_and_emit(0.04, &env, &[], [0.707, 0.0, 0.707], &mut va);
        b.step_and_emit(0.04, &env, &[], [0.707, 0.0, 0.707], &mut vb);

        assert_eq!(va.len(), vb.len());
        for (pa, pb) in va.iter().zip(vb.iter()) {
            assert_eq!(pa.pos, pb.pos);
            assert_eq!(pa.color, pb.color);
        }
        assert_no_nan_inf(&va);
    }

    #[test]
    fn pool_never_exceeds_max_particles_under_flood() {
        let mut sys = WeatherFxSystem::new(1);
        for i in 0..200 {
            sys.spawn_burst(BurstKind::MineRock, i as f32 * 0.1, 0.0);
        }
        let mut verts = Vec::with_capacity(MAX_PARTICLES * VERTS_PER_PARTICLE);
        let env = WeatherEnv { season: 2, rain_intensity: 1.0, ..Default::default() };
        let emitted = sys.step_and_emit(0.016, &env, &[], [1.0, 0.0, 0.0], &mut verts);
        assert!(sys.active_count() <= MAX_PARTICLES);
        assert!(emitted <= MAX_PARTICLES * VERTS_PER_PARTICLE);
        assert_no_nan_inf(&verts);
    }
}
