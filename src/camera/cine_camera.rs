use glam::{Mat4, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::config::{COLOR_VELOCITY_MAX, COLOR_VELOCITY_MIN};
use crate::math::{catmull_rom, lerp, lerp_angle};
use crate::scene::Entity;
use crate::tools::{
    check_portal_crossing, compute_portal_transform, portal_axes, portal_half_extents,
    transform_camera_through_portal,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraKeyframe {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub time: f32,
    pub tension: f32,
    pub continuity: f32,
    #[serde(default)]
    pub subspace: u8,
}

impl CameraKeyframe {
    pub fn new(pos: Vec3, yaw: f32, pitch: f32, time: f32) -> Self {
        Self {
            pos: pos.to_array(),
            yaw,
            pitch,
            time,
            tension: 0.5,
            continuity: 1.0,
            subspace: 0,
        }
    }

    pub fn pos_vec3(&self) -> Vec3 {
        Vec3::from_array(self.pos)
    }

    pub fn set_pos_vec3(&mut self, p: Vec3) {
        self.pos = p.to_array();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraPath {
    #[serde(default)]
    pub name: String,
    pub keyframes: Vec<CameraKeyframe>,
    pub is_looped: bool,
    pub loop_duration: f32,
    #[serde(skip)]
    pub baked_lines: Vec<(Vec3, Vec3, Vec4)>,
    #[serde(skip)]
    pub baked_lines_subspace: Vec<(Vec3, Vec3, Vec4, u8)>,
    #[serde(skip)]
    pub undo_stack: Vec<CameraPathSnapshot>,
    #[serde(skip)]
    pub redo_stack: Vec<CameraPathSnapshot>,
}

#[derive(Debug, Clone)]
pub struct CameraPathSnapshot {
    pub keyframes: Vec<CameraKeyframe>,
    pub is_looped: bool,
    pub loop_duration: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CineCamData {
    pub paths: Vec<CameraPath>,
    #[serde(default)]
    pub active_slot: usize,
}

impl CameraPath {
    pub fn new() -> Self {
        Self {
            name: String::new(),
            keyframes: Vec::new(),
            is_looped: false,
            loop_duration: 0.0,
            baked_lines: Vec::new(),
            baked_lines_subspace: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn add_keyframe_in_subspace(
        &mut self,
        pos: Vec3,
        yaw: f32,
        pitch: f32,
        mut time: f32,
        subspace: u8,
    ) -> usize {
        if let Some(last) = self.keyframes.last() {
            if time <= last.time {
                time = last.time + 1.0;
            }
        }
        let mut kf = CameraKeyframe::new(pos, yaw, pitch, time);
        kf.subspace = subspace.min(9);
        self.keyframes.push(kf);
        self.sort_frames();
        self.keyframes.len() - 1
    }

    pub fn normalize_start_time(&mut self) {
        if let Some(first_t) = self.keyframes.first().map(|k| k.time) {
            if first_t.abs() > 1e-4 {
                for kf in &mut self.keyframes {
                    kf.time -= first_t;
                }
            }
        }
    }

    pub fn sort_frames(&mut self) {
        self.keyframes.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap());
    }

    pub fn get_total_duration(&self) -> f32 {
        if self.keyframes.is_empty() {
            return 0.0;
        }
        let mut dur = self.keyframes.last().unwrap().time;
        if self.is_looped {
            dur += self.loop_duration;
        }
        dur
    }

    pub fn adjust_frame_duration(&mut self, idx: usize, delta: f32) {
        if idx >= self.keyframes.len() {
            return;
        }
        if idx == 0 {
            self.loop_duration = (self.loop_duration + delta).max(0.0);
            self.is_looped = self.loop_duration > 0.1;
            return;
        }

        let prev_time = self.keyframes[idx - 1].time;
        let current_duration = self.keyframes[idx].time - prev_time;
        let min_duration = 0.1;
        let new_duration = (current_duration + delta).max(min_duration);
        let actual_shift = new_duration - current_duration;
        if actual_shift.abs() < 0.0001 {
            return;
        }

        for i in idx..self.keyframes.len() {
            self.keyframes[i].time += actual_shift;
        }
    }

    pub fn create_snapshot(&self) -> CameraPathSnapshot {
        CameraPathSnapshot {
            keyframes: self.keyframes.clone(),
            is_looped: self.is_looped,
            loop_duration: self.loop_duration,
        }
    }

    pub fn restore_snapshot(&mut self, snap: CameraPathSnapshot) {
        self.keyframes = snap.keyframes;
        self.is_looped = snap.is_looped;
        self.loop_duration = snap.loop_duration;
        self.bake_visualization();
    }

    #[inline]
    fn keyframe_forward(kf: &CameraKeyframe) -> Vec3 {
        let yr = kf.yaw.to_radians();
        let pr = kf.pitch.to_radians();
        Vec3::new(yr.cos() * pr.cos(), pr.sin(), yr.sin() * pr.cos()).normalize_or_zero()
    }

    fn find_portal_pair_between<'a>(
        k1: &CameraKeyframe,
        k2: &CameraKeyframe,
        entities: &'a [Entity],
    ) -> Option<(&'a Entity, &'a Entity)> {
        let mut best_score = f32::INFINITY;
        let mut best_pair = None;
        let p1 = k1.pos_vec3();
        let p2 = k2.pos_vec3();

        for src in entities {
            if !src.is_portal || src.subspace != k1.subspace {
                continue;
            }
            let Some(ref target_uid) = src.portal_target_uid else {
                continue;
            };
            let Some(dst) = entities
                .iter()
                .find(|d| d.is_portal && d.subspace == k2.subspace && &d.uid == target_uid)
            else {
                continue;
            };

            let m_b_to_a = compute_portal_transform(dst, src);
            let p2_a = (m_b_to_a * p2.extend(1.0)).truncate();
            let (right, up, normal) = portal_axes(src);
            let (hw, hh, _) = portal_half_extents(src);
            let d0 = (p1 - src.pos).dot(normal);
            let d1 = (p2_a - src.pos).dot(normal);

            let crosses_front = d0 >= -0.02 && d1 <= 0.0 && (d0 - d1).abs() > 1e-6;
            let crosses_back = src.portal_bidirectional && d0 <= 0.02 && d1 >= 0.0 && (d0 - d1).abs() > 1e-6;
            let score = if crosses_front || crosses_back {
                let t = (d0 / (d0 - d1)).clamp(0.0, 1.0);
                let hit = p1 + (p2_a - p1) * t;
                let rel = hit - src.pos;
                let rx = rel.dot(right).abs();
                let ry = rel.dot(up).abs();
                if rx <= hw + 0.15 && ry <= hh + 0.15 {
                    (hit - src.pos).length()
                } else {
                    1000.0 + (rx - hw).max(0.0) + (ry - hh).max(0.0)
                }
            } else {
                10_000.0 + ((p1 + p2_a) * 0.5 - src.pos).length()
            };

            if score < best_score {
                best_score = score;
                best_pair = Some((src, dst));
            }
        }
        best_pair
    }

    fn find_local_portal_pair_between<'a>(
        k1: &CameraKeyframe,
        k2: &CameraKeyframe,
        entities: &'a [Entity],
    ) -> Option<(&'a Entity, &'a Entity)> {
        let p1 = k1.pos_vec3();
        let p2 = k2.pos_vec3();
        let direct_len = (p2 - p1).length();
        let mut best_score = f32::INFINITY;
        let mut best_pair = None;

        for src in entities {
            if !src.is_portal || src.subspace != k1.subspace {
                continue;
            }
            let Some(ref target_uid) = src.portal_target_uid else {
                continue;
            };
            let Some(dst) = entities
                .iter()
                .find(|d| d.is_portal && d.subspace == k2.subspace && &d.uid == target_uid)
            else {
                continue;
            };
            if (src.pos - dst.pos).length() < 0.2 {
                continue;
            }

            let m_b_to_a = compute_portal_transform(dst, src);
            let p2_a = (m_b_to_a * p2.extend(1.0)).truncate();
            let stitched_len = (p2_a - p1).length();
            if direct_len <= stitched_len + 0.5 {
                continue;
            }
            if (p1 - src.pos).length() > 8.0 || (p2 - dst.pos).length() > 8.0 {
                continue;
            }

            let (right, up, normal) = portal_axes(src);
            let (hw, hh, _) = portal_half_extents(src);
            let d0 = (p1 - src.pos).dot(normal);
            let d1 = (p2_a - src.pos).dot(normal);

            let crosses_front = d0 >= -0.02 && d1 <= 0.0 && (d0 - d1).abs() > 1e-6;
            let crosses_back =
                src.portal_bidirectional && d0 <= 0.02 && d1 >= 0.0 && (d0 - d1).abs() > 1e-6;
            if crosses_front || crosses_back {
                let t = (d0 / (d0 - d1)).clamp(0.0, 1.0);
                let hit = p1 + (p2_a - p1) * t;
                let rel = hit - src.pos;
                if rel.dot(right).abs() <= hw + 0.25 && rel.dot(up).abs() <= hh + 0.25 {
                    let score = (p1 - src.pos).length() + (p2 - dst.pos).length();
                    if score < best_score {
                        best_score = score;
                        best_pair = Some((src, dst));
                    }
                }
            }
        }
        best_pair
    }

    fn stitched_segment_points(
        k0: &CameraKeyframe,
        k1: &CameraKeyframe,
        k2: &CameraKeyframe,
        k3: &CameraKeyframe,
        entities: &[Entity],
    ) -> (
        Vec3,
        Vec3,
        Vec3,
        Vec3,
        f32,
        f32,
        Option<(usize, usize)>,
        bool,
    ) {
        let p1 = k1.pos_vec3();
        if k1.subspace == k2.subspace {
            if let Some((src, dst)) = Self::find_local_portal_pair_between(k1, k2, entities) {
                let src_idx = entities.iter().position(|e| e.uid == src.uid).unwrap_or(0);
                let dst_idx = entities.iter().position(|e| e.uid == dst.uid).unwrap_or(0);
                let m_b_to_a = compute_portal_transform(dst, src);
                let p2_a = (m_b_to_a * k2.pos_vec3().extend(1.0)).truncate();
                let p0_a = if k0.subspace == k1.subspace {
                    k0.pos_vec3()
                } else if let Some((s, d)) = Self::find_portal_pair_between(k1, k0, entities) {
                    (compute_portal_transform(d, s) * k0.pos_vec3().extend(1.0)).truncate()
                } else {
                    p1
                };
                let p3_a = if k3.subspace == k2.subspace {
                    (m_b_to_a * k3.pos_vec3().extend(1.0)).truncate()
                } else if let Some((s, d)) = Self::find_portal_pair_between(k2, k3, entities) {
                    (m_b_to_a * compute_portal_transform(d, s) * k3.pos_vec3().extend(1.0)).truncate()
                } else {
                    p2_a
                };
                let fwd2 = Self::keyframe_forward(k2);
                let (_, _, _, yaw2_a, pitch2_a) =
                    transform_camera_through_portal(dst, src, k2.pos_vec3(), fwd2, Vec3::Y);
                return (p0_a, p1, p2_a, p3_a, yaw2_a, pitch2_a, Some((src_idx, dst_idx)), true);
            }

            let p2 = k2.pos_vec3();
            let p0 = if k0.subspace == k1.subspace {
                k0.pos_vec3()
            } else if let Some((s, d)) = Self::find_portal_pair_between(k1, k0, entities) {
                (compute_portal_transform(d, s) * k0.pos_vec3().extend(1.0)).truncate()
            } else {
                p1
            };
            let p3 = if k3.subspace == k2.subspace {
                k3.pos_vec3()
            } else if let Some((s, d)) = Self::find_portal_pair_between(k2, k3, entities) {
                (compute_portal_transform(d, s) * k3.pos_vec3().extend(1.0)).truncate()
            } else {
                p2
            };
            return (p0, p1, p2, p3, k2.yaw, k2.pitch, None, true);
        }

        if let Some((src, dst)) = Self::find_portal_pair_between(k1, k2, entities) {
            let src_idx = entities.iter().position(|e| e.uid == src.uid).unwrap_or(0);
            let dst_idx = entities.iter().position(|e| e.uid == dst.uid).unwrap_or(0);
            let m_b_to_a = compute_portal_transform(dst, src);
            let p2_a = (m_b_to_a * k2.pos_vec3().extend(1.0)).truncate();
            let p0_a = if k0.subspace == k1.subspace {
                k0.pos_vec3()
            } else if k0.subspace == k2.subspace {
                (m_b_to_a * k0.pos_vec3().extend(1.0)).truncate()
            } else {
                p1
            };
            let p3_a = if k3.subspace == k2.subspace {
                (m_b_to_a * k3.pos_vec3().extend(1.0)).truncate()
            } else if k3.subspace == k1.subspace {
                k3.pos_vec3()
            } else {
                p2_a
            };
            let fwd2 = Self::keyframe_forward(k2);
            let (_, _, _, yaw2_a, pitch2_a) =
                transform_camera_through_portal(dst, src, k2.pos_vec3(), fwd2, Vec3::Y);
            return (p0_a, p1, p2_a, p3_a, yaw2_a, pitch2_a, Some((src_idx, dst_idx)), true);
        }

        (p1, p1, k2.pos_vec3(), k2.pos_vec3(), k2.yaw, k2.pitch, None, false)
    }

    pub fn bake_visualization(&mut self) {
        self.bake_visualization_with_portals(&[]);
    }

    pub fn bake_visualization_with_portals(&mut self, entities: &[Entity]) {
        self.baked_lines.clear();
        self.baked_lines_subspace.clear();
        let count = self.keyframes.len();
        if count < 2 {
            return;
        }

        let total_points = if self.is_looped { count } else { count - 1 };
        let steps_per_segment = 20usize;
        // (p1, p2, seg_idx, dist_start, subspace)
        let mut raw_edges: Vec<(Vec3, Vec3, usize, f32, u8)> = Vec::with_capacity(total_points * steps_per_segment);
        let mut current_dist = 0.0f32;
        let mut kf_centers = Vec::with_capacity(total_points);
        let mut kf_speeds = Vec::with_capacity(total_points);

        for i in 0..total_points {
            let k1 = &self.keyframes[i];
            let k2 = &self.keyframes[(i + 1) % count];
            let k0 = if i == 0 && !self.is_looped {
                k1
            } else {
                &self.keyframes[(i + count - 1) % count]
            };
            let k3 = if !self.is_looped && i == total_points - 1 {
                k2
            } else {
                &self.keyframes[(i + 2) % count]
            };

            let segment_start_dist = current_dist;
            let (p0, p1, p2, p3, _, _, cross_pair_opt, valid_link) =
                Self::stitched_segment_points(k0, k1, k2, k3, entities);

            if valid_link {
                let mut prev_pos_a = p1;
                let mut cur_sub = k1.subspace;
                let mut acc_xform = Mat4::IDENTITY;
                let mut crossed_cross_pair = false;

                for s in 1..=steps_per_segment {
                    let t = s as f32 / steps_per_segment as f32;
                    let pos_a = catmull_rom(p0, p1, p2, p3, t, k1.tension, k2.tension);
                    let dist_step = (pos_a - prev_pos_a).length();

                    if let Some((src_idx, dst_idx)) = cross_pair_opt {
                        let src = &entities[src_idx];
                        let dst = &entities[dst_idx];
                        let (_, _, n_src) = portal_axes(src);
                        let d_start = (p1 - src.pos).dot(n_src);
                        let eff_n_src = if src.portal_bidirectional && d_start < 0.0 {
                            -n_src
                        } else {
                            n_src
                        };
                        let d_prev = (prev_pos_a - src.pos).dot(eff_n_src);
                        let d_curr = (pos_a - src.pos).dot(eff_n_src);
                        if !crossed_cross_pair && d_curr < 0.0 {
                            crossed_cross_pair = true;
                            let m = compute_portal_transform(src, dst);
                            if d_prev >= 0.0 && (d_prev - d_curr).abs() > 1e-6 {
                                let frac = (d_prev / (d_prev - d_curr)).clamp(0.0, 1.0);
                                let hit_a = prev_pos_a + (pos_a - prev_pos_a) * frac;
                                raw_edges.push((prev_pos_a, hit_a, i, current_dist, cur_sub));
                                let hit_b = (m * hit_a.extend(1.0)).truncate();
                                let next_b = (m * pos_a.extend(1.0)).truncate();
                                raw_edges.push((hit_b, next_b, i, current_dist + dist_step * frac, dst.subspace));
                            } else {
                                let p_prev_b = (m * prev_pos_a.extend(1.0)).truncate();
                                let p_next_b = (m * pos_a.extend(1.0)).truncate();
                                raw_edges.push((p_prev_b, p_next_b, i, current_dist, dst.subspace));
                            }
                            cur_sub = dst.subspace;
                            acc_xform = m;
                        } else {
                            let w0 = (acc_xform * prev_pos_a.extend(1.0)).truncate();
                            let w1 = (acc_xform * pos_a.extend(1.0)).truncate();
                            raw_edges.push((w0, w1, i, current_dist, cur_sub));
                        }
                    } else {
                        let w_prev = (acc_xform * prev_pos_a.extend(1.0)).truncate();
                        let w_curr = (acc_xform * pos_a.extend(1.0)).truncate();
                        if !entities.is_empty() {
                            if let Some((src_idx, dst_idx, hit)) =
                                check_portal_crossing(w_prev, w_curr, cur_sub, entities)
                            {
                                let src = &entities[src_idx];
                                let dst = &entities[dst_idx];
                                let m = compute_portal_transform(src, dst);
                                raw_edges.push((w_prev, hit, i, current_dist, cur_sub));
                                let hit_b = (m * hit.extend(1.0)).truncate();
                                let w_curr_b = (m * w_curr.extend(1.0)).truncate();
                                cur_sub = dst.subspace;
                                acc_xform = m * acc_xform;
                                raw_edges.push((hit_b, w_curr_b, i, current_dist, cur_sub));
                            } else {
                                raw_edges.push((w_prev, w_curr, i, current_dist, cur_sub));
                            }
                        } else {
                            raw_edges.push((w_prev, w_curr, i, current_dist, cur_sub));
                        }
                    }

                    current_dist += dist_step;
                    prev_pos_a = pos_a;
                }
            }

            let segment_len = current_dist - segment_start_dist;
            kf_centers.push(segment_start_dist + segment_len * 0.5);

            let dt = if self.is_looped && i == count - 1 {
                self.loop_duration
            } else {
                k2.time - k1.time
            };

            let base_speed = if dt > 0.001 { segment_len / dt } else { 0.0 };
            kf_speeds.push(base_speed);
        }

        if raw_edges.is_empty() {
            return;
        }

        let mut velocities = Vec::with_capacity(raw_edges.len());
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;

        for &(_, _, seg_idx, dist, _) in &raw_edges {
            let step_vel = kf_speeds[seg_idx];
            let center_curr = kf_centers[seg_idx];

            let (idx_a, idx_b) = if dist < center_curr {
                (seg_idx as i32 - 1, seg_idx as i32)
            } else {
                (seg_idx as i32, seg_idx as i32 + 1)
            };

            let mut valid_interp = true;
            let mut smooth_vel = step_vel;

            if !self.is_looped {
                if idx_a < 0 {
                    smooth_vel = kf_speeds[0];
                    valid_interp = false;
                } else if idx_b >= kf_speeds.len() as i32 {
                    smooth_vel = *kf_speeds.last().unwrap();
                    valid_interp = false;
                }
            }

            if valid_interp {
                let a = idx_a.rem_euclid(kf_speeds.len() as i32) as usize;
                let b = idx_b.rem_euclid(kf_speeds.len() as i32) as usize;
                let dist_a = kf_centers[a];
                let mut dist_b = kf_centers[b];
                let mut curr_d_temp = dist;

                if self.is_looped && a == kf_speeds.len() - 1 && b == 0 {
                    if curr_d_temp < dist_a {
                        curr_d_temp += current_dist;
                    }
                    dist_b += current_dist;
                }

                let span = dist_b - dist_a;
                let mut factor = if span > 0.001 { (curr_d_temp - dist_a) / span } else { 0.0 };
                factor = factor.clamp(0.0, 1.0);
                factor = factor * factor * (3.0 - 2.0 * factor);

                let vel_a = kf_speeds[a];
                let vel_b = kf_speeds[b];
                smooth_vel = vel_a + (vel_b - vel_a) * factor;
            }

            let blend = self.keyframes[seg_idx].continuity;
            let final_vel = step_vel * (1.0 - blend) + smooth_vel * blend;
            velocities.push(final_vel);
            if final_vel < min_v { min_v = final_vel; }
            if final_vel > max_v { max_v = final_vel; }
        }

        if max_v - min_v < 0.001 {
            max_v = min_v + 1.0;
        }

        for (idx, &(p1, p2, _, _, sub)) in raw_edges.iter().enumerate() {
            let vel = velocities[idx];
            let t = (vel - min_v) / (max_v - min_v);
            let col_rgb = COLOR_VELOCITY_MIN.lerp(COLOR_VELOCITY_MAX, t);
            let color = Vec4::new(col_rgb.x, col_rgb.y, col_rgb.z, 1.0);
            self.baked_lines.push((p1, p2, color));
            self.baked_lines_subspace.push((p1, p2, color, sub));
        }
    }

    pub fn get_interpolated_state(&self, t: f32) -> (Vec3, f32, f32) {
        let (p, y, pt, _) = self.get_interpolated_state_with_portals(t, &[]);
        (p, y, pt)
    }

    /// Интерполирует состояние камеры с учётом подпространств и неевклидовых порталов.
    pub fn get_interpolated_state_with_portals(
        &self,
        mut t: f32,
        entities: &[Entity],
    ) -> (Vec3, f32, f32, u8) {
        if self.keyframes.is_empty() {
            return (Vec3::ZERO, 0.0, 0.0, 0);
        }
        let count = self.keyframes.len();
        if count == 1 {
            let k = &self.keyframes[0];
            return (k.pos_vec3(), k.yaw, k.pitch, k.subspace);
        }

        let total_dur = self.get_total_duration();
        if self.is_looped && total_dur > 0.0 {
            t = t.rem_euclid(total_dur);
        } else {
            if t <= self.keyframes[0].time {
                let k = &self.keyframes[0];
                return (k.pos_vec3(), k.yaw, k.pitch, k.subspace);
            }
            if t >= self.keyframes.last().unwrap().time {
                let k = self.keyframes.last().unwrap();
                return (k.pos_vec3(), k.yaw, k.pitch, k.subspace);
            }
        }

        let mut idx = None;
        for i in 0..(count - 1) {
            if t >= self.keyframes[i].time && t < self.keyframes[i + 1].time {
                idx = Some(i);
                break;
            }
        }
        let idx = idx.unwrap_or_else(|| {
            if self.is_looped && t >= self.keyframes.last().unwrap().time {
                count - 1
            } else if !self.is_looped {
                count - 2
            } else {
                count - 1
            }
        });

        let k1 = &self.keyframes[idx];
        let k2 = &self.keyframes[(idx + 1) % count];
        let k0 = if idx == 0 {
            if self.is_looped { self.keyframes.last().unwrap() } else { k1 }
        } else {
            &self.keyframes[idx - 1]
        };
        let k3 = if !self.is_looped && (idx + 2) >= count {
            k2
        } else {
            &self.keyframes[(idx + 2) % count]
        };

        let dt_curr = if idx == count - 1 {
            self.loop_duration
        } else {
            k2.time - k1.time
        };
        if dt_curr <= 0.0001 {
            return (k1.pos_vec3(), k1.yaw, k1.pitch, k1.subspace);
        }

        let (p0, p1, p2, p3, yaw2_a, pitch2_a, cross_pair_opt, valid_link) =
            Self::stitched_segment_points(k0, k1, k2, k3, entities);

        if !valid_link {
            let u_lin = ((t - k1.time) / dt_curr).clamp(0.0, 1.0);
            return if u_lin < 0.5 {
                (k1.pos_vec3(), k1.yaw, k1.pitch, k1.subspace)
            } else {
                (k2.pos_vec3(), k2.yaw, k2.pitch, k2.subspace)
            };
        }

        let dt_prev = if idx == 0 {
            if self.is_looped { self.loop_duration } else { dt_curr }
        } else {
            k1.time - k0.time
        }
        .max(0.001);

        let dt_next = if idx == count - 1 {
            self.keyframes[1].time - self.keyframes[0].time
        } else if idx == count - 2 {
            if self.is_looped { self.loop_duration } else { dt_curr }
        } else {
            k3.time - k2.time
        }
        .max(0.001);

        let dist_prev = (p1 - p0).length();
        let dist_curr = (p2 - p1).length();
        let dist_next = (p3 - p2).length();

        let v_prev = dist_prev / dt_prev;
        let v_curr = dist_curr / dt_curr;
        let v_next = dist_next / dt_next;

        let (slope_start, slope_end) = if v_curr < 0.0001 {
            (1.0, 1.0)
        } else {
            let v_start = (v_prev + v_curr) * 0.5;
            let v_end = (v_curr + v_next) * 0.5;
            (v_start / v_curr, v_end / v_curr)
        };

        let u_lin = ((t - k1.time) / dt_curr).clamp(0.0, 1.0);
        let v = u_lin;
        let v2 = v * v;
        let v3 = v2 * v;
        let u_smooth = (v3 - 2.0 * v2 + v) * slope_start + (-2.0 * v3 + 3.0 * v2) + (v3 - v2) * slope_end;
        let blend = k1.continuity;
        let u_final = (u_lin * (1.0 - blend) + u_smooth * blend).clamp(0.0, 1.0);

        let pos_a = catmull_rom(p0, p1, p2, p3, u_final, k1.tension, k2.tension);
        let yaw_a = lerp_angle(k1.yaw, yaw2_a, u_final);
        let pitch_a = lerp(k1.pitch, pitch2_a, u_final);

        if let Some((src_idx, dst_idx)) = cross_pair_opt {
            let src = &entities[src_idx];
            let dst = &entities[dst_idx];
            let (_, _, n_src) = portal_axes(src);
            let eff_n_src = if src.portal_bidirectional && (p1 - src.pos).dot(n_src) < 0.0 {
                -n_src
            } else {
                n_src
            };
            if (pos_a - src.pos).dot(eff_n_src) < 0.0 || u_final >= 0.9999 {
                let rad_y = yaw_a.to_radians();
                let rad_p = pitch_a.to_radians();
                let fwd_a = Vec3::new(rad_y.cos() * rad_p.cos(), rad_p.sin(), rad_y.sin() * rad_p.cos());
                let (pos_b, _, _, yaw_b, pitch_b) =
                    transform_camera_through_portal(src, dst, pos_a, fwd_a, Vec3::Y);
                return (pos_b, yaw_b, pitch_b, dst.subspace);
            }
            return (pos_a, yaw_a, pitch_a, k1.subspace);
        }

        // Одинаковое подпространство у k1 и k2: проверяем, не проходит ли кривая сквозь портал этого подпространства
        if !entities.is_empty() && u_final > 0.0 {
            const SUB_STEPS: usize = 20;
            let mut prev_pos_a = p1;
            let mut cur_sub = k1.subspace;
            let mut acc_xform = Mat4::IDENTITY;

            for s in 1..=SUB_STEPS {
                let u_step = (s as f32 / SUB_STEPS as f32) * u_final;
                let step_pos_a = catmull_rom(p0, p1, p2, p3, u_step, k1.tension, k2.tension);
                let w_prev = (acc_xform * prev_pos_a.extend(1.0)).truncate();
                let w_curr = (acc_xform * step_pos_a.extend(1.0)).truncate();
                if let Some((src_idx, dst_idx, _hit)) =
                    check_portal_crossing(w_prev, w_curr, cur_sub, entities)
                {
                    let m = compute_portal_transform(&entities[src_idx], &entities[dst_idx]);
                    cur_sub = entities[dst_idx].subspace;
                    acc_xform = m * acc_xform;
                }
                prev_pos_a = step_pos_a;
            }

            if cur_sub != k1.subspace || acc_xform != Mat4::IDENTITY {
                let final_pos = (acc_xform * pos_a.extend(1.0)).truncate();
                let rad_y = yaw_a.to_radians();
                let rad_p = pitch_a.to_radians();
                let fwd_a = Vec3::new(rad_y.cos() * rad_p.cos(), rad_p.sin(), rad_y.sin() * rad_p.cos());
                let fwd_out = acc_xform.transform_vector3(fwd_a).normalize_or_zero();
                let (out_yaw, out_pitch) = crate::tools::direction_to_yaw_pitch(fwd_out);
                return (final_pos, out_yaw, out_pitch, cur_sub);
            }
        }

        (pos_a, yaw_a, pitch_a, k1.subspace)
    }
}

pub struct CameraManager {
    pub paths: Vec<CameraPath>,
    pub active_slot: usize,
    pub selected_keyframes: HashSet<usize>,
    pub is_editing: bool,
    pub backup_pos: Option<Vec3>,
    pub backup_rot: Option<(f32, f32)>,
    pub hovered_kf: Option<usize>,
    pub rect_selecting: bool,
    pub rect_start: (f32, f32),
    pub rect_current: (f32, f32),
    pub is_modifying_continuous: bool,
}

impl CameraManager {
    pub fn new() -> Self {
        Self {
            paths: vec![CameraPath::new()],
            active_slot: 0,
            selected_keyframes: HashSet::new(),
            is_editing: false,
            backup_pos: None,
            backup_rot: None,
            hovered_kf: None,
            rect_selecting: false,
            rect_start: (0.0, 0.0),
            rect_current: (0.0, 0.0),
            is_modifying_continuous: false,
        }
    }

    pub fn add_camera_path(&mut self) -> usize {
        self.paths.push(CameraPath::new());
        let new_idx = self.paths.len() - 1;
        self.select_camera_path(new_idx);
        new_idx
    }

    pub fn select_camera_path(&mut self, idx: usize) {
        if self.paths.is_empty() {
            self.paths.push(CameraPath::new());
        }
        self.active_slot = idx.min(self.paths.len() - 1);
        self.selected_keyframes.clear();
        self.hovered_kf = None;
        self.is_editing = false;
        self.rect_selecting = false;
        self.is_modifying_continuous = false;
    }

    pub fn remove_camera_path(&mut self, idx: usize) {
        if idx >= self.paths.len() {
            return;
        }
        if self.paths.len() <= 1 {
            self.paths[0] = CameraPath::new();
            self.active_slot = 0;
        } else {
            self.paths.remove(idx);
            if self.active_slot >= self.paths.len() {
                self.active_slot = self.paths.len() - 1;
            } else if idx < self.active_slot {
                self.active_slot -= 1;
            }
        }
        self.selected_keyframes.clear();
        self.hovered_kf = None;
        self.is_editing = false;
        self.rect_selecting = false;
        self.is_modifying_continuous = false;
    }

    pub fn update_hover(&mut self, ray_origin: Vec3, ray_dir: Vec3) {
        if self.is_editing {
            self.hovered_kf = None;
            return;
        }

        let path = self.get_active_path();
        let mut best_dist = 100.0f32;
        let mut best_kf = None;

        for (i, kf) in path.keyframes.iter().enumerate() {
            let v = kf.pos_vec3() - ray_origin;
            let t = v.dot(ray_dir);
            if t > 0.0 {
                let closest_point_on_ray = ray_origin + ray_dir * t;
                let dist_to_kf = (closest_point_on_ray - kf.pos_vec3()).length();
                if dist_to_kf < 0.5 && t < best_dist {
                    best_dist = t;
                    best_kf = Some(i);
                }
            }
        }

        self.hovered_kf = best_kf;
    }

    pub fn update_continuous_axes(
        &mut self,
        dt: f32,
        dur_up: bool,
        dur_down: bool,
        tens_inc: bool,
        tens_dec: bool,
        ease_inc: bool,
        ease_dec: bool,
    ) -> bool {
        if self.selected_keyframes.is_empty() || self.is_editing {
            self.is_modifying_continuous = false;
            return false;
        }

        let is_changing = dur_up || dur_down || tens_inc || tens_dec || ease_inc || ease_dec;
        if !is_changing {
            self.is_modifying_continuous = false;
            return false;
        }

        if !self.is_modifying_continuous {
            self.push_undo();
            self.is_modifying_continuous = true;
        }

        let time_speed = 1.0 * dt;
        let param_speed = 0.5 * dt;
        let mut d_time = 0.0f32;
        let mut d_tension = 0.0f32;
        let mut d_continuity = 0.0f32;

        if dur_up { d_time += time_speed; }
        if dur_down { d_time -= time_speed; }
        if tens_inc { d_tension += param_speed; }
        if tens_dec { d_tension -= param_speed; }
        if ease_inc { d_continuity += param_speed; }
        if ease_dec { d_continuity -= param_speed; }

        let active_slot = self.active_slot;
        let path = &mut self.paths[active_slot];
        let mut changed = false;

        if d_time != 0.0 {
            let mut sorted_indices: Vec<usize> = self.selected_keyframes.iter().copied().collect();
            sorted_indices.sort_by_key(|&idx| idx);

            if let Some(&rep_idx) = sorted_indices.first() {
                let current_rep_dur = if rep_idx == 0 {
                    path.loop_duration
                } else {
                    path.keyframes[rep_idx].time - path.keyframes[rep_idx - 1].time
                };

                let min_limit = if rep_idx == 0 { 0.0 } else { 0.1 };
                let target_dur = (current_rep_dur + d_time).max(min_limit);

                for idx in sorted_indices {
                    let curr_dur = if idx == 0 {
                        path.loop_duration
                    } else {
                        path.keyframes[idx].time - path.keyframes[idx - 1].time
                    };
                    let diff = target_dur - curr_dur;
                    if diff.abs() > 0.0001 {
                        path.adjust_frame_duration(idx, diff);
                        changed = true;
                    }
                }
            }
        }

        if d_tension != 0.0 || d_continuity != 0.0 {
            for &idx in &self.selected_keyframes {
                if idx < path.keyframes.len() {
                    let kf = &mut path.keyframes[idx];
                    if d_tension != 0.0 {
                        kf.tension = (kf.tension + d_tension).clamp(0.0, 1.0);
                    }
                    if d_continuity != 0.0 {
                        kf.continuity = (kf.continuity + d_continuity).clamp(0.0, 2.0);
                    }
                    changed = true;
                }
            }
        }

        if changed {
            path.bake_visualization();
        }

        changed
    }

    pub fn get_active_path(&self) -> &CameraPath {
        let idx = self.active_slot.min(self.paths.len().saturating_sub(1));
        &self.paths[idx]
    }

    pub fn get_active_path_mut(&mut self) -> &mut CameraPath {
        if self.paths.is_empty() {
            self.paths.push(CameraPath::new());
        }
        let idx = self.active_slot.min(self.paths.len().saturating_sub(1));
        self.active_slot = idx;
        &mut self.paths[idx]
    }

    pub fn push_undo(&mut self) {
        let path = self.get_active_path_mut();
        if path.undo_stack.len() > 50 {
            path.undo_stack.remove(0);
        }
        let snap = path.create_snapshot();
        path.undo_stack.push(snap);
        path.redo_stack.clear();
    }

    pub fn to_data(&self) -> CineCamData {
        CineCamData {
            paths: self.paths.clone(),
            active_slot: self.active_slot,
        }
    }

    pub fn from_data(&mut self, data: CineCamData) {
        self.paths = data.paths;
        if self.paths.is_empty() {
            self.paths.push(CameraPath::new());
        }
        let mut active = data.active_slot.min(self.paths.len().saturating_sub(1));
        // Для старых проектов с 10 фиксированными слотами убираем неиспользуемые пустые слоты в хвосте
        if self.paths.len() == 10 {
            while self.paths.len() > 1 && self.paths.len() - 1 > active && self.paths.last().unwrap().keyframes.is_empty() {
                self.paths.pop();
            }
        }
        active = active.min(self.paths.len().saturating_sub(1));
        self.active_slot = active;
        for p in &mut self.paths {
            p.bake_visualization();
        }
        self.selected_keyframes.clear();
        self.is_editing = false;
        self.hovered_kf = None;
        self.rect_selecting = false;
        self.is_modifying_continuous = false;
        self.backup_pos = None;
        self.backup_rot = None;
    }
}