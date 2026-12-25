use bytemuck::{Pod, Zeroable};

use crate::types::{HudStats, SurvivalHudData};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct HudVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
}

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

pub fn build_hud_vertices(stats: &HudStats, viewport_w: u32, viewport_h: u32) -> Vec<HudVertex> {
    let vw = viewport_w.max(1) as f32;
    let vh = viewport_h.max(1) as f32;
    let mut out = Vec::with_capacity(4096);

    let safe_label: String = stats.world_label.chars().map(|c| if c.is_ascii() { c } else { '_' }).take(28).collect();
    let line1 = format!("OPENDST V0.2 RUST+WGPU | {}", safe_label);
    let line2 = format!(
        "FPS: {:5.1} (1%LOW: {:5.1}) | {:4.2}MS | DC: {} | TRIS: {:.1}K",
        stats.fps,
        stats.p1_low_fps,
        stats.frame_ms,
        stats.draw_calls,
        stats.triangles as f32 / 1000.0
    );
    let line3 = format!(
        "ENTS: {}/{} | CAM: {:.0}DEG Z:{:.0} | TIME: {} | [WASD/QE/WHEEL/T/M/F12]",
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
    out
}

fn safe_ascii_upper(text: &str, max_chars: usize) -> String {
    text.chars()
        .map(|ch| if ch.is_ascii() { ch.to_ascii_uppercase() } else { '_' })
        .take(max_chars)
        .collect()
}

fn safe_ratio(value: f32, max_value: f32) -> f32 {
    if value.is_finite() && max_value.is_finite() && max_value > 0.0 {
        (value / max_value).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn push_progress_bar(
    out: &mut Vec<HudVertex>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pct: f32,
    color: [f32; 4],
    vw: f32,
    vh: f32,
) {
    push_rect(out, x, y, w, h, vw, vh, [0.10, 0.12, 0.15, 0.95]);
    let fill_w = w * pct.clamp(0.0, 1.0);
    if fill_w > 0.0 {
        push_rect(out, x, y, fill_w, h, vw, vh, color);
    }
}

fn short_item_name(name: &str) -> String {
    let up = name.trim().to_ascii_uppercase();
    let mapped = match up.as_str() {
        "CUTGRASS" => "GRASS",
        "MONSTERMEAT" => "M.MEAT",
        "GOLDNUGGET" => "GOLD",
        "MEATBALLS" => "MEATBAL",
        "PIEROGI" => "PIEROGI",
        "BERRIES" => "BERRIES",
        "LOGSUIT" => "LOGSUIT",
        "RESEARCHLAB" => "SCIENCE",
        _ => "",
    };
    let mut short = if !mapped.is_empty() {
        mapped.to_string()
    } else {
        safe_ascii_upper(name.trim(), 7)
    };
    if short.is_empty() {
        short.push_str("EMPTY");
    } else if short.len() < 4 {
        short.extend(std::iter::repeat(' ').take(4 - short.len()));
    }
    short
}

/// Builds the legacy performance panel plus the playable DST survival HUD.
///
/// This remains separate from `HudStats` so existing callers and struct literals
/// continue to compile unchanged.
pub fn build_survival_hud_vertices(
    stats: &HudStats,
    survival: &SurvivalHudData,
    viewport_w: u32,
    viewport_h: u32,
) -> Vec<HudVertex> {
    let mut out = build_hud_vertices(stats, viewport_w, viewport_h);
    let vw = viewport_w.max(1) as f32;
    let vh = viewport_h.max(1) as f32;

    // Right-side compact survival card.
    let panel_w = (vw - 28.0).max(1.0).min(344.0);
    let panel_h = 166.0;
    let bx = (vw - panel_w - 14.0).max(0.0);
    let by = 14.0;
    push_rect(&mut out, bx, by, panel_w, panel_h, vw, vh, [0.035, 0.045, 0.065, 0.88]);
    let border = [0.88, 0.72, 0.38, 0.78];
    push_rect(&mut out, bx, by, panel_w, 1.5, vw, vh, border);
    push_rect(&mut out, bx, by + panel_h - 1.5, panel_w, 1.5, vw, vh, border);
    push_rect(&mut out, bx, by, 1.5, panel_h, vw, vh, border);
    push_rect(&mut out, bx + panel_w - 1.5, by, 1.5, panel_h, vw, vh, border);

    let season = safe_ascii_upper(&survival.season_label, 10);
    let phase = safe_ascii_upper(&survival.phase_label, 8);
    let header = format!("DAY {} | {} | {}", survival.day_num, season, phase);
    push_text(&mut out, &header, bx + 11.0, by + 9.0, 1.35, vw, vh, [0.98, 0.88, 0.65, 1.0]);
    let clock_color = match phase.as_str() {
        "DUSK" => [0.97, 0.35, 0.15, 1.0],
        "NIGHT" => [0.28, 0.42, 0.84, 1.0],
        _ => [1.0, 0.78, 0.22, 1.0],
    };
    push_progress_bar(
        &mut out,
        bx + 11.0,
        by + 25.0,
        (panel_w - 22.0).max(1.0),
        7.0,
        safe_ratio(survival.clock_pct, 1.0),
        clock_color,
        vw,
        vh,
    );

    let row_label_x = bx + 11.0;
    let value_x = bx + 70.0;
    let bar_x = bx + 138.0;
    let bar_w = (panel_w - 151.0).max(4.0);
    let row_y = by + 39.0;
    let text_scale = 1.25;
    let stat_rows = [
        ("HP", survival.hp, survival.max_hp, [0.90, 0.12, 0.16, 1.0]),
        ("HUNGER", survival.hunger, survival.max_hunger, [1.0, 0.66, 0.13, 1.0]),
        ("SANITY", survival.sanity, survival.max_sanity, [0.52, 0.43, 0.96, 1.0]),
    ];
    for (index, (label, value, max_value, color)) in stat_rows.iter().enumerate() {
        let y = row_y + index as f32 * 18.0;
        let shown_value = if value.is_finite() { value.max(0.0) } else { 0.0 };
        let shown_max = if max_value.is_finite() { max_value.max(0.0) } else { 0.0 };
        push_text(&mut out, label, row_label_x, y, text_scale, vw, vh, [0.88, 0.91, 0.96, 1.0]);
        push_text(
            &mut out,
            &format!("{:3.0}/{:3.0}", shown_value, shown_max),
            value_x,
            y,
            text_scale,
            vw,
            vh,
            [0.78, 0.83, 0.90, 0.95],
        );
        push_progress_bar(
            &mut out,
            bar_x,
            y + 2.0,
            bar_w,
            8.0,
            safe_ratio(*value, *max_value),
            *color,
            vw,
            vh,
        );
    }

    let temperature = if survival.temperature_c.is_finite() { survival.temperature_c } else { 0.0 };
    let temp_color = if temperature < 5.0 {
        [0.35, 0.78, 1.0, 1.0]
    } else if temperature > 35.0 {
        [1.0, 0.35, 0.11, 1.0]
    } else {
        [0.20, 0.88, 0.68, 1.0]
    };
    let temp_y = row_y + 3.0 * 18.0;
    push_text(&mut out, "TEMP", row_label_x, temp_y, text_scale, vw, vh, [0.88, 0.91, 0.96, 1.0]);
    push_text(
        &mut out,
        &format!("{:4.1}C", temperature),
        value_x,
        temp_y,
        text_scale,
        vw,
        vh,
        [0.78, 0.83, 0.90, 0.95],
    );
    push_progress_bar(
        &mut out,
        bar_x,
        temp_y + 2.0,
        bar_w,
        8.0,
        ((temperature + 20.0) / 70.0).clamp(0.0, 1.0),
        temp_color,
        vw,
        vh,
    );

    let net_status = safe_ascii_upper(&survival.net_status, 18);
    let mods_line = format!("MODS: {} | NET: {}", survival.active_mods_count, net_status);
    push_text(&mut out, &mods_line, bx + 11.0, by + 123.0, 1.15, vw, vh, [0.69, 0.85, 0.95, 1.0]);
    let action_hint = safe_ascii_upper(&survival.action_hint, 24);
    if !action_hint.is_empty() {
        push_text(
            &mut out,
            &format!("ACTION: {}", action_hint),
            bx + 11.0,
            by + 140.0,
            1.05,
            vw,
            vh,
            [0.91, 0.76, 0.50, 0.95],
        );
    }

    // Nine centered inventory slots and the compact keyboard hint strip.
    let hotbar_w = (vw - 28.0).max(1.0).min(724.0);
    let gap = 5.0;
    let slot_w = ((hotbar_w - gap * 8.0) / 9.0).max(1.0);
    let slot_h = 60.0;
    let hotbar_x = (vw - hotbar_w) * 0.5;
    let hotbar_y = (vh - 98.0).max(0.0);
    for index in 0..9 {
        let slot_x = hotbar_x + index as f32 * (slot_w + gap);
        let slot_y = hotbar_y;
        let slot = survival.hotbar_slots.get(index);
        let (item_name, count) = slot.map(|(name, count)| (name.as_str(), *count)).unwrap_or(("", 0));
        let hand_equipped = survival
            .equipped_hand
            .as_deref()
            .map(|equipped| !item_name.is_empty() && equipped.eq_ignore_ascii_case(item_name))
            .unwrap_or(false);
        let body_equipped = survival
            .equipped_body
            .as_deref()
            .map(|equipped| !item_name.is_empty() && equipped.eq_ignore_ascii_case(item_name))
            .unwrap_or(false);
        let equipped = hand_equipped || body_equipped;
        let slot_border = if equipped { [1.0, 0.77, 0.27, 0.98] } else { [0.68, 0.61, 0.46, 0.62] };
        let slot_bg = if equipped { [0.18, 0.13, 0.055, 0.90] } else { [0.035, 0.045, 0.065, 0.86] };
        push_rect(&mut out, slot_x, slot_y, slot_w, slot_h, vw, vh, slot_bg);
        push_rect(&mut out, slot_x, slot_y, slot_w, 1.2, vw, vh, slot_border);
        push_rect(&mut out, slot_x, slot_y + slot_h - 1.2, slot_w, 1.2, vw, vh, slot_border);
        push_rect(&mut out, slot_x, slot_y, 1.2, slot_h, vw, vh, slot_border);
        push_rect(&mut out, slot_x + slot_w - 1.2, slot_y, 1.2, slot_h, vw, vh, slot_border);
        push_text(&mut out, &format!("{}", index + 1), slot_x + 5.0, slot_y + 4.0, 0.9, vw, vh, [0.68, 0.72, 0.78, 0.9]);
        if hand_equipped {
            push_text(&mut out, "H:", slot_x + slot_w - 23.0, slot_y + 4.0, 0.9, vw, vh, [1.0, 0.82, 0.35, 1.0]);
        }
        if body_equipped {
            let marker_x = if hand_equipped { slot_x + slot_w - 42.0 } else { slot_x + slot_w - 23.0 };
            push_text(&mut out, "B:", marker_x, slot_y + 4.0, 0.9, vw, vh, [0.73, 0.84, 1.0, 1.0]);
        }
        let item_label = short_item_name(item_name);
        let label_scale = 1.15;
        let label_w = item_label.len() as f32 * 6.0 * label_scale;
        push_text(
            &mut out,
            &item_label,
            slot_x + ((slot_w - label_w) * 0.5).max(2.0),
            slot_y + 20.0,
            label_scale,
            vw,
            vh,
            [0.94, 0.92, 0.84, 1.0],
        );
        let count_label = format!("X{}", count);
        let count_w = count_label.len() as f32 * 6.0 * 1.0;
        push_text(
            &mut out,
            &count_label,
            slot_x + ((slot_w - count_w) * 0.5).max(2.0),
            slot_y + 42.0,
            1.0,
            vw,
            vh,
            [0.78, 0.84, 0.78, 0.95],
        );
    }

    let controls = "[WASD]MOVE [SPACE]ACT [F]ATK [Z]AXE [X]PICK [V]TORCH [G]FIRE [H]SPEAR [J]POT [F5/F9]SAVE";
    let control_scale = ((vw - 28.0).max(1.0) / (controls.len() as f32 * 6.0)).min(1.2).max(0.55);
    let control_w = controls.len() as f32 * 6.0 * control_scale;
    let control_x = ((vw - control_w) * 0.5).max(0.0);
    let control_y = (vh - 27.0).max(0.0);
    push_rect(&mut out, control_x - 8.0, control_y - 4.0, control_w + 16.0, 21.0, vw, vh, [0.035, 0.045, 0.065, 0.86]);
    push_text(&mut out, controls, control_x, control_y, control_scale, vw, vh, [0.91, 0.88, 0.76, 1.0]);

    if survival.charlie_danger_pct > 0.25 || survival.hp < 35.0 {
        let edge_color = [0.95, 0.035, 0.025, 1.0];
        for layer in 0..8 {
            let inset = layer as f32 * 5.0;
            let alpha = 0.24 * (1.0 - layer as f32 / 8.0);
            let color = [edge_color[0], edge_color[1], edge_color[2], alpha];
            push_rect(&mut out, inset, inset, (vw - inset * 2.0).max(0.0), 5.0, vw, vh, color);
            push_rect(&mut out, inset, (vh - inset - 5.0).max(0.0), (vw - inset * 2.0).max(0.0), 5.0, vw, vh, color);
            push_rect(&mut out, inset, inset, 5.0, (vh - inset * 2.0).max(0.0), vw, vh, color);
            push_rect(&mut out, (vw - inset - 5.0).max(0.0), inset, 5.0, (vh - inset * 2.0).max(0.0), vw, vh, color);
        }
        let warning = "DANGER: CHARLIE";
        let warning_scale = 2.0;
        let warning_w = warning.len() as f32 * 6.0 * warning_scale;
        let warning_x = ((vw - warning_w) * 0.5).max(0.0);
        push_rect(&mut out, warning_x - 10.0, 108.0, warning_w + 20.0, 28.0, vw, vh, [0.24, 0.025, 0.02, 0.90]);
        push_text(&mut out, warning, warning_x, 114.0, warning_scale, vw, vh, [1.0, 0.34, 0.24, 1.0]);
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
        };
        let verts = build_hud_vertices(&stats, 1280, 720);
        assert!(!verts.is_empty());
        assert_eq!(verts.len() % 3, 0);
        assert!(verts.iter().all(|v| (-1.01..=1.01).contains(&v.pos[0]) && (-1.01..=1.01).contains(&v.pos[1])));
    }

    #[test]
    fn survival_hud_adds_status_slots_and_warning() {
        let stats = HudStats {
            fps: 60.0,
            p1_low_fps: 45.0,
            frame_ms: 16.6,
            visible_entities: 8,
            total_entities: 12,
            draw_calls: 4,
            triangles: 800,
            heading_deg: 0.0,
            zoom: 20.0,
            time_of_day: TimeOfDay::Night,
            world_label: "TEST".into(),
        };
        let survival = SurvivalHudData {
            hp: 30.0,
            max_hp: 150.0,
            hunger: 100.0,
            max_hunger: 150.0,
            sanity: 90.0,
            max_sanity: 200.0,
            temperature_c: 4.0,
            day_num: 12,
            season_label: "AUTUMN".into(),
            phase_label: "NIGHT".into(),
            clock_pct: 0.6,
            charlie_danger_pct: 0.4,
            equipped_hand: Some("axe".into()),
            equipped_body: None,
            hotbar_slots: vec![("axe".into(), 1), ("log".into(), 4)],
            active_mods_count: 2,
            net_status: "SOLO".into(),
            action_hint: "AXE CHOP".into(),
        };
        let verts = build_survival_hud_vertices(&stats, &survival, 1280, 720);
        assert!(verts.len() > build_hud_vertices(&stats, 1280, 720).len());
        assert_eq!(verts.len() % 3, 0);
        assert!(verts.iter().all(|v| (-1.01..=1.01).contains(&v.pos[0]) && (-1.01..=1.01).contains(&v.pos[1])));
    }
}
