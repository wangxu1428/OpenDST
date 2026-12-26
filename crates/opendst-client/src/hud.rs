pub use crate::types::HudVertex;
use crate::types::{
    GameplayHudState, HudStats, V07HudState, V08RaidHudState, V09CaveHudState, V10ParityHudState,
};

/// 精简内置 5x7 清晰像素字模（高位在左，0 外部字体依赖）
fn glyph_rows(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '=' => [0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '\'' => [0x04, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x06, 0x04, 0x08],
        _ => [0x00; 7],
    }
}

fn push_rect(out: &mut Vec<HudVertex>, x: f32, y: f32, w: f32, h: f32, vw: f32, vh: f32, color: [f32; 4]) {
    let x0 = (x / vw) * 2.0 - 1.0;
    let x1 = ((x + w) / vw) * 2.0 - 1.0;
    let y0 = 1.0 - (y / vh) * 2.0;
    let y1 = 1.0 - ((y + h) / vh) * 2.0;
    let tl = HudVertex { pos: [x0, y0], color };
    let tr = HudVertex { pos: [x1, y0], color };
    let bl = HudVertex { pos: [x0, y1], color };
    let br = HudVertex { pos: [x1, y1], color };
    out.extend_from_slice(&[tl, bl, br, tl, br, tr]);
}

fn push_text(out: &mut Vec<HudVertex>, text: &str, x: f32, y: f32, scale: f32, vw: f32, vh: f32, color: [f32; 4]) {
    let mut cx = x;
    for ch in text.chars() {
        let rows = glyph_rows(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits & (1 << (4 - rx))) != 0 {
                    push_rect(out, cx + rx as f32 * scale, y + ry as f32 * scale, scale, scale, vw, vh, color);
                }
            }
        }
        cx += 6.0 * scale;
    }
}

fn push_panel(out: &mut Vec<HudVertex>, x: f32, y: f32, w: f32, h: f32, vw: f32, vh: f32) {
    push_rect(out, x, y, w, h, vw, vh, [0.035, 0.045, 0.06, 0.88]);
    let edge = [0.72, 0.66, 0.48, 0.8];
    push_rect(out, x, y, w, 1.5, vw, vh, edge);
    push_rect(out, x, y + h - 1.5, w, 1.5, vw, vh, edge);
    push_rect(out, x, y, 1.5, h, vw, vh, edge);
    push_rect(out, x + w - 1.5, y, 1.5, h, vw, vh, edge);
}

fn item_code(item: u8) -> &'static str {
    match item {
        1 => "TWG",
        2 => "GRS",
        3 => "FLT",
        4 => "LOG",
        5 => "BRY",
        6 => "PNC",
        7 => "AXE",
        8 => "RCK",
        9 => "GLD",
        10 => "PCK",
        11 => "TRC",
        12 => "ROP",
        13 => "BRD",
        14 => "STN",
        15 => "SPR",
        16 => "AWD",
        17 => "AGR",
        18 => "MET",
        19 => "CMT",
        20 => "MMT",
        21 => "CMM",
        22 => "CBR",
        23 => "SLK",
        24 => "SPG",
        25 => "CHR",
        26 => "MTB",
        27 => "STW",
        28 => "RAT",
        29 => "JAM",
        30 => "LSG",
        31 => "GOP",
        32 => "ROT",
        33 => "WHT",
        34 => "BHT",
        35 => "EAR",
        36 => "SHT",
        37 => "UMB",
        38 => "RHT",
        39 => "RCT",
        40 => "HRK",
        41 => "BPK",
        42 => "SED",
        43 => "POP",
        44 => "CRT",
        45 => "CCR",
        46 => "WOL",
        47 => "PSK",
        48 => "TTH",
        49 => "EYE",
        50 => "FUR",
        51 => "REV",
        52 => "RGM",
        53 => "BGM",
        54 => "BLB",
        55 => "LNT",
        56 => "MHT",
        57 => "BWG",
        58 => "GNO",
        59 => "WML",
        60 => "NTR",
        61 => "MBL",
        62 => "LGT",
        63 => "ABF",
        64 => "GRS",
        65 => "BKH",
        66 => "DOD",
        67 => "TOP",
        68 => "FBH",
        69 => "HMB",
        70 => "AMB",
        71 => "NSW",
        72 => "ASN",
        73 => "PFL",
        74 => "LLG",
        75 => "NMF",
        76 => "PAP",
        77 => "RDS",
        78 => "MDR",
        79 => "RBT",
        _ => "---",
    }
}

fn season_name(season: u8) -> &'static str {
    match season {
        1 => "WINTER",
        2 => "SPRING",
        3 => "SUMMER",
        _ => "AUTUMN",
    }
}

fn farm_stage_name(stage: u8) -> &'static str {
    match stage {
        1 => "SEEDED",
        2 => "GROWING",
        3 => "READY",
        4 => "WITHER",
        _ => "EMPTY",
    }
}

fn tile_name_ascii(tile_id: u16) -> &'static str {
    opendst_world::worldsim::world_tiles::world_tile_entries()
        .iter()
        .find(|(_, id)| *id == tile_id)
        .map_or("UNKNOWN", |(name, _)| *name)
}

fn armor_badge(body_item: u8, body_uses: u16) -> (String, [f32; 4]) {
    match body_item {
        16 => (format!("ARMOR: WOOD 80% ({body_uses})"), [0.46, 0.94, 0.62, 1.0]),
        17 => (format!("ARMOR: GRASS 60% ({body_uses})"), [0.84, 0.90, 0.44, 1.0]),
        39 => (format!("BODY: RAINCOAT ({body_uses})"), [0.94, 0.84, 0.34, 1.0]),
        41 => ("BODY: BACKPACK (+8)".to_string(), [0.92, 0.76, 0.44, 1.0]),
        70 => (format!("ARMOR: MARBLE 95% ({body_uses})"), [0.86, 0.90, 0.98, 1.0]),
        72 => (format!("ARMOR: NIGHT 95% ({body_uses})"), [0.76, 0.56, 1.0, 1.0]),
        _ => ("ARMOR: NONE".to_string(), [0.68, 0.72, 0.76, 0.9]),
    }
}

fn phase_name(phase: u8) -> &'static str {
    match phase {
        1 => "DUSK",
        2 => "NIGHT",
        _ => "DAY",
    }
}

fn push_bar(out: &mut Vec<HudVertex>, label: &str, value: f32, max: f32, x: f32, y: f32, w: f32, vw: f32, vh: f32, color: [f32; 4]) {
    let safe_max = max.max(0.001);
    let frac = (value / safe_max).clamp(0.0, 1.0);
    push_text(out, &format!("{label} {:03.0}/{:03.0}", value.max(0.0), max.max(0.0)), x, y, 1.45, vw, vh, [0.94, 0.95, 0.97, 1.0]);
    push_rect(out, x, y + 13.0, w, 7.0, vw, vh, [0.14, 0.16, 0.18, 1.0]);
    push_rect(out, x, y + 13.0, w * frac, 7.0, vw, vh, color);
    let _ = safe_max;
}

