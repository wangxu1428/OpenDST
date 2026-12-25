use glam::{Mat4, Vec3};
use crate::types::CameraMode;

#[derive(Debug, Clone)]
pub struct DstCamera {
    pub target_x: f32,
    pub target_z: f32,
    pub heading_deg: f32,
    pub target_heading_deg: f32,
    pub pitch_deg: f32,
    pub distance: f32,
    pub target_distance: f32,
    pub fov_y_deg: f32,
}

impl DstCamera {
    pub fn new(target_x: f32, target_z: f32) -> Self {
        Self { target_x, target_z, heading_deg: 45.0, target_heading_deg: 45.0, pitch_deg: 38.0, distance: 26.0, target_distance: 26.0, fov_y_deg: 34.0 }
    }
    pub fn set_mode(&mut self, mode: CameraMode, focus: (f32, f32), world_span: f32) {
        self.target_x = focus.0; self.target_z = focus.1;
        let (distance, pitch) = match mode { CameraMode::Base => (24.0, 38.0), CameraMode::Overview => ((world_span * 0.62).clamp(120.0, 260.0), 68.0), CameraMode::Showcase => (19.5, 34.0) };
        self.target_distance = distance; self.pitch_deg = pitch;
    }
    pub fn set_mode_immediate(&mut self, mode: CameraMode, focus: (f32, f32), world_span: f32) {
        self.set_mode(mode, focus, world_span);
        self.distance = self.target_distance;
    }
    pub fn rotate_step(&mut self, delta_deg: f32) { if delta_deg.is_finite() { self.target_heading_deg = (self.target_heading_deg + delta_deg).rem_euclid(360.0); } }
    pub fn set_heading_immediate(&mut self, deg: f32) { if deg.is_finite() { self.heading_deg = deg.rem_euclid(360.0); self.target_heading_deg = self.heading_deg; } }
    pub fn set_distance_immediate(&mut self, dist: f32) { if dist.is_finite() { self.distance = dist.clamp(8.0, 260.0); self.target_distance = self.distance; } }
    pub fn zoom_by(&mut self, factor: f32) { if factor.is_finite() && factor > 0.0 { self.target_distance = (self.target_distance * factor).clamp(8.0, 260.0); } }
    pub fn pan_screen(&mut self, right_delta: f32, forward_delta: f32) {
        let h = self.heading_deg.to_radians();
        let right = Vec3::new(h.cos(), 0.0, -h.sin());
        let forward = Vec3::new(-h.sin(), 0.0, -h.cos());
        self.target_x += right.x * right_delta + forward.x * forward_delta;
        self.target_z += right.z * right_delta + forward.z * forward_delta;
    }
    pub fn update(&mut self, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 { return; }
        let blend = 1.0 - (-12.0 * dt.min(1.0)).exp();
        let delta = (self.target_heading_deg - self.heading_deg + 180.0).rem_euclid(360.0) - 180.0;
        self.heading_deg = (self.heading_deg + delta * blend).rem_euclid(360.0);
        self.distance += (self.target_distance - self.distance) * blend;
    }
    pub fn camera_right(&self) -> Vec3 { let h = self.heading_deg.to_radians(); Vec3::new(h.cos(), 0.0, -h.sin()).normalize() }
    pub fn eye_position(&self) -> Vec3 {
        let h = self.heading_deg.to_radians(); let p = self.pitch_deg.to_radians();
        Vec3::new(self.target_x + self.distance * p.cos() * h.sin(), self.distance * p.sin(), self.target_z + self.distance * p.cos() * h.cos())
    }
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let eye = self.eye_position(); let target = Vec3::new(self.target_x, 0.0, self.target_z);
        let projection = Mat4::perspective_rh(self.fov_y_deg.to_radians(), aspect.max(0.01), 0.1, 2400.0);
        projection * Mat4::look_at_rh(eye, target, Vec3::Y)
    }
    pub fn visible_radius(&self) -> f32 { (self.distance * 2.15 / self.pitch_deg.to_radians().cos().abs().max(0.2)).clamp(24.0, 720.0) }
}

/// Returns the camera state at a normalized point along the fixed showcase path.
/// Values outside `0.0..=1.0` are clamped; non-finite values use the start state.
pub fn fixed_camera_path(t: f32) -> DstCamera {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    let arc = std::f32::consts::TAU * t;
    let lift = (std::f32::consts::PI * t).sin();
    let heading_deg = 35.0 + 290.0 * t;
    let distance = 30.0 + 6.0 * lift;
    DstCamera {
        target_x: 14.0 * arc.sin(),
        target_z: 8.0 * lift,
        heading_deg,
        target_heading_deg: heading_deg,
        pitch_deg: 32.0 + 8.0 * lift,
        distance,
        target_distance: distance,
        fov_y_deg: 34.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn camera_values(camera: &DstCamera) -> [f32; 8] {
        [camera.target_x, camera.target_z, camera.heading_deg, camera.target_heading_deg, camera.pitch_deg, camera.distance, camera.target_distance, camera.fov_y_deg]
    }
    #[test] fn right_is_horizontal_and_unit_after_rotation() { let mut c = DstCamera::new(0.0,0.0); for h in [0.0,45.0,90.0,225.0] { c.set_heading_immediate(h); let r=c.camera_right(); assert!((r.length()-1.0).abs()<1e-5); assert_eq!(r.y,0.0); let f=Vec3::new(-h.to_radians().sin(),0.0,-h.to_radians().cos()); assert!(r.dot(f).abs()<1e-5); } }
    #[test] fn projection_finite_and_zoom_clamped() { let mut c=DstCamera::new(0.0,0.0); assert!(c.view_proj(16.0/9.0).to_cols_array().iter().all(|v|v.is_finite())); c.zoom_by(0.001); assert_eq!(c.target_distance,8.0); c.zoom_by(1000.0); assert_eq!(c.target_distance,260.0); }
    #[test] fn fixed_camera_path_is_repeatable() {
        for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let first = camera_values(&fixed_camera_path(t));
            let second = camera_values(&fixed_camera_path(t));
            assert_eq!(first, second);
        }
    }
    #[test] fn fixed_camera_path_has_distinct_start_middle_and_end() {
        let start = camera_values(&fixed_camera_path(0.0));
        let middle = camera_values(&fixed_camera_path(0.5));
        let end = camera_values(&fixed_camera_path(1.0));
        assert_ne!(start, middle);
        assert_ne!(middle, end);
        assert_ne!(start, end);
    }
}
