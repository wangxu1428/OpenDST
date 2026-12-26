use glam::{Vec3, Vec4};
use opendst_sim::survival::CraftRecipe;

use crate::camera::DstCamera;

const DRAG_THRESHOLD_SQUARED: f32 = 25.0;
const RAY_EPSILON: f32 = 1.0e-6;

/// A point on the ground plane, in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoveWaypoint {
    pub x: f32,
    pub z: f32,
    pub stop_dist: f32,
}

impl MoveWaypoint {
    pub const fn new(x: f32, z: f32) -> Self {
        Self {
            x,
            z,
            stop_dist: 0.0,
        }
    }

    pub const fn with_stop_dist(x: f32, z: f32, stop_dist: f32) -> Self {
        Self { x, z, stop_dist }
    }

    pub const fn as_tuple(self) -> (f32, f32) {
        (self.x, self.z)
    }
}

/// A source slot for a drag operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragPayload {
    InventorySlot(u8),
    EquipSlot(u8),
    ContainerSlot(u8),
}

/// The active position and validity of a building placement.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacementGhost {
    pub recipe_code: u8,
    pub world_x: f32,
    pub world_z: f32,
    pub valid: bool,
    pub reason: Option<String>,
}

/// Categories used to select an entity under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickableKind {
    Hostile,
    Interactable,
    Harvestable,
    Pickup,
}

/// Context action used for a right click on an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextAction {
    Inspect,
    Cook,
    CookInPot,
    OpenContainer,
    FuelFire,
    Revive,
    EnterCave,
}

/// A screen-space rectangle, with pixel coordinates from the top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenBounds {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl ScreenBounds {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        self.left.is_finite()
            && self.top.is_finite()
            && self.right.is_finite()
            && self.bottom.is_finite()
            && self.left <= self.right
            && self.top <= self.bottom
            && x >= self.left
            && x <= self.right
            && y >= self.top
            && y <= self.bottom
    }
}

/// An entity candidate for screen and world-space picking.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickableEntity {
    pub entity_id: u32,
    pub world_xz: (f32, f32),
    pub kind: PickableKind,
    /// Horizontal and vertical hit-box radii in pixels.
    pub screen_radius_px: (f32, f32),
    /// World-space radius used if no screen hit box contains the pointer.
    pub world_pick_radius: f32,
    pub interaction_range: f32,
    pub context_action: ContextAction,
}

impl PickableEntity {
    pub const fn new(entity_id: u32, world_xz: (f32, f32), kind: PickableKind) -> Self {
        Self {
            entity_id,
            world_xz,
            kind,
            screen_radius_px: (14.0, 14.0),
            world_pick_radius: 2.0,
            interaction_range: 1.5,
            context_action: ContextAction::Inspect,
        }
    }

    pub const fn with_screen_radius(mut self, radius_x: f32, radius_y: f32) -> Self {
        self.screen_radius_px = (radius_x, radius_y);
        self
    }

    pub const fn with_interaction_range(mut self, range: f32) -> Self {
        self.interaction_range = range;
        self
    }

    pub const fn with_world_pick_radius(mut self, radius: f32) -> Self {
        self.world_pick_radius = radius;
        self
    }

    pub const fn with_context_action(mut self, action: ContextAction) -> Self {
        self.context_action = action;
        self
    }
}

/// The result of a successful screen-space and world-space pick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickResult {
    pub entity_id: u32,
    pub action: PickAction,
    pub world_xz: (f32, f32),
    pub interaction_range: f32,
    pub context_action: ContextAction,
    pub distance_world: f32,
    pub screen_bounds: ScreenBounds,
}

/// The action that a left click requests for a picked entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickAction {
    Attack,
    Interact,
    Harvest,
    Pickup,
}

/// A player action produced by mouse input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlayerIntent {
    MoveTo {
        waypoint: MoveWaypoint,
    },
    AttackEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    InteractEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    PickupEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    UseToolOnEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    InspectEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    CookEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    OpenContainerEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    FuelFireEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    ReviveEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    EnterCaveEntity {
        entity_id: u32,
        waypoint: MoveWaypoint,
    },
    Deploy {
        recipe_code: u8,
        target: MoveWaypoint,
    },
}

#[derive(Debug, Clone, Copy)]
struct PlacementRules {
    player_xz: (f32, f32),
    max_distance: f32,
    min_spacing: f32,
}

