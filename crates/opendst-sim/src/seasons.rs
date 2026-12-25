//! OpenDST v0.2 真实饥荒 16 段昼夜时钟、四季温湿度天气与 Boss 触发器。

use crate::ecs::{BrainKind, EcsWorld, COMP_HEALTH, COMP_SANITY, COMP_TEMPERATURE};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Season {
    Autumn,
    Winter,
    Spring,
    Summer,
}

impl Season {
    pub fn label_ascii(self) -> &'static str {
        match self {
            Season::Autumn => "AUTUMN",
            Season::Winter => "WINTER",
            Season::Spring => "SPRING",
            Season::Summer => "SUMMER",
        }
    }

    pub fn length_days(self) -> u32 {
        match self {
            Season::Autumn => 20,
            Season::Winter => 15,
            Season::Spring => 20,
            Season::Summer => 15,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Season::Autumn => Season::Winter,
            Season::Winter => Season::Spring,
            Season::Spring => Season::Summer,
            Season::Summer => Season::Autumn,
        }
    }

    /// 16 段昼夜划分（白天段数, 黄昏段数, 黑夜段数）
    pub fn segment_counts(self) -> (u32, u32, u32) {
        match self {
            Season::Autumn => (8, 6, 2),
            Season::Winter => (5, 5, 6),
            Season::Spring => (8, 5, 3),
            Season::Summer => (10, 4, 2),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DayPhase {
    Day,
    Dusk,
    Night,
}

impl DayPhase {
    pub fn label_ascii(self) -> &'static str {
        match self {
            DayPhase::Day => "DAY",
            DayPhase::Dusk => "DUSK",
            DayPhase::Night => "NIGHT",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SeasonTickEvents {
    pub day_changed: bool,
    pub season_changed: Option<Season>,
    pub spawn_deerclops: bool,
    pub spawn_dragonfly: bool,
    pub wildfire_candidates: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldClockAndSeasons {
    pub day: u32,
    pub season: Season,
    pub day_in_season: u32,
    pub time_in_day: f32,
    pub day_length: f32,
    pub phase: DayPhase,
    pub ambient_temp_c: f32,
    pub is_raining: bool,
    pub rain_timer: f32,
    pub deerclops_spawned_this_winter: bool,
    pub dragonfly_spawned_this_summer: bool,
}

impl Default for WorldClockAndSeasons {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldClockAndSeasons {
    pub fn new() -> Self {
        let mut s = Self {
            day: 1,
            season: Season::Autumn,
            day_in_season: 1,
            time_in_day: 60.0,
            day_length: 480.0,
            phase: DayPhase::Day,
            ambient_temp_c: 20.0,
            is_raining: false,
            rain_timer: 0.0,
            deerclops_spawned_this_winter: false,
            dragonfly_spawned_this_summer: false,
        };
        s.recompute_derived();
        s
    }

    pub fn clock_pct(&self) -> f32 {
        (self.time_in_day / self.day_length.max(1.0)).clamp(0.0, 1.0)
    }

    pub fn set_day_phase_time(&mut self, day: u32, season: Season, time_in_day: f32) {
        self.day = day.max(1);
        self.season = season;
        self.day_in_season = ((self.day - 1) % season.length_days()) + 1;
        self.time_in_day = time_in_day.rem_euclid(self.day_length.max(1.0));
        self.recompute_derived();
    }

    fn recompute_derived(&mut self) {
        let (day_segs, dusk_segs, _night_segs) = self.season.segment_counts();
        let seg_len = self.day_length / 16.0;
        let cur_seg = (self.time_in_day / seg_len) as u32;
        self.phase = if cur_seg < day_segs {
            DayPhase::Day
        } else if cur_seg < day_segs + dusk_segs {
            DayPhase::Dusk
        } else {
            DayPhase::Night
        };

        let progress = (self.day_in_season as f32 / self.season.length_days().max(1) as f32).clamp(0.0, 1.0);
        let bell = (progress * std::f32::consts::PI).sin();
        let diurnal = match self.phase {
            DayPhase::Day => 4.0,
            DayPhase::Dusk => -1.5,
            DayPhase::Night => -6.0,
        };
        let seasonal_base = match self.season {
            Season::Autumn => 22.0 - bell * 6.0,
            Season::Winter => 4.0 - bell * 20.0,
            Season::Spring => 14.0 + bell * 10.0,
            Season::Summer => 34.0 + bell * 22.0,
        };
        self.ambient_temp_c = seasonal_base + diurnal;
    }

    pub fn advance(&mut self, dt: f32) -> SeasonTickEvents {
        let mut ev = SeasonTickEvents::default();
        if !dt.is_finite() || dt <= 0.0 {
            return ev;
        }
        self.time_in_day += dt;
        while self.time_in_day >= self.day_length {
            self.time_in_day -= self.day_length;
            self.day = self.day.saturating_add(1);
            self.day_in_season += 1;
            ev.day_changed = true;
            if self.day_in_season > self.season.length_days() {
                self.season = self.season.next();
                self.day_in_season = 1;
                ev.season_changed = Some(self.season);
                if self.season == Season::Winter {
                    self.deerclops_spawned_this_winter = false;
                }
                if self.season == Season::Summer {
                    self.dragonfly_spawned_this_summer = false;
                }
            }
            // 春季高概率降雨
            if self.season == Season::Spring {
                self.is_raining = true;
                self.rain_timer = 180.0;
            }
        }
        if self.rain_timer > 0.0 {
            self.rain_timer = (self.rain_timer - dt).max(0.0);
            if self.rain_timer <= 0.0 {
                self.is_raining = false;
            }
        }
        self.recompute_derived();

        if self.season == Season::Winter
            && self.day_in_season >= 10
            && self.phase == DayPhase::Night
            && !self.deerclops_spawned_this_winter
        {
            self.deerclops_spawned_this_winter = true;
            ev.spawn_deerclops = true;
        }
        if self.season == Season::Summer
            && self.day_in_season >= 3
            && self.phase == DayPhase::Day
            && !self.dragonfly_spawned_this_summer
        {
            self.dragonfly_spawned_this_summer = true;
            ev.spawn_dragonfly = true;
        }
        if self.season == Season::Summer && self.ambient_temp_c > 42.0 && self.phase == DayPhase::Day {
            ev.wildfire_candidates = 1;
        }
        ev
    }

    pub fn sync_to_world(&self, world: &mut EcsWorld) {
        world.ambient_temp = self.ambient_temp_c;
        world.is_night = self.phase == DayPhase::Night;
        world.is_raining = self.is_raining;
    }

    /// 应用冻伤（<0°C）、过热（>70°C）与雨天潮湿掉理智。
    pub fn apply_seasonal_hazards(world: &mut EcsWorld, dt: f32) {
        let dt = dt.max(0.0);
        for slot in 0..world.ids.len() {
            if world.alive[slot] == 0 || world.brain_kind[slot] != BrainKind::Player {
                continue;
            }
            if world.comp_mask[slot] & COMP_TEMPERATURE != 0 && world.comp_mask[slot] & COMP_HEALTH != 0 {
                if world.temp[slot] < 0.0 {
                    world.hp[slot] = (world.hp[slot] - 1.25 * dt).max(0.0);
                } else if world.temp[slot] > 70.0 {
                    world.hp[slot] = (world.hp[slot] - 1.25 * dt).max(0.0);
                }
            }
            if world.is_raining {
                world.moisture[slot] = (world.moisture[slot] + 4.0 * dt).min(100.0);
            } else {
                world.moisture[slot] = (world.moisture[slot] - 1.5 * dt).max(0.0);
            }
            if world.comp_mask[slot] & COMP_SANITY != 0 && world.moisture[slot] > 20.0 {
                world.sanity[slot] = (world.sanity[slot] - 0.15 * dt).max(0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tuning::OfficialTuning;

    #[test]
    fn seasons_cycle_temps_and_hazards() {
        let mut clock = WorldClockAndSeasons::new();
        assert_eq!(clock.season, Season::Autumn);
        let mut saw_winter = false;
        let mut saw_deerclops = false;
        let mut saw_summer = false;
        let mut saw_dragonfly = false;
        let mut min_temp = f32::MAX;
        let mut max_temp = f32::MIN;

        for _ in 0..(60 * 16) {
            let ev = clock.advance(30.0);
            min_temp = min_temp.min(clock.ambient_temp_c);
            max_temp = max_temp.max(clock.ambient_temp_c);
            if clock.season == Season::Winter {
                saw_winter = true;
            }
            if clock.season == Season::Summer {
                saw_summer = true;
            }
            saw_deerclops |= ev.spawn_deerclops;
            saw_dragonfly |= ev.spawn_dragonfly;
        }
        assert!(saw_winter && saw_summer);
        assert!(saw_deerclops && saw_dragonfly);
        assert!(min_temp < -10.0, "expected freezing winter temp, got {min_temp}");
        assert!(max_temp > 50.0, "expected scorching summer temp, got {max_temp}");

        let mut world = EcsWorld::new(OfficialTuning::default_cleanroom());
        let pid = world.spawn_prefab("wilson", 0.0, 0.0);
        let slot = world.slot_of(pid).unwrap();
        world.temp[slot] = -5.0;
        let hp0 = world.hp[slot];
        WorldClockAndSeasons::apply_seasonal_hazards(&mut world, 4.0);
        assert!(world.hp[slot] < hp0);

        world.temp[slot] = 75.0;
        let hp1 = world.hp[slot];
        WorldClockAndSeasons::apply_seasonal_hazards(&mut world, 4.0);
        assert!(world.hp[slot] < hp1);
    }
}