fn push_v07_overlays(out: &mut Vec<HudVertex>, gp: &GameplayHudState, v07: &V07HudState, vw: f32, vh: f32) {
    // Subtle translucent spring rain streaks when raining so weather is unmistakable visually.
    if v07.rain_rate_u8 > 0 {
        let strength = (v07.rain_rate_u8 as f32 / 255.0).clamp(0.15, 1.0);
        let rain_col = [0.58, 0.82, 0.98, 0.28 * strength];
        let count = 38usize;
        for i in 0..count {
            let rx = ((i as f32 * 97.3 + (v07.season_day as f32 * 19.0)) % (vw - 40.0)) + 20.0;
            let ry = ((i as f32 * 53.7 + (gp.phase_progress * 240.0)) % (vh - 140.0)) + 40.0;
            push_rect(out, rx, ry, 2.0, 22.0, vw, vh, rain_col);
        }
    }

    // Status panel (right side): Survival + Four-Season Climate + Containers + Farm + Tile/Biomes
    let panel_w = 294.0;
    let panel_x = (vw - panel_w - 14.0).max(14.0);
    push_panel(out, panel_x, 14.0, panel_w, 332.0, vw, vh);
    let season_col = match v07.season {
        1 => [0.56, 0.86, 1.0, 1.0],
        2 => [0.48, 0.96, 0.66, 1.0],
        3 => [1.0, 0.58, 0.28, 1.0],
        _ => [0.98, 0.84, 0.48, 1.0],
    };
    push_text(
        out,
        &format!("V0.7 {} D{}", season_name(v07.season), v07.season_day),
        panel_x + 12.0,
        24.0,
        1.7,
        vw,
        vh,
        season_col,
    );
    let bx = panel_x + 12.0;
    let bar_w = panel_w - 28.0;
    push_bar(out, "HP", gp.hp, gp.max_hp, bx, 46.0, bar_w, vw, vh, [0.85, 0.20, 0.18, 1.0]);
    push_bar(out, "HUNGER", gp.hunger, gp.max_hunger, bx, 72.0, bar_w, vw, vh, [0.90, 0.60, 0.16, 1.0]);
    push_bar(out, "SANITY", gp.sanity, gp.max_sanity, bx, 98.0, bar_w, vw, vh, [0.36, 0.55, 0.94, 1.0]);
    push_text(out, &format!("DAY {} [{}]", gp.day_count, phase_name(gp.phase)), bx, 125.0, 1.35, vw, vh, [0.94, 0.88, 0.66, 1.0]);
    push_rect(out, bx + 114.0, 127.0, bar_w - 114.0, 6.0, vw, vh, [0.12, 0.13, 0.14, 1.0]);
    push_rect(out, bx + 114.0, 127.0, (bar_w - 114.0) * gp.phase_progress.clamp(0.0, 1.0), 6.0, vw, vh, [0.98, 0.72, 0.30, 1.0]);

    let amb_c = v07.ambient_temp_c_x10 as f32 * 0.1;
    let body_c = v07.player_temp_c_x10 as f32 * 0.1;
    let temp_col = if amb_c < 0.0 || body_c < 10.0 {
        [0.48, 0.86, 1.0, 1.0]
    } else if body_c > 55.0 {
        [1.0, 0.44, 0.24, 1.0]
    } else {
        [0.64, 0.96, 0.68, 1.0]
    };
    push_text(out, &format!("AMB:{:+.1}C BODY:{:+.1}C", amb_c, body_c), bx, 146.0, 1.32, vw, vh, temp_col);

    let rain_badge = if v07.rain_rate_u8 > 0 { " [RAIN]" } else { " [DRY]" };
    let wet_col = if v07.rain_rate_u8 > 0 || v07.wetness_u8 >= 35 {
        [0.44, 0.88, 1.0, 1.0]
    } else {
        [0.78, 0.86, 0.92, 0.95]
    };
    push_text(out, &format!("WET:{}%{}", v07.wetness_u8, rain_badge), bx, 167.0, 1.32, vw, vh, wet_col);

    let tile_label = tile_name_ascii(v07.current_tile_id);
    let biomes_visited = v07.biomes_visited_mask.count_ones();
    push_text(
        out,
        &format!("TILE:{}", &tile_label[..tile_label.len().min(16)]),
        bx,
        188.0,
        1.3,
        vw,
        vh,
        [0.95, 0.88, 0.56, 1.0],
    );
    push_text(
        out,
        &format!("BIOMES VISITED: {} / 7", biomes_visited),
        bx,
        208.0,
        1.3,
        vw,
        vh,
        [0.54, 0.96, 0.72, 1.0],
    );
    push_text(
        out,
        &format!(
            "HED:{} HND:{} BDY:{}",
            item_code(v07.head_item),
            item_code(gp.hands_item),
            item_code(gp.body_item)
        ),
        bx,
        229.0,
        1.3,
        vw,
        vh,
        [0.96, 0.86, 0.54, 1.0],
    );
    push_text(
        out,
        &format!("PACK:{} | CHEST:{}", v07.backpack_item_count, v07.chest_item_count),
        bx,
        250.0,
        1.3,
        vw,
        vh,
        [0.88, 0.84, 0.62, 1.0],
    );
    let farm_col = if v07.farm_stage >= 2 {
        [0.42, 0.98, 0.52, 1.0]
    } else {
        [0.82, 0.86, 0.72, 1.0]
    };
    push_text(
        out,
        &format!("FARM:{} ({}%)", farm_stage_name(v07.farm_stage), v07.farm_growth_u8),
        bx,
        271.0,
        1.3,
        vw,
        vh,
        farm_col,
    );
    let tech_str = if gp.tech_tier >= 1 { "SCI-1" } else { "NONE" };
    push_text(
        out,
        &format!("TECH:{} | KILLS:{} | CH:{}", tech_str, gp.kills, gp.charlie_hits),
        bx,
        292.0,
        1.28,
        vw,
        vh,
        [0.64, 0.88, 1.0, 1.0],
    );
    let (armor_text, armor_color) = armor_badge(gp.body_item, gp.body_uses);
    push_text(out, &armor_text, bx, 313.0, 1.24, vw, vh, armor_color);

    // Minimap widget vertices + crisp label
    if !v07.minimap_vertices.is_empty() {
        out.extend_from_slice(&v07.minimap_vertices);
        push_panel(out, 14.0, 410.0, 200.0, 22.0, vw, vh);
        push_text(
            out,
            &format!("MINIMAP | BIOMES:{}", biomes_visited),
            22.0,
            416.0,
            1.25,
            vw,
            vh,
            [0.98, 0.86, 0.50, 1.0],
        );
    }

    if v07.reconnected_banner {
        let banner = "RECONNECTED - SCHEMA V5 DIGEST VERIFIED";
        let bw = banner.len() as f32 * 9.0 + 28.0;
        let rx = ((vw - bw) * 0.5).max(14.0);
        push_panel(out, rx, 98.0, bw, 30.0, vw, vh);
        push_text(out, banner, rx + 14.0, 108.0, 1.5, vw, vh, [0.36, 0.98, 0.62, 1.0]);
    }
}

fn hound_wave_state_name(state: u8) -> &'static str {
    match state {
        1 => "WARNING!",
        2 => "SPAWNING",
        3 => "ACTIVE",
        4 => "CLEARED",
        _ => "IDLE",
    }
}

fn revive_method_label(code: u8) -> &'static str {
    match code {
        1 => "REVIVER",
        2 => "TOUCHSTONE",
        _ => "NONE",
    }
}