/// Maps pointer gestures to movement, entity actions, and building placement.
#[derive(Debug, Clone)]
pub struct MouseInputController {
    drag_start: Option<(f32, f32)>,
    drag_payload: Option<DragPayload>,
    drag_active: bool,
    placement: Option<PlacementGhost>,
    placement_rules: Option<PlacementRules>,
    click_waypoint: Option<MoveWaypoint>,
    move_speed: f32,
}

impl Default for MouseInputController {
    fn default() -> Self {
        Self {
            drag_start: None,
            drag_payload: None,
            drag_active: false,
            placement: None,
            placement_rules: None,
            click_waypoint: None,
            move_speed: 6.0,
        }
    }
}

impl MouseInputController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Turns a ground click into a move or an entity approach intent.
    pub fn left_click(
        &mut self,
        world_xz: (f32, f32),
        picked: Option<&PickResult>,
    ) -> PlayerIntent {
        match picked {
            Some(result) => {
                let waypoint = entity_waypoint(result);
                self.set_click_waypoint(waypoint);
                match result.action {
                    PickAction::Attack => PlayerIntent::AttackEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                    PickAction::Interact => PlayerIntent::InteractEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                    PickAction::Harvest => PlayerIntent::UseToolOnEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                    PickAction::Pickup => PlayerIntent::PickupEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                }
            }
            None => {
                let waypoint = MoveWaypoint::new(world_xz.0, world_xz.1);
                self.set_click_waypoint(waypoint);
                PlayerIntent::MoveTo { waypoint }
            }
        }
    }

    /// Turns a right click into an entity context action or a ground move.
    pub fn right_click(
        &mut self,
        world_xz: (f32, f32),
        picked: Option<&PickResult>,
    ) -> PlayerIntent {
        match picked {
            Some(result) => {
                let waypoint = entity_waypoint(result);
                self.set_click_waypoint(waypoint);
                match result.context_action {
                    ContextAction::Inspect => PlayerIntent::InspectEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                    ContextAction::Cook | ContextAction::CookInPot => PlayerIntent::CookEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                    ContextAction::OpenContainer => PlayerIntent::OpenContainerEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                    ContextAction::FuelFire => PlayerIntent::FuelFireEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                    ContextAction::Revive => PlayerIntent::ReviveEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                    ContextAction::EnterCave => PlayerIntent::EnterCaveEntity {
                        entity_id: result.entity_id,
                        waypoint,
                    },
                }
            }
            None => {
                let waypoint = MoveWaypoint::new(world_xz.0, world_xz.1);
                self.set_click_waypoint(waypoint);
                PlayerIntent::MoveTo { waypoint }
            }
        }
    }

    /// Stores a click destination and its stop radius.
    pub fn set_click_waypoint(&mut self, waypoint: MoveWaypoint) -> bool {
        if !waypoint.x.is_finite()
            || !waypoint.z.is_finite()
            || !waypoint.stop_dist.is_finite()
            || waypoint.stop_dist < 0.0
        {
            self.click_waypoint = None;
            return false;
        }
        self.click_waypoint = Some(waypoint);
        true
    }

    pub fn click_waypoint(&self) -> Option<MoveWaypoint> {
        self.click_waypoint
    }

    pub fn clear_click_waypoint(&mut self) {
        self.click_waypoint = None;
    }

    /// Sets movement speed in world units per second.
    pub fn set_move_speed(&mut self, speed: f32) -> bool {
        if !speed.is_finite() || speed <= 0.0 {
            return false;
        }
        self.move_speed = speed;
        true
    }

    /// Returns one world-space displacement for this tick. Non-zero WASD input temporarily
    /// overrides click movement; the stored click waypoint remains available afterward.
    pub fn tick_movement(
        &mut self,
        player_xz: (f32, f32),
        dt: f32,
        wasd_xz: (f32, f32),
    ) -> (f32, f32) {
        if !is_finite_xz(player_xz) || !dt.is_finite() || dt <= 0.0 {
            return (0.0, 0.0);
        }

        if is_finite_xz(wasd_xz) {
            let manual = Vec3::new(wasd_xz.0, 0.0, wasd_xz.1);
            let manual_length = manual.length();
            if manual_length > RAY_EPSILON {
                let step = manual / manual_length * self.move_speed * dt;
                return (step.x, step.z);
            }
        }

        let Some(waypoint) = self.click_waypoint else {
            return (0.0, 0.0);
        };
        let dx = waypoint.x - player_xz.0;
        let dz = waypoint.z - player_xz.1;
        let distance_to_waypoint = dx.hypot(dz);
        let remaining = distance_to_waypoint - waypoint.stop_dist;
        if !remaining.is_finite() || remaining <= 0.0 {
            self.click_waypoint = None;
            return (0.0, 0.0);
        }
        let step_length = (self.move_speed * dt).min(remaining);
        let step = (dx / distance_to_waypoint) * step_length;
        let step_z = (dz / distance_to_waypoint) * step_length;
        (step, step_z)
    }

    /// Starts a possible drag. It becomes active after moving at least five pixels.
    pub fn begin_drag(&mut self, payload: DragPayload, screen_xy: (f32, f32)) {
        if screen_xy.0.is_finite() && screen_xy.1.is_finite() {
            self.drag_start = Some(screen_xy);
            self.drag_payload = Some(payload);
            self.drag_active = false;
        } else {
            self.cancel_drag();
        }
    }

    /// Updates a pending drag and returns whether the threshold was reached.
    pub fn update_drag(&mut self, screen_xy: (f32, f32)) -> bool {
        let Some(start) = self.drag_start else {
            return false;
        };
        if !screen_xy.0.is_finite() || !screen_xy.1.is_finite() {
            return self.drag_active;
        }
        let dx = screen_xy.0 - start.0;
        let dy = screen_xy.1 - start.1;
        if dx * dx + dy * dy >= DRAG_THRESHOLD_SQUARED {
            self.drag_active = true;
        }
        self.drag_active
    }

    /// Completes a drag and returns its source slot when it crossed the threshold.
    pub fn end_drag(&mut self) -> Option<DragPayload> {
        let result = if self.drag_active {
            self.drag_payload
        } else {
            None
        };
        self.cancel_drag();
        result
    }

    pub fn cancel_drag(&mut self) {
        self.drag_start = None;
        self.drag_payload = None;
        self.drag_active = false;
    }

    pub const fn is_dragging(&self) -> bool {
        self.drag_active
    }

    /// Starts placement for a deployable craft recipe.
    pub fn begin_placement(
        &mut self,
        recipe: CraftRecipe,
        player_xz: (f32, f32),
        max_distance: f32,
        min_spacing: f32,
    ) -> bool {
        self.begin_placement_code(recipe as u8, player_xz, max_distance, min_spacing)
    }

    /// Starts placement by canonical recipe code.
    pub fn begin_placement_code(
        &mut self,
        recipe_code: u8,
        player_xz: (f32, f32),
        max_distance: f32,
        min_spacing: f32,
    ) -> bool {
        if !is_deployable_recipe(recipe_code)
            || !is_finite_xz(player_xz)
            || !max_distance.is_finite()
            || max_distance < 0.0
            || !min_spacing.is_finite()
            || min_spacing < 0.0
        {
            self.cancel_placement();
            return false;
        }
        self.placement_rules = Some(PlacementRules {
            player_xz,
            max_distance,
            min_spacing,
        });
        self.placement = Some(PlacementGhost {
            recipe_code,
            world_x: player_xz.0,
            world_z: player_xz.1,
            valid: false,
            reason: Some(String::from("Move the pointer to a build location")),
        });
        true
    }

    /// Validates the current ghost against distance, water, and nearby structures.
    pub fn update_placement(
        &mut self,
        world_xz: (f32, f32),
        in_water: bool,
        existing_buildings: &[(f32, f32)],
    ) -> Option<&PlacementGhost> {
        let rules = self.placement_rules?;
        let ghost = self.placement.as_mut()?;
        ghost.world_x = world_xz.0;
        ghost.world_z = world_xz.1;
        let reason = if !is_finite_xz(world_xz) {
            Some("Placement coordinates are invalid")
        } else if distance(world_xz, rules.player_xz) > rules.max_distance {
            Some("Placement is too far away")
        } else if in_water {
            Some("Buildings cannot be placed in water")
        } else if existing_buildings
            .iter()
            .copied()
            .filter(|building| is_finite_xz(*building))
            .any(|building| distance(world_xz, building) < rules.min_spacing)
        {
            Some("Another building is too close")
        } else {
            None
        };
        ghost.valid = reason.is_none();
        ghost.reason = reason.map(String::from);
        self.placement.as_ref()
    }

    pub fn placement_ghost(&self) -> Option<&PlacementGhost> {
        self.placement.as_ref()
    }

    /// Creates a deploy intent for a valid ghost and clears placement mode.
    pub fn deploy_placement(&mut self) -> Option<PlayerIntent> {
        let ghost = self.placement.as_ref()?;
        if !ghost.valid {
            return None;
        }
        let intent = PlayerIntent::Deploy {
            recipe_code: ghost.recipe_code,
            target: MoveWaypoint::new(ghost.world_x, ghost.world_z),
        };
        self.cancel_placement();
        Some(intent)
    }

    /// Cancels placement mode and reports whether one was active.
    pub fn cancel_placement(&mut self) -> bool {
        let had_placement = self.placement.take().is_some();
        self.placement_rules = None;
        had_placement
    }
}