fn push_v08_overlays(
    out: &mut Vec<HudVertex>,
    gp: &GameplayHudState,
    v08: &V08RaidHudState,
    vw: f32,
    vh: f32,
) {
    // 1. Right-hand Co-op Raid & Shared Chest CAS Status Panel
    let panel_w = 324.0;
    let panel_x = (vw - panel_w - 14.0).max(14.0);
    push_panel(out, panel_x, 14.0, panel_w, 344.0, vw, vh);
    let bx = panel_x + 12.0;
    let bar_w = panel_w - 28.0;

    push_text(
        out,
        &format!(
            "V0.8 RAID CO-OP | P{} | COOP: {} PLAYERS",
            v08.player_slot.saturating_add(1),
            v08.connected_players
        ),
        bx,
        24.0,
        1.32,
        vw,
        vh,
        [0.98, 0.84, 0.48, 1.0],
    );
    push_bar(out, "HP", gp.hp, gp.max_hp, bx, 46.0, bar_w, vw, vh, [0.85, 0.20, 0.18, 1.0]);
    push_bar(out, "HUNGER", gp.hunger, gp.max_hunger, bx, 72.0, bar_w, vw, vh, [0.90, 0.60, 0.16, 1.0]);
    push_bar(out, "SANITY", gp.sanity, gp.max_sanity, bx, 98.0, bar_w, vw, vh, [0.36, 0.55, 0.94, 1.0]);
    push_text(
        out,
        &format!("DAY {} [{}] WINTER", gp.day_count, phase_name(gp.phase)),
        bx,
        125.0,
        1.30,
        vw,
        vh,
        [0.64, 0.88, 1.0, 1.0],
    );

    let (life_txt, life_col) = if v08.life_state == 1 {
        ("LIFE: GHOST (NEEDS REVIVE)".to_string(), [0.56, 0.92, 1.0, 1.0])
    } else if v08.health_penalty_pct > 0 {
        (
            format!("LIFE: ALIVE (-{}% HP PENALTY)", v08.health_penalty_pct),
            [0.98, 0.78, 0.42, 1.0],
        )
    } else {
        ("LIFE: ALIVE (100% MAXHP)".to_string(), [0.46, 0.96, 0.62, 1.0])
    };
    push_text(out, &life_txt, bx, 146.0, 1.26, vw, vh, life_col);

    let wave_label = if v08.waves_cleared >= 1 && v08.hounds_alive == 0 {
        format!(
            "WAVE {}: CLEARED (KILLS:{})",
            v08.hound_wave_index.max(1),
            v08.hounds_killed
        )
    } else {
        format!(
            "WAVE {}: {} (REM:{} K:{})",
            v08.hound_wave_index.max(1),
            hound_wave_state_name(v08.hound_wave_state),
            v08.hounds_alive,
            v08.hounds_killed
        )
    };
    let wave_col = if v08.hounds_alive > 0 || v08.hound_wave_state == 1 {
        [1.0, 0.48, 0.24, 1.0]
    } else if v08.waves_cleared >= 1 {
        [0.44, 0.96, 0.62, 1.0]
    } else {
        [0.86, 0.88, 0.92, 0.95]
    };
    push_text(out, &wave_label, bx, 168.0, 1.24, vw, vh, wave_col);

    let cas_col = if v08.chest_conservation_ok && v08.chest_items_duplicated == 0 {
        [0.48, 0.96, 0.66, 1.0]
    } else {
        [1.0, 0.24, 0.22, 1.0]
    };
    push_text(
        out,
        &format!(
            "CHEST v{} | CONFLICTS:{} | DUP:{}",
            v08.chest_version, v08.chest_conflicts_arbitrated, v08.chest_items_duplicated
        ),
        bx,
        190.0,
        1.22,
        vw,
        vh,
        cas_col,
    );
    let cons_label = if v08.chest_conservation_ok {
        "CAS CONSERVATION: VERIFIED OK"
    } else {
        "CAS CONSERVATION: VIOLATION"
    };
    push_text(out, cons_label, bx, 210.0, 1.20, vw, vh, cas_col);

    let rev_col = if v08.revival_count >= 1 {
        [0.46, 0.96, 0.72, 1.0]
    } else {
        [0.84, 0.86, 0.92, 0.95]
    };
    push_text(
        out,
        &format!(
            "REVIVALS:{} ({})",
            v08.revival_count,
            revive_method_label(v08.last_revive_method)
        ),
        bx,
        232.0,
        1.24,
        vw,
        vh,
        rev_col,
    );

    if v08.reviving_progress_u8 > 0 {
        let pct = (u32::from(v08.reviving_progress_u8) * 100) / 255;
        push_text(
            out,
            &format!("REVIVING ALLY... {}%", pct),
            bx,
            253.0,
            1.24,
            vw,
            vh,
            [0.98, 0.44, 0.62, 1.0],
        );
    } else if v08.freeze_timer_ds > 0 {
        push_text(
            out,
            &format!("STATUS: FROZEN ({:.1}S)", f32::from(v08.freeze_timer_ds) * 0.1),
            bx,
            253.0,
            1.24,
            vw,
            vh,
            [0.46, 0.88, 1.0, 1.0],
        );
    } else {
        let eye_txt = if v08.deerclops_eyeball_looted { "LOOTED" } else { "PENDING" };
        let eye_col = if v08.deerclops_eyeball_looted {
            [0.46, 0.98, 0.62, 1.0]
        } else {
            [0.86, 0.88, 0.92, 0.9]
        };
        push_text(
            out,
            &format!("EYEBALL: {} | BOSS DPS: {:.0}", eye_txt, v08.own_boss_damage_dealt),
            bx,
            253.0,
            1.20,
            vw,
            vh,
            eye_col,
        );
    }

    push_text(
        out,
        &format!("KILLS:{} | CHARLIE HITS:{}", gp.kills, gp.charlie_hits),
        bx,
        275.0,
        1.24,
        vw,
        vh,
        if gp.charlie_hits == 0 {
            [0.64, 0.88, 1.0, 1.0]
        } else {
            [1.0, 0.25, 0.20, 1.0]
        },
    );
    let (armor_text, armor_color) = armor_badge(gp.body_item, gp.body_uses);
    push_text(out, &armor_text, bx, 297.0, 1.24, vw, vh, armor_color);
    push_text(
        out,
        &format!(
            "HND:{}({}) | REVIVER:{}",
            item_code(gp.hands_item),
            gp.hands_uses,
            gp.slots
                .iter()
                .filter(|(k, _)| *k == 51)
                .map(|(_, c)| *c)
                .sum::<u16>()
        ),
        bx,
        319.0,
        1.20,
        vw,
        vh,
        [0.98, 0.86, 0.54, 1.0],
    );

    // 2. Prominent Top-Center Giant Boss HP Bar
    if v08.boss_kind != 0 || v08.boss_killed {
        let bar_panel_w = 500.0;
        let bar_panel_x = ((vw - bar_panel_w) * 0.5).max(14.0);
        let bar_panel_y = 94.0;
        let boss_name = match v08.boss_kind {
            2 => "BEARGER",
            _ => "DEERCLOPS",
        };
        if v08.boss_killed && v08.boss_hp <= 0.0 {
            push_panel(out, bar_panel_x, bar_panel_y, bar_panel_w, 52.0, vw, vh);
            let title = format!(
                "{boss_name} SLAIN! | EYEBALL: {} | OWN DPS: {:.0}",
                if v08.deerclops_eyeball_looted { "LOOTED" } else { "DROPPED" },
                v08.own_boss_damage_dealt
            );
            push_text(out, &title, bar_panel_x + 14.0, bar_panel_y + 11.0, 1.38, vw, vh, [0.42, 0.98, 0.62, 1.0]);
            push_rect(out, bar_panel_x + 14.0, bar_panel_y + 32.0, bar_panel_w - 28.0, 10.0, vw, vh, [0.16, 0.44, 0.24, 1.0]);
        } else {
            let panel_h = if v08.boss_sanity_aura_active { 70.0 } else { 56.0 };
            push_panel(out, bar_panel_x, bar_panel_y, bar_panel_w, panel_h, vw, vh);
            let phase_tag = if v08.boss_phase >= 1 { "P2 ENRAGED" } else { "P1" };
            let title = format!(
                "{boss_name} {:.0}/{:.0} [{phase_tag}] | OWN DPS:{:.0}",
                v08.boss_hp.max(0.0),
                v08.boss_max_hp.max(1.0),
                v08.own_boss_damage_dealt
            );
            let hdr_col = if v08.boss_phase >= 1 {
                [1.0, 0.44, 0.34, 1.0]
            } else {
                [0.98, 0.88, 0.56, 1.0]
            };
            push_text(out, &title, bar_panel_x + 14.0, bar_panel_y + 10.0, 1.42, vw, vh, hdr_col);
            let frac = (v08.boss_hp / v08.boss_max_hp.max(1.0)).clamp(0.0, 1.0);
            let inner_w = bar_panel_w - 28.0;
            push_rect(out, bar_panel_x + 14.0, bar_panel_y + 30.0, inner_w, 12.0, vw, vh, [0.14, 0.12, 0.16, 1.0]);
            let fill_col = if v08.boss_phase >= 1 {
                [0.96, 0.22, 0.24, 1.0]
            } else {
                [0.44, 0.78, 0.98, 1.0]
            };
            push_rect(out, bar_panel_x + 14.0, bar_panel_y + 30.0, inner_w * frac, 12.0, vw, vh, fill_col);
            if v08.boss_sanity_aura_active {
                push_text(
                    out,
                    "SANITY AURA ACTIVE (-400/MIN) | ICE SWIPE AOE DANGER!",
                    bar_panel_x + 14.0,
                    bar_panel_y + 49.0,
                    1.22,
                    vw,
                    vh,
                    [0.78, 0.62, 1.0, 1.0],
                );
            }
        }
    }

    // 3. Reconnect parity verification banner
    if v08.reconnected_banner {
        let banner = "RECONNECTED - SCHEMA V6 DIGEST VERIFIED";
        let bw = banner.len() as f32 * 9.0 + 28.0;
        let rx = ((vw - bw) * 0.5).max(14.0);
        push_panel(out, rx, 160.0, bw, 30.0, vw, vh);
        push_text(out, banner, rx + 14.0, 170.0, 1.5, vw, vh, [0.36, 0.98, 0.62, 1.0]);
    }
}

fn push_v09_overlays(out: &mut Vec<HudVertex>, gp: &GameplayHudState, v09: &V09CaveHudState, vw: f32, vh: f32) {
    // Subtle quake edge warning bars when rumble or active quake is occurring.
    if v09.quake_phase >= 1 {
        let edge_col = if v09.quake_phase >= 2 {
            [0.98, 0.34, 0.16, 0.36]
        } else {
            [0.98, 0.72, 0.24, 0.24]
        };
        push_rect(out, 0.0, 0.0, vw, 6.0, vw, vh, edge_col);
        push_rect(out, 0.0, vh - 6.0, vw, 6.0, vw, vh, edge_col);
        push_rect(out, 0.0, 0.0, 6.0, vh, vw, vh, edge_col);
        push_rect(out, vw - 6.0, 0.0, 6.0, vh, vw, vh, edge_col);
    }

    // 1. Right-hand Stage 5 Dual-Shard & Caves Status Panel
    let panel_w = 324.0;
    let panel_x = (vw - panel_w - 14.0).max(14.0);
    push_panel(out, panel_x, 14.0, panel_w, 354.0, vw, vh);
    let bx = panel_x + 12.0;
    let bar_w = panel_w - 28.0;

    let (shard_badge, shard_col) = if v09.shard_kind == 1 {
        (format!("SHARD: CAVES ({}) | EP:{}", v09.shard_id, v09.migration_epoch), [0.56, 0.84, 1.0, 1.0])
    } else {
        (format!("SHARD: MASTER ({}) | EP:{}", v09.shard_id, v09.migration_epoch), [0.50, 0.96, 0.66, 1.0])
    };
    push_text(out, &shard_badge, bx, 23.0, 1.48, vw, vh, shard_col);

    push_bar(out, "HP", gp.hp, gp.max_hp, bx, 45.0, bar_w, vw, vh, [0.85, 0.20, 0.18, 1.0]);
    push_bar(out, "HUNGER", gp.hunger, gp.max_hunger, bx, 71.0, bar_w, vw, vh, [0.90, 0.60, 0.16, 1.0]);
    push_bar(out, "SANITY", gp.sanity, gp.max_sanity, bx, 97.0, bar_w, vw, vh, [0.36, 0.55, 0.94, 1.0]);

    let amb_c = v09.ambient_temp_c_x10 as f32 * 0.1;
    let body_c = v09.player_temp_c_x10 as f32 * 0.1;
    push_text(
        out,
        &format!("DAY {} [{}] | AMB:{:+.0}C WET:{}%", gp.day_count, phase_name(gp.phase), amb_c, v09.wetness_u8),
        bx,
        124.0,
        1.22,
        vw,
        vh,
        [0.92, 0.88, 0.72, 1.0],
    );
    push_text(
        out,
        &format!("BODY:{:+.1}C | SAN:{:+.2}/S | CH:{}", body_c, v09.sanity_rate_x1000 as f32 / 1000.0, gp.charlie_hits),
        bx,
        144.0,
        1.22,
        vw,
        vh,
        if gp.charlie_hits == 0 { [0.68, 0.96, 0.76, 1.0] } else { [1.0, 0.25, 0.25, 1.0] },
    );

    // Lantern / Light fuel gauge
    let lantern_state = if v09.lantern_lit {
        "LIT"
    } else if v09.lantern_equipped {
        "OFF"
    } else if v09.miner_hat_lit {
        "MHAT"
    } else {
        "NONE"
    };
    let active_fuel = if v09.lantern_equipped || v09.lantern_fuel_s > 0.0 {
        v09.lantern_fuel_s
    } else {
        v09.miner_hat_fuel_s
    };
    let light_tag = if v09.in_cave_light || gp.in_light { "IN LIGHT" } else { "DARKNESS" };
    let light_col = if v09.lantern_lit || v09.miner_hat_lit {
        [1.0, 0.88, 0.42, 1.0]
    } else if v09.in_cave_light || gp.in_light {
        [0.64, 0.94, 0.82, 1.0]
    } else {
        [1.0, 0.34, 0.28, 1.0]
    };
    push_text(
        out,
        &format!("LANTERN: {:.0}S [{}] | {}", active_fuel, lantern_state, light_tag),
        bx,
        167.0,
        1.24,
        vw,
        vh,
        light_col,
    );
    let fuel_frac = (active_fuel / 468.0).clamp(0.0, 1.0);
    push_rect(out, bx, 182.0, bar_w, 8.0, vw, vh, [0.14, 0.15, 0.18, 1.0]);
    push_rect(
        out,
        bx,
        182.0,
        bar_w * fuel_frac,
        8.0,
        vw,
        vh,
        if v09.lantern_lit { [1.0, 0.82, 0.28, 1.0] } else { [0.52, 0.62, 0.72, 1.0] },
    );

    let (quake_label, quake_col) = match v09.quake_phase {
        1 => ("QUAKE: RUMBLE!", [1.0, 0.78, 0.28, 1.0]),
        2 => ("QUAKE: QUAKING!", [1.0, 0.34, 0.24, 1.0]),
        _ => ("QUAKE: IDLE", [0.74, 0.82, 0.88, 1.0]),
    };
    push_text(
        out,
        &format!("{quake_label} | Q:{} DRP:{}", v09.quake_count, v09.quake_drops_spawned),
        bx,
        200.0,
        1.24,
        vw,
        vh,
        quake_col,
    );

    push_text(
        out,
        &format!("BULBS:{} | BATS ALIVE:{} KILLED:{}", v09.lightbulbs_picked, v09.bats_alive, v09.bats_killed),
        bx,
        222.0,
        1.22,
        vw,
        vh,
        [0.88, 0.94, 0.68, 1.0],
    );

    let (armor_text, armor_color) = armor_badge(gp.body_item, gp.body_uses);
    push_text(out, &armor_text, bx, 244.0, 1.22, vw, vh, armor_color);

    let ledger_col = if v09.duplicate_item_uids == 0 && v09.max_simultaneous_shards <= 1 && v09.rollback_errors == 0 {
        [0.44, 0.96, 0.66, 1.0]
    } else {
        [1.0, 0.28, 0.28, 1.0]
    };
    push_text(
        out,
        &format!(
            "ITEMS:{} | DUP:{} | HASH:{}",
            v09.item_count_total, v09.duplicate_item_uids, v09.item_conservation_hash_short
        ),
        bx,
        266.0,
        1.22,
        vw,
        vh,
        ledger_col,
    );
    push_text(
        out,
        &format!(
            "SHARDS:{} | MIG:{} | CHARLIE:{}",
            v09.max_simultaneous_shards, v09.migrations_completed, gp.charlie_hits
        ),
        bx,
        288.0,
        1.22,
        vw,
        vh,
        [0.72, 0.88, 0.98, 1.0],
    );
    let peer_str = if v09.peer_save_ack_ok {
        "PEER: SAVED V7 OK"
    } else if v09.peer_connected {
        "PEER: IPC LINKED"
    } else {
        "PEER: SYNCING"
    };
    push_text(
        out,
        &format!(
            "{peer_str} | BEAM:{}",
            if v09.sinkhole_beam_active { "ON" } else { "OFF" }
        ),
        bx,
        310.0,
        1.22,
        vw,
        vh,
        if v09.peer_connected { [0.54, 0.96, 0.72, 1.0] } else { [0.98, 0.78, 0.36, 1.0] },
    );
    push_text(
        out,
        &format!(
            "HND:{}({}) | HED:{}({})",
            item_code(gp.hands_item),
            gp.hands_uses,
            item_code(v09.head_item),
            v09.head_uses
        ),
        bx,
        332.0,
        1.22,
        vw,
        vh,
        [0.98, 0.86, 0.54, 1.0],
    );

    // 2. Top-Center Active Earthquake Alert Banner
    if v09.quake_phase >= 1 {
        let qbanner = if v09.quake_phase >= 2 {
            "EARTHQUAKE ACTIVE - FALLING CAVE DEBRIS!"
        } else {
            "EARTHQUAKE RUMBLE WARNING!"
        };
        let qw = qbanner.len() as f32 * 9.0 + 28.0;
        let qx = ((vw - qw) * 0.5).max(14.0);
        push_panel(out, qx, 96.0, qw, 30.0, vw, vh);
        push_text(out, qbanner, qx + 14.0, 106.0, 1.5, vw, vh, quake_col);
    }

    // 3. Reconnect Dual-Shard Schema v7 Banner
    if v09.reconnected_banner {
        let banner = "RECONNECTED - DUAL-SHARD SCHEMA V7 VERIFIED";
        let bw = banner.len() as f32 * 9.0 + 28.0;
        let rx = ((vw - bw) * 0.5).max(14.0);
        push_panel(out, rx, 146.0, bw, 32.0, vw, vh);
        push_text(out, banner, rx + 14.0, 156.0, 1.5, vw, vh, [0.36, 0.98, 0.62, 1.0]);
    }
}