/// Unprojects a screen pixel through the camera and intersects its ray with y = 0.
pub fn screen_to_world_ground(
    screen_x: f32,
    screen_y: f32,
    viewport_w: f32,
    viewport_h: f32,
    camera: &DstCamera,
) -> Option<(f32, f32)> {
    if !screen_x.is_finite()
        || !screen_y.is_finite()
        || !viewport_w.is_finite()
        || !viewport_h.is_finite()
        || viewport_w <= 0.0
        || viewport_h <= 0.0
        || screen_x < 0.0
        || screen_y < 0.0
        || screen_x > viewport_w
        || screen_y > viewport_h
    {
        return None;
    }

    let aspect = viewport_w / viewport_h;
    if !aspect.is_finite() || aspect <= 0.0 {
        return None;
    }
    let inverse = camera.view_proj(aspect).inverse();
    if !inverse.to_cols_array().iter().all(|value| value.is_finite()) {
        return None;
    }

    let ndc_x = screen_x.mul_add(2.0 / viewport_w, -1.0);
    let ndc_y = 1.0 - screen_y * (2.0 / viewport_h);
    let clip_point = Vec4::new(ndc_x, ndc_y, 0.5, 1.0);
    let world_h = inverse * clip_point;
    if !world_h.is_finite() || world_h.w.abs() <= RAY_EPSILON {
        return None;
    }
    let point = world_h.truncate() / world_h.w;
    let eye = camera.eye_position();
    if !point.is_finite() || !eye.is_finite() || eye.y.abs() <= RAY_EPSILON {
        return None;
    }
    let ray = point - eye;
    if ray.y.abs() <= RAY_EPSILON {
        return None;
    }
    let distance_along_ray = -eye.y / ray.y;
    if !distance_along_ray.is_finite() || distance_along_ray < 0.0 {
        return None;
    }
    let ground = eye + ray * distance_along_ray;
    if ground.is_finite() {
        Some((ground.x, ground.z))
    } else {
        None
    }
}