fn v10_character_perk_badge(v10: &V10ParityHudState) -> (String, [f32; 4]) {
    match v10.character_id {
        1 => (
            format!("WILLOW [LIGHTER {:.0}S]", v10.lighter_fuel_s.max(0.0)),
            [1.0, 0.56, 0.28, 1.0],
        ),
        2 => {
            let form = match v10.wolfgang_form {
                2 => "MIGHTY",
                0 => "WIMPY",
                _ => "NORMAL",
            };
            (format!("WOLFGANG [{form}]"), [0.98, 0.80, 0.34, 1.0])
        }
        3 => {
            let tag = if v10.abigail_active {
                format!("ABIGAIL {:.0}HP", v10.abigail_hp.max(0.0))
            } else {
                "FLOWER".to_string()
            };
            (format!("WENDY [{tag}]"), [0.86, 0.74, 1.0, 1.0])
        }
        4 => (
            format!("WX-78 [GEARS:{}]", v10.wx78_gears_eaten),
            [0.52, 0.88, 1.0, 1.0],
        ),
        5 => (
            format!("WICKERBOTTOM [SCI-1/BOOK:{}]", v10.wickerbottom_book_uses),
            [0.78, 0.84, 1.0, 1.0],
        ),
        _ => (
            format!("WILSON [BEARD:{}D]", v10.beard_days),
            [0.98, 0.84, 0.48, 1.0],
        ),
    }
}

fn tech_tier_label(tier: u8) -> &'static str {
    match tier {
        3 => "MAGIC-1",
        2 => "SCI-2",
        1 => "SCI-1",
        _ => "TIER0",
    }
}

fn push_v10_overlays(
    out: &mut Vec<HudVertex>,
    gp: &GameplayHudState,
    v10: &V10ParityHudState,
    vw: f32,
    vh: f32,
) {
    let panel_w = 344.0;
    let panel_x = (vw - panel_w - 14.0).max(14.0);
    let top_y = 48.0;
    push_panel(out, panel_x, top_y, panel_w, 336.0, vw, vh);
    let bx = panel_x + 12.0;
    let bar_w = panel_w - 28.0;

    let (char_badge, char_col) = v10_character_perk_badge(v10);
    push_text(out, &char_badge, bx, top_y + 9.0, 1.42, vw, vh, char_col);

    push_bar(out, "HP", gp.hp, gp.max_hp, bx, top_y + 31.0, bar_w, vw, vh, [0.85, 0.20, 0.18, 1.0]);
    push_bar(out, "HUNGER", gp.hunger, gp.max_hunger, bx, top_y + 57.0, bar_w, vw, vh, [0.90, 0.60, 0.16, 1.0]);
    push_bar(out, "SANITY", gp.sanity, gp.max_sanity, bx, top_y + 83.0, bar_w, vw, vh, [0.36, 0.55, 0.94, 1.0]);

    push_text(
        out,
        &format!("DAY {} [{}] | CHARLIE: {}", gp.day_count, phase_name(gp.phase), gp.charlie_hits),
        bx,
        top_y + 111.0,
        1.25,
        vw,
        vh,
        if gp.charlie_hits == 0 { [0.68, 0.96, 0.76, 1.0] } else { [1.0, 0.25, 0.25, 1.0] },
    );

    let effective_tier = gp.tech_tier.max(v10.highest_tech_tier);
    let tier_col = match effective_tier {
        3 => [0.82, 0.58, 1.0, 1.0],
        2 => [0.46, 0.92, 1.0, 1.0],
        1 => [0.56, 0.96, 0.66, 1.0],
        _ => [0.78, 0.82, 0.86, 1.0],
    };
    push_text(
        out,
        &format!(
            "TECH: {} | PROTO: {}",
            tech_tier_label(effective_tier),
            v10.prototyped_mask_u64.count_ones()
        ),
        bx,
        top_y + 133.0,
        1.30,
        vw,
        vh,
        tier_col,
    );

    let lab2_col = if v10.has_researchlab2 { [0.42, 0.94, 1.0, 1.0] } else { [0.52, 0.56, 0.62, 0.85] };
    let lab4_col = if v10.has_researchlab4 { [0.82, 0.54, 1.0, 1.0] } else { [0.52, 0.56, 0.62, 0.85] };
    push_text(
        out,
        if v10.has_researchlab2 { "[LAB2: ALCHEMY ON]" } else { "[LAB2: ---]" },
        bx,
        top_y + 155.0,
        1.22,
        vw,
        vh,
        lab2_col,
    );
    push_text(
        out,
        if v10.has_researchlab4 { "[LAB4: MAGIC ON]" } else { "[LAB4: ---]" },
        bx + 158.0,
        top_y + 155.0,
        1.22,
        vw,
        vh,
        lab4_col,
    );

    let verified_chars = v10.characters_verified_mask.count_ones();
    push_text(
        out,
        &format!(
            "CHARS: {}/6 | FLUTE:{} | TENT-BLK:{}",
            verified_chars,
            if v10.panflute_used { "OK" } else { "--" },
            if v10.tent_blocked_wickerbottom { "OK" } else { "--" }
        ),
        bx,
        top_y + 177.0,
        1.20,
        vw,
        vh,
        if verified_chars >= 6 { [0.46, 0.98, 0.66, 1.0] } else { [0.96, 0.86, 0.52, 1.0] },
    );

    push_text(
        out,
        &format!("AUDIO EVTS: {} | ANIM TRANS: {}", v10.audio_events_emitted, v10.anim_state_transitions),
        bx,
        top_y + 199.0,
        1.22,
        vw,
        vh,
        [0.86, 0.94, 0.72, 1.0],
    );
    push_text(
        out,
        &format!(
            "MAP CHUNKS: {} | TILES: {}",
            v10.revealed_chunks_count,
            u32::from(v10.revealed_chunks_count) * 64
        ),
        bx,
        top_y + 221.0,
        1.22,
        vw,
        vh,
        [0.64, 0.88, 0.98, 1.0],
    );

    let (armor_text, armor_color) = armor_badge(gp.body_item, gp.body_uses);
    push_text(out, &armor_text, bx, top_y + 243.0, 1.22, vw, vh, armor_color);
    push_text(
        out,
        &format!(
            "HED:{} HND:{} BDY:{}",
            item_code(v10.head_item),
            item_code(gp.hands_item),
            item_code(gp.body_item)
        ),
        bx,
        top_y + 265.0,
        1.24,
        vw,
        vh,
        [0.98, 0.86, 0.54, 1.0],
    );
    push_text(
        out,
        if v10.show_minimap { "[M] MINIMAP: ON" } else { "[M] MINIMAP: OFF" },
        bx,
        top_y + 287.0,
        1.20,
        vw,
        vh,
        [0.74, 0.84, 0.92, 0.95],
    );

    // Live multi-biome fog-of-war minimap widget (bottom-left above hotbar)
    if v10.show_minimap && !v10.minimap_vertices.is_empty() {
        out.extend_from_slice(&v10.minimap_vertices);
        push_text(
            out,
            &format!("MINIMAP 128X128 | CHUNKS:{}", v10.revealed_chunks_count),
            18.0,
            416.0,
            1.15,
            vw,
            vh,
            [0.92, 0.86, 0.64, 1.0],
        );
    }

    if v10.reconnected_banner {
        let banner = "RECONNECTED - SCHEMA V8 DIGEST VERIFIED";
        let bw = banner.len() as f32 * 9.0 + 28.0;
        let rx = ((vw - bw) * 0.5).max(14.0);
        push_panel(out, rx, 108.0, bw, 32.0, vw, vh);
        push_text(out, banner, rx + 14.0, 118.0, 1.5, vw, vh, [0.36, 0.98, 0.62, 1.0]);
    }
}