/// Picks an entity whose projected screen box contains the click, then uses world proximity
/// as a fallback. Each pass prefers action priority before distance to the supplied ground point.
pub fn pick_world_entity(
    world_xz: (f32, f32),
    screen_xy: (f32, f32),
    viewport: (f32, f32),
    camera: &DstCamera,
    candidates: &[PickableEntity],
) -> Option<PickResult> {
    if !is_finite_xz(world_xz)
        || !screen_xy.0.is_finite()
        || !screen_xy.1.is_finite()
        || !viewport.0.is_finite()
        || !viewport.1.is_finite()
        || viewport.0 <= 0.0
        || viewport.1 <= 0.0
        || screen_xy.0 < 0.0
        || screen_xy.1 < 0.0
        || screen_xy.0 > viewport.0
        || screen_xy.1 > viewport.1
    {
        return None;
    }

    let view_proj = camera.view_proj(viewport.0 / viewport.1);
    if !view_proj.to_cols_array().iter().all(|value| value.is_finite()) {
        return None;
    }

    for screen_pass in [true, false] {
        let mut best: Option<(u8, f32, f32, PickResult)> = None;
        for candidate in candidates {
            if !is_finite_xz(candidate.world_xz)
                || !candidate.interaction_range.is_finite()
                || candidate.interaction_range < 0.0
                || !candidate.world_pick_radius.is_finite()
                || candidate.world_pick_radius < 0.0
                || !candidate.screen_radius_px.0.is_finite()
                || !candidate.screen_radius_px.1.is_finite()
                || candidate.screen_radius_px.0 < 0.0
                || candidate.screen_radius_px.1 < 0.0
            {
                continue;
            }
            let Some(center) = project_ground(view_proj, candidate.world_xz, viewport) else {
                continue;
            };
            let bounds = ScreenBounds::new(
                center.0 - candidate.screen_radius_px.0,
                center.1 - candidate.screen_radius_px.1,
                center.0 + candidate.screen_radius_px.0,
                center.1 + candidate.screen_radius_px.1,
            );
            let screen_hit = bounds.contains(screen_xy.0, screen_xy.1);
            let distance_world = distance(world_xz, candidate.world_xz);
            if !distance_world.is_finite()
                || (screen_pass && !screen_hit)
                || (!screen_pass && (screen_hit || distance_world > candidate.world_pick_radius))
            {
                continue;
            }
            let action = action_for_kind(candidate.kind);
            let priority = action_priority(action);
            let dx = screen_xy.0 - center.0;
            let dy = screen_xy.1 - center.1;
            let screen_distance_squared = dx * dx + dy * dy;
            let result = PickResult {
                entity_id: candidate.entity_id,
                action,
                world_xz: candidate.world_xz,
                interaction_range: candidate.interaction_range,
                context_action: candidate.context_action,
                distance_world,
                screen_bounds: bounds,
            };
            let is_better = match best {
                None => true,
                Some((best_priority, best_world_distance, best_screen_distance, _)) => {
                    priority < best_priority
                        || (priority == best_priority
                            && (distance_world < best_world_distance
                                || (distance_world == best_world_distance
                                    && screen_distance_squared < best_screen_distance)))
                }
            };
            if is_better {
                best = Some((priority, distance_world, screen_distance_squared, result));
            }
        }
        if let Some((_, _, _, result)) = best {
            return Some(result);
        }
    }
    None
}