fn push_gameplay_hud(out: &mut Vec<HudVertex>, gp: &GameplayHudState, vw: f32, vh: f32) {
    let (armor_text, armor_color) = armor_badge(gp.body_item, gp.body_uses);
    if let Some(v10) = &gp.v10 {
        push_v10_overlays(out, gp, v10, vw, vh);
    } else if let Some(v09) = &gp.v09 {
        push_v09_overlays(out, gp, v09, vw, vh);
    } else if let Some(v08) = &gp.v08 {
        push_v08_overlays(out, gp, v08, vw, vh);
    } else if let Some(v07) = &gp.v07 {
        push_v07_overlays(out, gp, v07, vw, vh);
    } else {
        let panel_w = 266.0;
        let panel_x = (vw - panel_w - 14.0).max(14.0);
        push_panel(out, panel_x, 14.0, panel_w, 190.0, vw, vh);
        push_text(out, "SURVIVAL V0.6", panel_x + 12.0, 24.0, 1.75, vw, vh, [0.98, 0.84, 0.48, 1.0]);
        let bx = panel_x + 12.0;
        push_bar(out, "HP", gp.hp, gp.max_hp, bx, 46.0, 236.0, vw, vh, [0.85, 0.20, 0.18, 1.0]);
        push_bar(out, "HUNGER", gp.hunger, gp.max_hunger, bx, 72.0, 236.0, vw, vh, [0.90, 0.60, 0.16, 1.0]);
        push_bar(out, "SANITY", gp.sanity, gp.max_sanity, bx, 98.0, 236.0, vw, vh, [0.36, 0.55, 0.94, 1.0]);
        push_text(out, &format!("DAY {} [{}]", gp.day_count, phase_name(gp.phase)), bx, 126.0, 1.4, vw, vh, [0.94, 0.88, 0.66, 1.0]);
        push_rect(out, bx + 114.0, 128.0, 122.0, 6.0, vw, vh, [0.12, 0.13, 0.14, 1.0]);
        push_rect(out, bx + 114.0, 128.0, 122.0 * gp.phase_progress.clamp(0.0, 1.0), 6.0, vw, vh, [0.98, 0.72, 0.30, 1.0]);

        push_text(out, &armor_text, bx, 148.0, 1.35, vw, vh, armor_color);

        let tech_str = if gp.tech_tier >= 1 { "SCI-1" } else { "NONE" };
        let tech_color = if gp.tech_tier >= 1 { [0.45, 0.90, 1.0, 1.0] } else { [0.76, 0.80, 0.86, 0.95] };
        push_text(
            out,
            &format!("TECH:{} | KILLS:{} | CH:{}", tech_str, gp.kills, gp.charlie_hits),
            bx,
            169.0,
            1.3,
            vw,
            vh,
            tech_color,
        );

        let has_cookpot_info = gp.cookpot_slots.iter().any(|&s| s != 0)
            || gp.cookpot_progress_u8 > 0
            || gp.cookpot_result != 0;
        if has_cookpot_info {
            let cy = 212.0;
            push_panel(out, panel_x, cy, panel_w, 74.0, vw, vh);
            let status = if gp.cookpot_result != 0 {
                format!("COOKPOT READY: {}", item_code(gp.cookpot_result))
            } else if gp.cookpot_progress_u8 > 0 {
                let pct = (gp.cookpot_progress_u8 as u32 * 100) / 255;
                format!("COOKPOT COOKING {}%", pct)
            } else {
                "COOKPOT SLOTS".to_string()
            };
            let hdr_col = if gp.cookpot_result != 0 { [0.40, 0.98, 0.56, 1.0] } else { [0.98, 0.82, 0.44, 1.0] };
            push_text(out, &status, bx, cy + 9.0, 1.35, vw, vh, hdr_col);
            for (i, &code) in gp.cookpot_slots.iter().enumerate() {
                let sx = bx + i as f32 * 58.0;
                push_rect(out, sx, cy + 28.0, 52.0, 22.0, vw, vh, [0.10, 0.12, 0.16, 0.95]);
                push_text(out, item_code(code), sx + 10.0, cy + 34.0, 1.25, vw, vh, [0.95, 0.92, 0.76, 1.0]);
            }
            let frac = gp.cookpot_progress_u8 as f32 / 255.0;
            push_rect(out, bx, cy + 56.0, 236.0, 7.0, vw, vh, [0.14, 0.16, 0.18, 1.0]);
            push_rect(out, bx, cy + 56.0, 236.0 * frac, 7.0, vw, vh, [0.96, 0.62, 0.22, 1.0]);
        }
    }

    push_panel(out, 14.0, 108.0, 286.0, 162.0, vw, vh);
    let effective_tier = gp
        .v10
        .as_ref()
        .map_or(gp.tech_tier, |v| gp.tech_tier.max(v.highest_tech_tier));
    let tech_tag = match effective_tier {
        3 => "CRAFT [MAGIC-1]",
        2 => "CRAFT [SCI-2]",
        1 => "CRAFT [SCI-1]",
        _ => "CRAFT [TIER0]",
    };
    push_text(out, tech_tag, 24.0, 117.0, 1.55, vw, vh, [0.98, 0.84, 0.48, 1.0]);
    let craft_col = |bit: u16| {
        if gp.craftable_mask & bit != 0 {
            [0.40, 0.96, 0.56, 1.0]
        } else {
            [0.72, 0.75, 0.78, 0.85]
        }
    };
    push_text(out, "[Z] AXE", 24.0, 138.0, 1.25, vw, vh, craft_col(1 << 0));
    push_text(out, "[X] CAMPFIRE", 148.0, 138.0, 1.25, vw, vh, craft_col(1 << 1));
    push_text(out, "[C] PICKAXE", 24.0, 156.0, 1.25, vw, vh, craft_col(1 << 2));
    push_text(out, "[R] TORCH", 148.0, 156.0, 1.25, vw, vh, craft_col(1 << 3));
    push_text(out, "[Y] ARMORGR", 24.0, 174.0, 1.25, vw, vh, craft_col(1 << 4));
    push_text(out, "[V] SCI-LAB", 148.0, 174.0, 1.25, vw, vh, craft_col(1 << 5));
    push_text(out, "[B] FIREPIT", 24.0, 192.0, 1.25, vw, vh, craft_col(1 << 6));
    push_text(out, "[G] ROPE", 148.0, 192.0, 1.25, vw, vh, craft_col(1 << 7));
    push_text(out, "[N] BOARDS", 24.0, 210.0, 1.25, vw, vh, craft_col(1 << 8));
    push_text(out, "[K] CUTSTONE", 148.0, 210.0, 1.25, vw, vh, craft_col(1 << 9));
    push_text(out, "[H] SPEAR", 24.0, 228.0, 1.25, vw, vh, craft_col(1 << 10));
    push_text(out, "[J] ARMORWD", 148.0, 228.0, 1.25, vw, vh, craft_col(1 << 11));
    push_text(out, "[L] COOKPOT", 24.0, 246.0, 1.25, vw, vh, craft_col(1 << 12));

    let slot_w = 44.0;
    let gap = 3.0;
    let equip_w = 90.0;
    let head_extra = if gp.v07.is_some() || gp.v09.is_some() || gp.v10.is_some() { equip_w + 4.0 } else { 0.0 };
    let total_w = 15.0 * slot_w + 14.0 * gap + 6.0 + head_extra + equip_w + 4.0 + equip_w;
    let start_x = ((vw - total_w) * 0.5).max(8.0);
    let y = vh - 72.0;
    for (index, (kind, count)) in gp.slots.iter().copied().enumerate() {
        let x = start_x + index as f32 * (slot_w + gap);
        push_panel(out, x, y, slot_w, 56.0, vw, vh);
        push_text(out, &format!("{}", index + 1), x + 4.0, y + 5.0, 1.0, vw, vh, [0.72, 0.76, 0.82, 1.0]);
        if kind != 0 {
            push_text(out, item_code(kind), x + 5.0, y + 23.0, 1.2, vw, vh, [0.96, 0.91, 0.75, 1.0]);
            push_text(out, &format!("{}", count), x + 25.0, y + 39.0, 1.0, vw, vh, [0.90, 0.94, 0.98, 1.0]);
        }
    }
    let mut eq_x = start_x + 15.0 * (slot_w + gap) + 3.0;
    if let Some(v10) = &gp.v10 {
        push_panel(out, eq_x, y, equip_w, 56.0, vw, vh);
        push_text(out, &format!("HED:{}", item_code(v10.head_item)), eq_x + 6.0, y + 11.0, 1.25, vw, vh, [0.58, 0.88, 1.0, 1.0]);
        push_text(out, &format!("USE {}", v10.head_uses), eq_x + 6.0, y + 34.0, 1.2, vw, vh, [0.91, 0.93, 0.97, 1.0]);
        eq_x += equip_w + 4.0;
    } else if let Some(v07) = &gp.v07 {
        push_panel(out, eq_x, y, equip_w, 56.0, vw, vh);
        push_text(out, &format!("HED:{}", item_code(v07.head_item)), eq_x + 6.0, y + 11.0, 1.25, vw, vh, [0.58, 0.88, 1.0, 1.0]);
        push_text(out, &format!("USE {}", v07.head_uses), eq_x + 6.0, y + 34.0, 1.2, vw, vh, [0.91, 0.93, 0.97, 1.0]);
        eq_x += equip_w + 4.0;
    } else if let Some(v09) = &gp.v09 {
        push_panel(out, eq_x, y, equip_w, 56.0, vw, vh);
        push_text(out, &format!("HED:{}", item_code(v09.head_item)), eq_x + 6.0, y + 11.0, 1.25, vw, vh, [0.58, 0.88, 1.0, 1.0]);
        push_text(out, &format!("USE {}", v09.head_uses), eq_x + 6.0, y + 34.0, 1.2, vw, vh, [0.91, 0.93, 0.97, 1.0]);
        eq_x += equip_w + 4.0;
    }
    let hands_x = eq_x;
    push_panel(out, hands_x, y, equip_w, 56.0, vw, vh);
    push_text(out, &format!("HND:{}", item_code(gp.hands_item)), hands_x + 6.0, y + 11.0, 1.25, vw, vh, [0.98, 0.84, 0.48, 1.0]);
    push_text(out, &format!("USE {}", gp.hands_uses), hands_x + 6.0, y + 34.0, 1.2, vw, vh, [0.91, 0.93, 0.97, 1.0]);

    let body_x = hands_x + equip_w + 4.0;
    push_panel(out, body_x, y, equip_w, 56.0, vw, vh);
    push_text(out, &format!("BDY:{}", item_code(gp.body_item)), body_x + 6.0, y + 11.0, 1.25, vw, vh, armor_color);
    push_text(out, &format!("DUR {}", gp.body_uses), body_x + 6.0, y + 34.0, 1.2, vw, vh, [0.91, 0.93, 0.97, 1.0]);

    let prompt = match gp.prompt_kind {
        1 => "[SPACE] PICK SAPLING",
        2 => "[SPACE] PICK GRASS",
        3 => "[SPACE] PICK BERRIES",
        4 => "[SPACE] PICKUP ITEM",
        5 => "[SPACE] CHOP EVERGREEN",
        6 => "[NEED AXE TO CHOP]",
        7 => "[SPACE] REFUEL FIRE",
        8 => "[SPACE] MINE BOULDER",
        9 => "[NEED PICKAXE TO MINE]",
        10 => "[SPACE] HARVEST COOKPOT",
        13 => "[SPACE] HAUNT TOUCH STONE",
        15 => "[SPACE] ENTER CAVE SINKHOLE",
        16 => "[SPACE] EXIT CAVE TO FOREST",
        17 => "[SPACE] PICK LIGHTBULB",
        18 => "[SPACE] MINE CAVE-IN BOULDER",
        _ => "",
    };
    if !prompt.is_empty() {
        let width = prompt.len() as f32 * 9.0 + 28.0;
        let x = ((vw - width) * 0.5).max(10.0);
        let py = vh - 110.0;
        push_panel(out, x, py, width, 27.0, vw, vh);
        push_text(out, prompt, x + 14.0, py + 9.0, 1.45, vw, vh, [0.98, 0.94, 0.78, 1.0]);
    }
    if gp.charlie_warning {
        let warning = "CHARLIE IN THE DARK!";
        let width = warning.len() as f32 * 12.0 + 30.0;
        let x = ((vw - width) * 0.5).max(10.0);
        push_panel(out, x, 176.0, width, 37.0, vw, vh);
        push_text(out, warning, x + 15.0, 190.0, 2.0, vw, vh, [1.0, 0.12, 0.10, 1.0]);
    }
}

pub fn build_phase2_banner_vertices(
    lines: &[String],
    viewport_w: u32,
    viewport_h: u32,
) -> Vec<HudVertex> {
    if lines.is_empty() {
        return Vec::new();
    }
    let vw = viewport_w.max(1) as f32;
    let vh = viewport_h.max(1) as f32;
    let mut out = Vec::with_capacity(lines.len() * 180);
    // Keep banner cleanly centered between the left crafting sidebar and right vitals cluster.
    let left_edge = 330.0f32.min(vw * 0.42) + 12.0;
    let right_edge = (vw - 248.0).max(left_edge + 200.0);
    let avail_w = (right_edge - left_edge).max(160.0);
    let max_chars = lines.iter().map(|s| s.len()).max().unwrap_or(1) as f32;
    let fit_scale = ((avail_w - 24.0) / (max_chars * 6.0)).clamp(0.85, 1.3);
    let w = (max_chars * 6.0 * fit_scale + 24.0).min(avail_w);
    let row_h = (11.0 * fit_scale).max(13.0);
    let h = lines.len() as f32 * row_h + 16.0;
    let x = left_edge + (avail_w - w) * 0.5;
    let y = 28.0;
    push_panel(&mut out, x, y, w, h, vw, vh);
    for (i, line) in lines.iter().enumerate() {
        let color = if i == 0 {
            [0.98, 0.84, 0.44, 1.0]
        } else {
            [0.92, 0.94, 0.90, 1.0]
        };
        push_text(&mut out, line, x + 12.0, y + 8.0 + i as f32 * row_h, fit_scale, vw, vh, color);
    }
    out
}

pub fn build_hud_vertices(stats: &HudStats, viewport_w: u32, viewport_h: u32) -> Vec<HudVertex> {
    let vw = viewport_w.max(1) as f32;
    let vh = viewport_h.max(1) as f32;
    let mut out = Vec::with_capacity(6144);

    let safe_label: String = stats.world_label.chars().map(|c| if c.is_ascii() { c } else { '_' }).take(28).collect();
    let engine_ver = if stats.gameplay.as_ref().is_some_and(|g| g.v10.is_some()) {
        "V1.0"
    } else if stats.gameplay.as_ref().is_some_and(|g| g.v09.is_some()) {
        "V0.9"
    } else if stats.gameplay.as_ref().is_some_and(|g| g.v08.is_some()) {
        "V0.8"
    } else if stats.gameplay.as_ref().is_some_and(|g| g.v07.is_some()) {
        "V0.7"
    } else if stats.gameplay.is_some() {
        "V0.6"
    } else {
        "V0.4"
    };
    let line1 = format!("OPENDST {} ENGINE | {}", engine_ver, safe_label);
    let line2 = format!(
        "FPS: {:5.1} (1%LOW: {:5.1}) | {:4.2}MS | DC: {} | TRIS: {:.1}K",
        stats.fps,
        stats.p1_low_fps,
        stats.frame_ms,
        stats.draw_calls,
        stats.triangles as f32 / 1000.0
    );
    let line3 = format!(
        "ENTS: {}/{} | CAM: {:.0}DEG Z:{:.0} | TIME: {} | [WASD/SPACE/F/1-9/F5]",
        stats.visible_entities,
        stats.total_entities,
        stats.heading_deg.rem_euclid(360.0),
        stats.zoom,
        stats.time_of_day.label_ascii()
    );

    let scale = 2.0;
    let max_chars = line1.len().max(line2.len()).max(line3.len()) as f32;
    let pad_x = 14.0;
    let pad_y = 10.0;
    let box_w = (max_chars * 6.0 * scale + pad_x * 2.0).min(vw - 24.0);
    let box_h = pad_y * 2.0 + 3.0 * 18.0 + 4.0;
    let bx = 14.0;
    let by = 14.0;

    // Dark frosted backdrop + hairline gold border
    push_rect(&mut out, bx, by, box_w, box_h, vw, vh, [0.05, 0.07, 0.10, 0.80]);
    let border = [0.85, 0.72, 0.42, 0.65];
    push_rect(&mut out, bx, by, box_w, 1.5, vw, vh, border);
    push_rect(&mut out, bx, by + box_h - 1.5, box_w, 1.5, vw, vh, border);
    push_rect(&mut out, bx, by, 1.5, box_h, vw, vh, border);
    push_rect(&mut out, bx + box_w - 1.5, by, 1.5, box_h, vw, vh, border);

    push_text(&mut out, &line1, bx + pad_x, by + pad_y, scale, vw, vh, [0.98, 0.84, 0.48, 1.0]);
    push_text(&mut out, &line2, bx + pad_x, by + pad_y + 19.0, scale, vw, vh, [0.58, 0.96, 0.78, 1.0]);
    push_text(&mut out, &line3, bx + pad_x, by + pad_y + 38.0, scale, vw, vh, [0.84, 0.89, 0.96, 0.95]);
    if let Some(gameplay) = &stats.gameplay {
        push_gameplay_hud(&mut out, gameplay, vw, vh);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::TimeOfDay;

    #[test]
    fn hud_generates_nonempty_ndc_triangles() {
        let stats = HudStats {
            fps: 240.0,
            p1_low_fps: 190.5,
            frame_ms: 4.16,
            visible_entities: 320,
            total_entities: 18368,
            draw_calls: 24,
            triangles: 15400,
            heading_deg: 45.0,
            zoom: 24.0,
            time_of_day: TimeOfDay::Day,
            world_label: "CLUSTER_1".into(),
            gameplay: None,
        };
        let verts = build_hud_vertices(&stats, 1280, 720);
        assert!(!verts.is_empty());
        assert_eq!(verts.len() % 3, 0);
        assert!(verts.iter().all(|v| (-1.01..=1.01).contains(&v.pos[0]) && (-1.01..=1.01).contains(&v.pos[1])));
    }
}