fn project_ground(
    view_proj: glam::Mat4,
    world_xz: (f32, f32),
    viewport: (f32, f32),
) -> Option<(f32, f32)> {
    let clip = view_proj * Vec4::new(world_xz.0, 0.0, world_xz.1, 1.0);
    if !clip.is_finite() || clip.w <= RAY_EPSILON {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    if !ndc.is_finite() || !(0.0..=1.0).contains(&ndc.z) {
        return None;
    }
    Some((
        (ndc.x + 1.0) * 0.5 * viewport.0,
        (1.0 - ndc.y) * 0.5 * viewport.1,
    ))
}

fn action_for_kind(kind: PickableKind) -> PickAction {
    match kind {
        PickableKind::Hostile => PickAction::Attack,
        PickableKind::Interactable => PickAction::Interact,
        PickableKind::Harvestable => PickAction::Harvest,
        PickableKind::Pickup => PickAction::Pickup,
    }
}

fn action_priority(action: PickAction) -> u8 {
    match action {
        PickAction::Attack => 0,
        PickAction::Interact => 1,
        PickAction::Harvest | PickAction::Pickup => 2,
    }
}

fn entity_waypoint(result: &PickResult) -> MoveWaypoint {
    let stop_dist = if result.interaction_range.is_finite() && result.interaction_range >= 0.0 {
        result.interaction_range
    } else {
        0.0
    };
    MoveWaypoint::with_stop_dist(result.world_xz.0, result.world_xz.1, stop_dist)
}

fn is_deployable_recipe(recipe_code: u8) -> bool {
    matches!(
        CraftRecipe::from_code(recipe_code),
        Some(
            CraftRecipe::Campfire
                | CraftRecipe::Firepit
                | CraftRecipe::ResearchLab
                | CraftRecipe::ResearchLab2
                | CraftRecipe::ResearchLab4
                | CraftRecipe::Cookpot
                | CraftRecipe::TreasureChest
                | CraftRecipe::IceBox
                | CraftRecipe::Tent
                | CraftRecipe::FarmPlot
        )
    )
}

fn is_finite_xz(world_xz: (f32, f32)) -> bool {
    world_xz.0.is_finite() && world_xz.1.is_finite()
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    Vec3::new(a.0 - b.0, 0.0, a.1 - b.1).length()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> DstCamera {
        let mut camera = DstCamera::new(12.0, -8.0);
        camera.set_heading_immediate(45.0);
        camera
    }

    #[test]
    fn screen_ground_mapping_hits_camera_focus_at_center() {
        let camera = camera();
        let ground = screen_to_world_ground(640.0, 360.0, 1280.0, 720.0, &camera).unwrap();
        assert!((ground.0 - camera.target_x).abs() < 1.0e-3);
        assert!((ground.1 - camera.target_z).abs() < 1.0e-3);
    }

    #[test]
    fn screen_ground_mapping_responds_to_screen_position() {
        let camera = camera();
        let center = screen_to_world_ground(640.0, 360.0, 1280.0, 720.0, &camera).unwrap();
        let corner = screen_to_world_ground(1100.0, 140.0, 1280.0, 720.0, &camera).unwrap();
        assert!(is_finite_xz(corner));
        assert!(distance(center, corner) > 1.0);
    }

    #[test]
    fn screen_ground_mapping_round_trips_across_angles_and_zooms() {
        for heading in [0.0, 45.0, 90.0, 225.0] {
            for pitch in [25.0, 38.0, 65.0] {
                for zoom in [8.0, 26.0, 120.0] {
                    let mut camera = camera();
                    camera.set_heading_immediate(heading);
                    camera.pitch_deg = pitch;
                    camera.set_distance_immediate(zoom);
                    let right = camera.camera_right();
                    let target = (camera.target_x + right.x * 3.0, camera.target_z + right.z * 3.0);
                    let vp = camera.view_proj(16.0 / 9.0);
                    let screen = project_ground(vp, target, (1600.0, 900.0)).expect("point should project");
                    let world = screen_to_world_ground(screen.0, screen.1, 1600.0, 900.0, &camera).expect("ground hit");
                    assert!((world.0 - target.0).abs() < 0.025, "heading={heading} pitch={pitch} zoom={zoom} world={world:?} target={target:?}");
                    assert!((world.1 - target.1).abs() < 0.025, "heading={heading} pitch={pitch} zoom={zoom} world={world:?} target={target:?}");
                }
            }
        }
    }

    #[test]
    fn screen_ground_mapping_rejects_invalid_dimensions_and_horizon_rays() {
        let mut level_camera = camera();
        level_camera.pitch_deg = 0.0;
        assert_eq!(screen_to_world_ground(2.0, 2.0, 0.0, 10.0, &level_camera), None);
        assert_eq!(screen_to_world_ground(f32::NAN, 2.0, 10.0, 10.0, &level_camera), None);
        assert_eq!(screen_to_world_ground(2.0, 2.0, 10.0, 10.0, &level_camera), None);
        assert_eq!(screen_to_world_ground(20.0, 2.0, 10.0, 10.0, &camera()), None);
    }

    #[test]
    fn picker_uses_screen_bounds_and_action_priority() {
        let camera = camera();
        let viewport = (1280.0, 720.0);
        let candidates = [
            PickableEntity::new(1, (12.0, -8.0), PickableKind::Pickup)
                .with_screen_radius(30.0, 30.0),
            PickableEntity::new(2, (12.0, -8.0), PickableKind::Interactable)
                .with_screen_radius(30.0, 30.0),
            PickableEntity::new(3, (12.0, -8.0), PickableKind::Hostile)
                .with_screen_radius(30.0, 30.0),
        ];
        let picked = pick_world_entity(
            (12.0, -8.0),
            (640.0, 360.0),
            viewport,
            &camera,
            &candidates,
        )
        .unwrap();
        assert_eq!(picked.entity_id, 3);
        assert_eq!(picked.action, PickAction::Attack);

        assert!(pick_world_entity(
            (50.0, -8.0),
            (900.0, 360.0),
            viewport,
            &camera,
            &candidates,
        )
        .is_none());
    }

    #[test]
    fn picker_uses_world_distance_within_one_priority() {
        let camera = camera();
        let candidates = [
            PickableEntity::new(4, (12.1, -8.0), PickableKind::Harvestable)
                .with_screen_radius(40.0, 40.0),
            PickableEntity::new(5, (12.0, -8.0), PickableKind::Pickup)
                .with_screen_radius(40.0, 40.0),
        ];
        let picked = pick_world_entity(
            (12.0, -8.0),
            (640.0, 360.0),
            (1280.0, 720.0),
            &camera,
            &candidates,
        )
        .unwrap();
        assert_eq!(picked.entity_id, 5);
    }

    #[test]
    fn click_intents_cover_ground_entity_and_context_actions() {
        let mut controller = MouseInputController::new();
        assert_eq!(
            controller.left_click((4.0, 6.0), None),
            PlayerIntent::MoveTo {
                waypoint: MoveWaypoint::new(4.0, 6.0)
            }
        );
        assert_eq!(
            controller.click_waypoint(),
            Some(MoveWaypoint::new(4.0, 6.0))
        );
        let picked = PickResult {
            entity_id: 27,
            action: PickAction::Harvest,
            world_xz: (8.0, 9.0),
            interaction_range: 2.0,
            context_action: ContextAction::Cook,
            distance_world: 4.0,
            screen_bounds: ScreenBounds::new(0.0, 0.0, 10.0, 10.0),
        };
        assert_eq!(
            controller.left_click((0.0, 0.0), Some(&picked)),
            PlayerIntent::UseToolOnEntity {
                entity_id: 27,
                waypoint: MoveWaypoint::with_stop_dist(8.0, 9.0, 2.0),
            }
        );
        assert_eq!(
            controller.right_click((0.0, 0.0), Some(&picked)),
            PlayerIntent::CookEntity {
                entity_id: 27,
                waypoint: MoveWaypoint::with_stop_dist(8.0, 9.0, 2.0),
            }
        );
    }

    #[test]
    fn left_click_maps_entity_actions_to_public_intent_variants() {
        let mut controller = MouseInputController::new();
        let waypoint = MoveWaypoint::with_stop_dist(7.0, 9.0, 1.25);
        let cases = [
            (
                PickAction::Attack,
                PlayerIntent::AttackEntity {
                    entity_id: 8,
                    waypoint,
                },
            ),
            (
                PickAction::Interact,
                PlayerIntent::InteractEntity {
                    entity_id: 8,
                    waypoint,
                },
            ),
            (
                PickAction::Pickup,
                PlayerIntent::PickupEntity {
                    entity_id: 8,
                    waypoint,
                },
            ),
        ];
        for (action, expected) in cases {
            let picked = PickResult {
                entity_id: 8,
                action,
                world_xz: (waypoint.x, waypoint.z),
                interaction_range: waypoint.stop_dist,
                context_action: ContextAction::Inspect,
                distance_world: 1.0,
                screen_bounds: ScreenBounds::new(0.0, 0.0, 1.0, 1.0),
            };
            assert_eq!(controller.left_click((0.0, 0.0), Some(&picked)), expected);
            assert_eq!(controller.click_waypoint(), Some(waypoint));
        }
    }

    #[test]
    fn world_proximity_fallback_keeps_action_priority() {
        let camera = camera();
        let candidates = [
            PickableEntity::new(10, (12.2, -8.0), PickableKind::Interactable)
                .with_screen_radius(0.0, 0.0)
                .with_world_pick_radius(1.0),
            PickableEntity::new(11, (12.6, -8.0), PickableKind::Hostile)
                .with_screen_radius(0.0, 0.0)
                .with_world_pick_radius(1.0),
        ];
        let picked = pick_world_entity(
            (12.0, -8.0),
            (640.0, 360.0),
            (1280.0, 720.0),
            &camera,
            &candidates,
        )
        .unwrap();
        assert_eq!(picked.entity_id, 11);
        assert_eq!(picked.action, PickAction::Attack);

        let outside_radius = [
            PickableEntity::new(12, (16.0, -8.0), PickableKind::Pickup)
                .with_screen_radius(0.0, 0.0)
                .with_world_pick_radius(1.0),
        ];
        assert!(pick_world_entity(
            (12.0, -8.0),
            (640.0, 360.0),
            (1280.0, 720.0),
            &camera,
            &outside_radius,
        )
        .is_none());
    }

    #[test]
    fn right_click_maps_each_context_to_a_distinct_intent() {
        let mut controller = MouseInputController::new();
        let cases = [
            (ContextAction::Inspect, 0),
            (ContextAction::CookInPot, 1),
            (ContextAction::OpenContainer, 2),
            (ContextAction::FuelFire, 3),
            (ContextAction::Revive, 4),
            (ContextAction::EnterCave, 5),
        ];
        for (context_action, kind) in cases {
            let picked = PickResult {
                entity_id: 44,
                action: PickAction::Interact,
                world_xz: (2.0, 3.0),
                interaction_range: 1.0,
                context_action,
                distance_world: 2.0,
                screen_bounds: ScreenBounds::new(0.0, 0.0, 1.0, 1.0),
            };
            let actual = controller.right_click((0.0, 0.0), Some(&picked));
            let waypoint = MoveWaypoint::with_stop_dist(2.0, 3.0, 1.0);
            let expected = match kind {
                0 => PlayerIntent::InspectEntity {
                    entity_id: 44,
                    waypoint,
                },
                1 => PlayerIntent::CookEntity {
                    entity_id: 44,
                    waypoint,
                },
                2 => PlayerIntent::OpenContainerEntity {
                    entity_id: 44,
                    waypoint,
                },
                3 => PlayerIntent::FuelFireEntity {
                    entity_id: 44,
                    waypoint,
                },
                4 => PlayerIntent::ReviveEntity {
                    entity_id: 44,
                    waypoint,
                },
                _ => PlayerIntent::EnterCaveEntity {
                    entity_id: 44,
                    waypoint,
                },
            };
            assert_eq!(actual, expected);
        }
        let cook_alias = PickResult {
            entity_id: 44,
            action: PickAction::Interact,
            world_xz: (2.0, 3.0),
            interaction_range: 1.0,
            context_action: ContextAction::Cook,
            distance_world: 2.0,
            screen_bounds: ScreenBounds::new(0.0, 0.0, 1.0, 1.0),
        };
        assert!(matches!(controller.right_click((0.0, 0.0), Some(&cook_alias)), PlayerIntent::CookEntity { .. }));
    }

    #[test]
    fn click_waypoint_moves_by_tick_stops_at_arrival_and_allows_wasd_override() {
        let mut controller = MouseInputController::new();
        assert!(controller.set_move_speed(6.0));
        controller.left_click((10.0, 0.0), None);
        assert_eq!(controller.tick_movement((0.0, 0.0), 0.5, (0.0, 0.0)), (3.0, 0.0));
        assert_eq!(
            controller.tick_movement((3.0, 0.0), 0.5, (0.0, 1.0)),
            (0.0, 3.0)
        );
        assert_eq!(controller.click_waypoint(), Some(MoveWaypoint::new(10.0, 0.0)));
        assert_eq!(controller.tick_movement((3.0, 0.0), 0.5, (0.0, 0.0)), (3.0, 0.0));
        assert_eq!(controller.tick_movement((6.0, 0.0), 1.0, (0.0, 0.0)), (4.0, 0.0));
        assert_eq!(controller.tick_movement((10.0, 0.0), 0.1, (0.0, 0.0)), (0.0, 0.0));
        assert_eq!(controller.click_waypoint(), None);

        assert!(!controller.set_move_speed(f32::NAN));
        assert!(controller.set_click_waypoint(MoveWaypoint::with_stop_dist(5.0, 0.0, 2.0)));
        assert_eq!(controller.tick_movement((0.0, 0.0), 2.0, (0.0, 0.0)), (3.0, 0.0));
        assert_eq!(controller.tick_movement((3.0, 0.0), 0.1, (0.0, 0.0)), (0.0, 0.0));
        assert_eq!(controller.click_waypoint(), None);
    }

    #[test]
    fn drag_threshold_is_five_pixels_and_requires_release_after_activation() {
        let mut controller = MouseInputController::new();
        controller.begin_drag(DragPayload::InventorySlot(3), (20.0, 30.0));
        assert!(!controller.update_drag((24.99, 30.0)));
        assert!(!controller.is_dragging());
        assert!(controller.update_drag((25.0, 30.0)));
        assert!(controller.is_dragging());
        assert_eq!(controller.end_drag(), Some(DragPayload::InventorySlot(3)));
        assert!(!controller.is_dragging());

        controller.begin_drag(DragPayload::EquipSlot(1), (2.0, 3.0));
        assert_eq!(controller.end_drag(), None);
    }

    #[test]
    fn placement_checks_distance_water_and_spacing_then_deploys_or_cancels() {
        let mut controller = MouseInputController::new();
        assert!(controller.begin_placement(CraftRecipe::Campfire, (0.0, 0.0), 8.0, 3.0));

        let ghost = controller
            .update_placement((9.0, 0.0), false, &[])
            .unwrap();
        assert!(!ghost.valid);
        assert!(ghost.reason.as_deref().unwrap().contains("far"));

        let ghost = controller
            .update_placement((4.0, 0.0), true, &[])
            .unwrap();
        assert!(!ghost.valid);
        assert!(ghost.reason.as_deref().unwrap().contains("water"));

        let ghost = controller
            .update_placement((4.0, 0.0), false, &[(5.0, 0.0)])
            .unwrap();
        assert!(!ghost.valid);
        assert!(ghost.reason.as_deref().unwrap().contains("close"));

        let ghost = controller
            .update_placement((4.0, 0.0), false, &[(8.0, 0.0)])
            .unwrap();
        assert!(ghost.valid);
        assert_eq!(ghost.reason, None);
        assert_eq!(
            controller.deploy_placement(),
            Some(PlayerIntent::Deploy {
                recipe_code: CraftRecipe::Campfire as u8,
                target: MoveWaypoint::new(4.0, 0.0),
            })
        );
        assert!(controller.placement_ghost().is_none());

        assert!(controller.begin_placement_code(20, (0.0, 0.0), 8.0, 3.0));
        assert!(controller.cancel_placement());
        assert!(!controller.cancel_placement());
    }

    #[test]
    fn placement_rejects_non_deployable_recipes_and_non_finite_locations() {
        let mut controller = MouseInputController::new();
        assert!(!controller.begin_placement(CraftRecipe::Axe, (0.0, 0.0), 8.0, 3.0));
        assert!(!controller.begin_placement_code(255, (0.0, 0.0), 8.0, 3.0));
        assert!(controller.begin_placement(CraftRecipe::Tent, (0.0, 0.0), 8.0, 3.0));
        let ghost = controller
            .update_placement((f32::INFINITY, 0.0), false, &[])
            .unwrap();
        assert!(!ghost.valid);
        assert!(ghost.reason.is_some());
        assert!(controller.deploy_placement().is_none());
    }
}
