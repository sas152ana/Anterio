use glam::{Mat3, Mat4, Quat, Vec3};
use parking_lot::RwLock;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use super::entity::{DoorType, Entity, PolyhedronData};
use crate::math::{canonical_quat, quat_is_identity, Obb};
use crate::tools::DoorAnimation;

pub const MAX_POLY_OCCLUDERS: usize = 24;
pub const MAX_POLY_PLANES_PER_OBJ: usize = 28;

#[inline]
pub fn hash_uid(uid: &str) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in uid.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[derive(Debug, Clone)]
pub struct LightEntityInput {
    pub uid_hash: u64,
    pub group_hash: u64,
    pub subspace: u8,
    pub pos: Vec3,
    pub scale: Vec3,
    pub rot: [f32; 4],
    pub faces_colors: [[f32; 6]; 6],
    pub density: f32,
    pub is_hole: bool,
    pub is_portal: bool,
    pub is_door: bool,
    pub is_animating: bool,
    pub portal_target_hash: u64,
    pub portal_target_subspace: u8,
    pub portal_normal: [f32; 3],
    pub portal_up: [f32; 3],
    pub portal_bidirectional: bool,
    pub poly: Option<Arc<PolyhedronData>>,
}

impl LightEntityInput {
    #[inline]
    pub fn from_entity(ent: &Entity) -> Self {
        Self {
            uid_hash: hash_uid(&ent.uid),
            group_hash: ent.group_id.as_deref().map(hash_uid).unwrap_or(0),
            subspace: ent.subspace.min(9),
            pos: ent.pos,
            scale: ent.scale,
            rot: ent.rot,
            faces_colors: ent.faces_colors,
            density: ent.density,
            is_hole: ent.is_hole,
            is_portal: ent.is_portal,
            is_door: ent.is_door,
            is_animating: ent.is_animating,
            portal_target_hash: ent.portal_target_uid.as_deref().map(hash_uid).unwrap_or(0),
            portal_target_subspace: ent.portal_target_subspace.min(9),
            portal_normal: ent.portal_normal,
            portal_up: ent.portal_up,
            portal_bidirectional: ent.portal_bidirectional,
            poly: ent.poly.as_ref().map(|p| Arc::new(p.clone())),
        }
    }

    #[inline]
    pub fn rot_quat(&self) -> Quat {
        canonical_quat(Quat::from_array(self.rot))
    }

    #[inline]
    pub fn is_identity_rot(&self) -> bool {
        quat_is_identity(Quat::from_array(self.rot))
    }

    #[inline]
    pub fn get_aabb(&self) -> (Vec3, Vec3) {
        if let Some(ref p) = self.poly {
            if !p.verts.is_empty() {
                let mut mn = Vec3::splat(f32::INFINITY);
                let mut mx = Vec3::splat(f32::NEG_INFINITY);
                let is_id = self.is_identity_rot();
                let q = self.rot_quat();
                for &v in &p.verts {
                    let wp = if is_id {
                        self.pos + Vec3::from_array(v)
                    } else {
                        self.pos + q * Vec3::from_array(v)
                    };
                    mn = mn.min(wp);
                    mx = mx.max(wp);
                }
                return (mn, mx);
            }
        }
        if self.is_identity_rot() {
            let half = self.scale * 0.5;
            (self.pos - half, self.pos + half)
        } else {
            Obb::from_pos_scale_rot(self.pos, self.scale, self.rot_quat()).world_aabb()
        }
    }

    #[inline]
    pub fn portal_axes_raw(&self) -> (Vec3, Vec3, Vec3, f32, f32) {
        let mut normal = Vec3::from_array(self.portal_normal).normalize_or_zero();
        if normal.length_squared() < 0.5 {
            normal = Vec3::Z;
        }
        let raw_up = Vec3::from_array(self.portal_up).normalize_or_zero();
        let mut up = raw_up - normal * raw_up.dot(normal);
        if up.length_squared() < 0.1 {
            let fb = if normal.y.abs() < 0.9 { Vec3::Y } else { Vec3::NEG_Z };
            up = fb - normal * fb.dot(normal);
        }
        up = up.normalize_or_zero();
        let right = up.cross(normal).normalize_or_zero();
        let hw = (self.scale.x * right.x.abs()
            + self.scale.y * right.y.abs()
            + self.scale.z * right.z.abs())
            * 0.5;
        let hh = (self.scale.x * up.x.abs()
            + self.scale.y * up.y.abs()
            + self.scale.z * up.z.abs())
            * 0.5;
        (right, up, normal, hw, hh)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PortalAperture {
    pub center: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub normal: Vec3,
    pub hw: f32,
    pub hh: f32,
    pub bidirectional: bool,
    pub directional_mode: bool,
}

#[derive(Debug, Clone)]
pub struct VisibleLight {
    pub dist: f32,
    pub pos: Vec3,
    pub color: Vec3,
    pub intensity: f32,
    pub is_door_light: bool,
    pub portal_aperture_idx: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct VisibleAreaLight {
    pub dist: f32,
    pub score: f32,
    pub center: Vec3,
    pub half_u_vec: Vec3,
    pub half_v_vec: Vec3,
    pub face_normal: Vec3,
    pub color_lin: Vec3,
    pub range_sq: f32,
    pub is_door_light: bool,
    pub portal_aperture_idx: Option<usize>,
}

impl VisibleAreaLight {
    #[inline]
    pub fn closest_point(&self, p: Vec3) -> Vec3 {
        let rel = p - self.center;
        let hu2 = self.half_u_vec.length_squared();
        let hv2 = self.half_v_vec.length_squared();
        let tu = if hu2 > 1e-8 {
            (rel.dot(self.half_u_vec) / hu2).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let tv = if hv2 > 1e-8 {
            (rel.dot(self.half_v_vec) / hv2).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        self.center + self.half_u_vec * tu + self.half_v_vec * tv
    }

    #[inline]
    pub fn aabb(&self) -> (Vec3, Vec3) {
        let ext = self.half_u_vec.abs() + self.half_v_vec.abs();
        (self.center - ext, self.center + ext)
    }
}

#[derive(Debug, Clone)]
pub struct OccluderBox {
    pub min: Vec3,
    pub max: Vec3,
    pub color: [f32; 4], // RGB + Opacity
}

#[derive(Debug, Clone)]
pub struct RotOccluderBox {
    pub inv_mat: Mat4,
    pub min: Vec3,
    pub max: Vec3,
    pub color: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct PolyOccluder {
    pub aabb_min: Vec3,
    pub aabb_max: Vec3,
    pub color: [f32; 4],
    pub planes: Vec<[f32; 4]>,
}

#[derive(Debug, Clone, Default)]
pub struct SubspaceLightData {
    pub visible_lights: Vec<VisibleLight>,
    pub dynamic_lights: Vec<VisibleLight>,
    pub visible_area_lights: Vec<VisibleAreaLight>,
    pub dynamic_area_lights: Vec<VisibleAreaLight>,
    pub door_fill_lights: Vec<VisibleLight>,
    pub portal_apertures: Vec<PortalAperture>,
    pub occluders: Vec<OccluderBox>,
    pub rot_occluders: Vec<RotOccluderBox>,
    pub poly_occluders: Vec<PolyOccluder>,
    pub glass_occluders: Vec<OccluderBox>,
    pub occ_bounds_min: Vec3,
    pub occ_bounds_max: Vec3,
    pub light_box_data: Vec<[i32; 3]>,
    pub dyn_light_box_data: Vec<[i32; 3]>,
    pub area_light_box_data: Vec<[i32; 3]>,
    pub dyn_area_light_box_data: Vec<[i32; 3]>,
}

pub struct LightWorkerState {
    pub visible_lights: Vec<VisibleLight>,
    pub dynamic_lights: Vec<VisibleLight>,
    pub visible_area_lights: Vec<VisibleAreaLight>,
    pub dynamic_area_lights: Vec<VisibleAreaLight>,
    pub door_fill_lights: Vec<VisibleLight>,
    pub occluders: Vec<OccluderBox>,
    pub glass_occluders: Vec<OccluderBox>,
    pub occ_bounds_min: Vec3,
    pub occ_bounds_max: Vec3,
    pub light_box_data: Vec<[i32; 3]>,
    pub dyn_light_box_data: Vec<[i32; 3]>,
    pub area_light_box_data: Vec<[i32; 3]>,
    pub dyn_area_light_box_data: Vec<[i32; 3]>,
    pub subspaces: [SubspaceLightData; 10],
    pub calc_hz: u32,
}

impl LightWorkerState {
    #[inline]
    pub fn for_subspace(&self, subspace: u8) -> &SubspaceLightData {
        &self.subspaces[(subspace as usize).min(9)]
    }
}

pub struct LightWorker {
    pub state: Arc<RwLock<LightWorkerState>>,
    pub target_hz: Arc<AtomicU32>,
    pub active_subspace: Arc<AtomicU8>,
    pub extra_focus_points: Arc<RwLock<Vec<(u8, Vec3)>>>,
    wake: Arc<(Mutex<()>, Condvar)>,
    running: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LightWorker {
    pub fn new() -> Self {
        let state = Arc::new(RwLock::new(LightWorkerState {
            visible_lights: Vec::new(),
            dynamic_lights: Vec::new(),
            visible_area_lights: Vec::new(),
            dynamic_area_lights: Vec::new(),
            door_fill_lights: Vec::new(),
            occluders: Vec::new(),
            glass_occluders: Vec::new(),
            occ_bounds_min: Vec3::ZERO,
            occ_bounds_max: Vec3::ZERO,
            light_box_data: Vec::new(),
            dyn_light_box_data: Vec::new(),
            area_light_box_data: Vec::new(),
            dyn_area_light_box_data: Vec::new(),
            subspaces: std::array::from_fn(|_| SubspaceLightData::default()),
            calc_hz: 0,
        }));
        let running = Arc::new(AtomicBool::new(true));
        let target_hz = Arc::new(AtomicU32::new(45));
        let active_subspace = Arc::new(AtomicU8::new(0));
        let extra_focus_points = Arc::new(RwLock::new(Vec::new()));
        let wake = Arc::new((Mutex::new(()), Condvar::new()));

        Self {
            state,
            target_hz,
            active_subspace,
            extra_focus_points,
            wake,
            running,
            handle: None,
        }
    }

    #[inline]
    pub fn notify_wake(&self) {
        self.wake.1.notify_all();
    }

    #[inline]
    pub fn set_target_hz(&self, hz: u32) {
        self.target_hz.store(hz.clamp(10, 120), Ordering::Relaxed);
    }

    #[inline]
    pub fn set_active_subspace(&self, subspace: u8) {
        self.active_subspace.store(subspace.min(9), Ordering::Relaxed);
    }

    #[inline]
    pub fn set_extra_focus_points(&self, pts: &[(u8, Vec3)]) {
        let mut g = self.extra_focus_points.write();
        g.clear();
        g.extend_from_slice(pts);
    }

    #[inline]
    fn min_dist_to_focus(p: Vec3, focus_points: &[Vec3]) -> f32 {
        focus_points
            .iter()
            .map(|&fp| (p - fp).length())
            .fold(f32::INFINITY, f32::min)
    }

    #[inline]
    fn min_dist_sq_aabb_to_focus(min_p: Vec3, max_p: Vec3, focus_points: &[Vec3]) -> f32 {
        focus_points
            .iter()
            .map(|&fp| (fp.clamp(min_p, max_p) - fp).length_squared())
            .fold(f32::INFINITY, f32::min)
    }

    #[inline]
    fn make_area_light(
        center: Vec3,
        half_u_vec: Vec3,
        half_v_vec: Vec3,
        face_normal: Vec3,
        span_u: f32,
        span_v: f32,
        col: [f32; 6],
        is_door_light: bool,
        focus_points: &[Vec3],
    ) -> Option<VisibleAreaLight> {
        let emission = col[4];
        if emission <= 0.05 {
            return None;
        }
        let area = (span_u * span_v).max(0.001);
        let eff_scale = area.sqrt().clamp(0.30, 2.5);
        let gain = (28.0 / eff_scale).clamp(10.0, 82.0) * emission;
        let lin_rgb = Vec3::new(
            col[0].max(0.0).powf(2.2),
            col[1].max(0.0).powf(2.2),
            col[2].max(0.0).powf(2.2),
        );
        let color_lin = lin_rgb * gain;
        let single_face_power = (area * gain).sqrt().clamp(0.8, 8.0);
        let range = (5.5 + single_face_power * 4.2).clamp(6.5, 26.0);
        let mut area_light = VisibleAreaLight {
            dist: 0.0,
            score: 0.0,
            center,
            half_u_vec,
            half_v_vec,
            face_normal: face_normal.normalize_or_zero(),
            color_lin,
            range_sq: range * range,
            is_door_light,
            portal_aperture_idx: None,
        };
        let min_d = focus_points
            .iter()
            .map(|&fp| (area_light.closest_point(fp) - fp).length())
            .fold(f32::INFINITY, f32::min);
        if min_d > 65.0 {
            return None;
        }
        let facing_bonus = if focus_points
            .iter()
            .any(|&fp| (fp - area_light.center).dot(area_light.face_normal) >= -0.25)
        {
            1.0f32
        } else {
            2.6f32
        };
        area_light.dist = min_d;
        area_light.score =
            (min_d * facing_bonus) / ((emission + 0.35) * area.sqrt().clamp(0.4, 3.5));
        Some(area_light)
    }

    #[inline]
    fn process_entity_lighting(
        ent: &LightEntityInput,
        is_door_member: bool,
        focus_points: &[Vec3],
        anims_snapshot: &[(u64, DoorAnimation)],
        max_range_sq: f32,
        lights_local: &mut Vec<VisibleLight>,
        area_lights_local: &mut Vec<VisibleAreaLight>,
        occluders_local: &mut Vec<(f32, OccluderBox)>,
        rot_occluders_local: &mut Vec<(f32, RotOccluderBox)>,
        poly_occluders_local: &mut Vec<(f32, PolyOccluder)>,
    ) {
        let normals = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ];

        if ent.is_hole {
            return;
        }
        if ent.is_portal {
            if ent.portal_target_hash == 0 {
                return;
            }
            let (min_p, max_p) = ent.get_aabb();
            let dist_sq_aabb = Self::min_dist_sq_aabb_to_focus(min_p, max_p, focus_points);
            if dist_sq_aabb > max_range_sq {
                return;
            }
            let dist = dist_sq_aabb.sqrt();
            let ext = (max_p - min_p).max(Vec3::splat(0.01));
            let area_scale = ((ext.x * ext.y + ext.y * ext.z + ext.x * ext.z) * 0.3333).sqrt();
            let sort_score = dist / (1.0 + area_scale.min(6.0) * 0.25);
            let (pr, pu, pn, _, _) = ent.portal_axes_raw();
            let pad_world = pr.abs() * 0.025 + pu.abs() * 0.025;
            if ent.is_identity_rot() {
                let half_s = (ent.scale * 0.5).max(Vec3::splat(0.006)) + pad_world;
                occluders_local.push((
                    sort_score,
                    OccluderBox {
                        min: ent.pos - half_s,
                        max: ent.pos + half_s,
                        color: [0.0, 0.0, 0.0, 2.0],
                    },
                ));
            } else {
                let q = ent.rot_quat();
                let inv_q = q.inverse();
                let lr = (inv_q * pr).abs();
                let lu = (inv_q * pu).abs();
                let ln = (inv_q * pn).abs();
                let half_s = (ent.scale * 0.5)
                    + lr * 0.025
                    + lu * 0.025
                    + ln * 0.004;
                let inv_mat = Mat4::from_quat(inv_q) * Mat4::from_translation(-ent.pos);
                rot_occluders_local.push((
                    sort_score,
                    RotOccluderBox {
                        inv_mat,
                        min: -half_s,
                        max: half_s,
                        color: [0.0, 0.0, 0.0, 2.0],
                    },
                ));
            }
            return;
        }

        if ent.is_animating {
            if let Some((_, anim)) = anims_snapshot.iter().find(|(uh, _)| *uh == ent.uid_hash) {
                let is_slide = anim.door_type == DoorType::Slide;
                let eased = anim.eased_progress();
                let slide_offset = if is_slide {
                    anim.slide_displacement * eased
                } else {
                    Vec3::ZERO
                };
                let rot_mat = if !is_slide {
                    Mat3::from_axis_angle(anim.axis, (anim.target_delta * eased).to_radians())
                } else {
                    Mat3::IDENTITY
                };
                let ent_q = ent.rot_quat();
                let xform_pt = |lp: Vec3| -> Vec3 {
                    let wp = anim.original_pos + ent_q * lp;
                    if is_slide {
                        wp + slide_offset
                    } else {
                        anim.pivot + rot_mat * (wp - anim.pivot)
                    }
                };
                let xform_n = |ln: Vec3| -> Vec3 {
                    let wn = ent_q * ln;
                    (if is_slide { wn } else { rot_mat * wn }).normalize_or_zero()
                };

                if let Some(ref poly) = ent.poly {
                    let mut sum_cw = Vec3::ZERO;
                    let mut sum_a = 0.0f32;
                    let mut sum_emit = 0.0f32;
                    let mut planes = Vec::with_capacity(poly.faces.len().min(MAX_POLY_PLANES_PER_OBJ));

                    for f in &poly.faces {
                        let c = f.color;
                        let a = c[3].clamp(0.0, 1.0);
                        sum_cw += Vec3::new(c[0], c[1], c[2]) * a;
                        sum_a += a;
                        sum_emit += c[4];

                        let wn = xform_n(Vec3::from_array(f.normal));
                        if f.indices.len() >= 3 {
                            let mut f_center = Vec3::ZERO;
                            for &vi in &f.indices {
                                f_center += Vec3::from_array(poly.verts[vi as usize]);
                            }
                            f_center /= f.indices.len() as f32;
                            let wp_c = xform_pt(f_center);
                            if c[4] > 0.05 {
                                let lp_out = wp_c + wn * 0.05;
                                let dist = Self::min_dist_to_focus(lp_out, focus_points);
                                if dist <= 55.0 {
                                    lights_local.push(VisibleLight {
                                        dist,
                                        pos: lp_out,
                                        color: Vec3::new(c[0], c[1], c[2]),
                                        intensity: c[4],
                                        is_door_light: true,
                                        portal_aperture_idx: None,
                                    });
                                }
                            }
                            if planes.len() < MAX_POLY_PLANES_PER_OBJ {
                                planes.push([wn.x, wn.y, wn.z, wn.dot(wp_c)]);
                            }
                        }
                    }

                    let fc_len = poly.faces.len().max(1) as f32;
                    let avg_a = sum_a / fc_len;
                    let avg_emit = sum_emit / fc_len;
                    let all_emissive = !poly.faces.is_empty() && poly.faces.iter().all(|f| f.color[4] > 0.05);
                    let avg_col = if sum_a > 0.001 { sum_cw / sum_a } else { Vec3::ONE };
                    let skip_emissive_poly_door = avg_a >= 0.95 && (avg_emit > 0.25 || all_emissive);
                    if is_slide && !skip_emissive_poly_door && avg_a >= 0.01 && ent.density >= 0.01 && anim.original_scale.max_element() >= 0.15 {
                        let mut mn = Vec3::splat(f32::INFINITY);
                        let mut mx = Vec3::splat(f32::NEG_INFINITY);
                        for &v in &poly.verts {
                            let wp = xform_pt(Vec3::from_array(v));
                            mn = mn.min(wp);
                            mx = mx.max(wp);
                        }
                        let dist = Self::min_dist_sq_aabb_to_focus(mn, mx, focus_points).sqrt();
                        poly_occluders_local.push((
                            dist,
                            PolyOccluder {
                                aabb_min: mn,
                                aabb_max: mx,
                                color: [avg_col.x, avg_col.y, avg_col.z, avg_a * ent.density],
                                planes,
                            },
                        ));
                    }
                    return;
                }

                let half_scale = anim.original_scale * 0.5;
                let mut sum_col_weighted = Vec3::ZERO;
                let mut sum_alpha = 0.0f32;
                let mut sum_emit = 0.0f32;
                let mut all_emissive = true;
                for i in 0..6 {
                    let c = ent.faces_colors[i];
                    let a = c[3].clamp(0.0, 1.0);
                    sum_col_weighted += Vec3::new(c[0], c[1], c[2]) * a;
                    sum_alpha += a;
                    sum_emit += c[4];
                    if c[4] <= 0.05 {
                        all_emissive = false;
                    }
                }
                let avg_alpha = sum_alpha / 6.0;
                let avg_emit = sum_emit / 6.0;
                let avg_col = if sum_alpha > 0.001 {
                    sum_col_weighted / sum_alpha
                } else {
                    Vec3::ONE
                };

                for i in 0..6 {
                    let col = ent.faces_colors[i];
                    if col[4] > 0.05 {
                        let (u_ax, v_ax, span_u, span_v) = match i {
                            0 => (Vec3::NEG_Z, Vec3::Y, anim.original_scale.z, anim.original_scale.y),
                            1 => (Vec3::Z, Vec3::Y, anim.original_scale.z, anim.original_scale.y),
                            2 => (Vec3::Z, Vec3::X, anim.original_scale.z, anim.original_scale.x),
                            3 => (Vec3::X, Vec3::Z, anim.original_scale.x, anim.original_scale.z),
                            4 => (Vec3::X, Vec3::Y, anim.original_scale.x, anim.original_scale.y),
                            _ => (Vec3::NEG_X, Vec3::Y, anim.original_scale.x, anim.original_scale.y),
                        };
                        let orig_center = anim.original_pos + ent_q * (normals[i] * half_scale);
                        let world_n0 = ent_q * normals[i];
                        let world_u0 = ent_q * (u_ax * (span_u * 0.5));
                        let world_v0 = ent_q * (v_ax * (span_v * 0.5));
                        let (f_center, f_norm, f_hu, f_hv) = if is_slide {
                            (orig_center + slide_offset, world_n0, world_u0, world_v0)
                        } else {
                            (
                                anim.pivot + rot_mat * (orig_center - anim.pivot),
                                rot_mat * world_n0,
                                rot_mat * world_u0,
                                rot_mat * world_v0,
                            )
                        };
                        if let Some(al) = Self::make_area_light(
                            f_center,
                            f_hu,
                            f_hv,
                            f_norm,
                            span_u,
                            span_v,
                            col,
                            true,
                            focus_points,
                        ) {
                            area_lights_local.push(al);
                        }
                    }
                }

                let skip_emissive_door_occ = avg_alpha >= 0.95 && (avg_emit > 0.25 || all_emissive);
                if is_slide && !skip_emissive_door_occ && avg_alpha >= 0.01 && ent.density >= 0.01 && anim.original_scale.max_element() >= 0.15 {
                    let cur_pos = anim.original_pos + slide_offset;
                    if ent.is_identity_rot() {
                        let min_p = cur_pos - half_scale;
                        let max_p = cur_pos + half_scale;
                        let dist = Self::min_dist_sq_aabb_to_focus(min_p, max_p, focus_points).sqrt();
                        occluders_local.push((
                            dist,
                            OccluderBox {
                                min: min_p,
                                max: max_p,
                                color: [avg_col.x, avg_col.y, avg_col.z, avg_alpha * ent.density],
                            },
                        ));
                    } else {
                        let dist = Self::min_dist_to_focus(cur_pos, focus_points);
                        let inv_mat = Mat4::from_quat(ent_q.inverse()) * Mat4::from_translation(-cur_pos);
                        rot_occluders_local.push((
                            dist,
                            RotOccluderBox {
                                inv_mat,
                                min: -half_scale,
                                max: half_scale,
                                color: [avg_col.x, avg_col.y, avg_col.z, avg_alpha * ent.density],
                            },
                        ));
                    }
                }
            }
            return;
        }

        let (min_p, max_p) = ent.get_aabb();
        let dist_sq_aabb = Self::min_dist_sq_aabb_to_focus(min_p, max_p, focus_points);
        if dist_sq_aabb > max_range_sq {
            return;
        }

        if let Some(ref poly) = ent.poly {
            let ent_q = ent.rot_quat();
            let is_id_rot = ent.is_identity_rot();
            let mut sum_cw = Vec3::ZERO;
            let mut sum_a = 0.0f32;
            let mut sum_emit = 0.0f32;
            let mut all_emissive = !poly.faces.is_empty();
            let mut planes = Vec::with_capacity(poly.faces.len().min(MAX_POLY_PLANES_PER_OBJ));

            struct PolyLightGrp {
                rgb: [u8; 3],
                pos_sum: Vec3,
                norm_sum: Vec3,
                area_sum: f32,
                emit_sum: f32,
                count: f32,
            }
            let mut light_groups: Vec<PolyLightGrp> = Vec::new();

            for f in &poly.faces {
                if f.indices.len() < 3 {
                    continue;
                }
                let col = f.color;
                let a = col[3].clamp(0.0, 1.0);
                sum_cw += Vec3::new(col[0], col[1], col[2]) * a;
                sum_a += a;
                sum_emit += col[4];
                if col[4] <= 0.05 {
                    all_emissive = false;
                }

                let ln = Vec3::from_array(f.normal).normalize_or_zero();
                let wn = if is_id_rot { ln } else { (ent_q * ln).normalize_or_zero() };
                let mut l_center = Vec3::ZERO;
                for &vi in &f.indices {
                    l_center += Vec3::from_array(poly.verts[vi as usize]);
                }
                l_center /= f.indices.len() as f32;
                let w_center = if is_id_rot { ent.pos + l_center } else { ent.pos + ent_q * l_center };

                if planes.len() < MAX_POLY_PLANES_PER_OBJ {
                    planes.push([wn.x, wn.y, wn.z, wn.dot(w_center)]);
                }

                if col[4] > 0.05 {
                    let v0 = Vec3::from_array(poly.verts[f.indices[0] as usize]);
                    let mut area = 0.0f32;
                    for i in 1..(f.indices.len() - 1) {
                        let va = Vec3::from_array(poly.verts[f.indices[i] as usize]) - v0;
                        let vb = Vec3::from_array(poly.verts[f.indices[i + 1] as usize]) - v0;
                        area += 0.5 * va.cross(vb).length();
                    }
                    let key = [
                        (col[0] * 100.0).round() as u8,
                        (col[1] * 100.0).round() as u8,
                        (col[2] * 100.0).round() as u8,
                    ];
                    if let Some(grp) = light_groups.iter_mut().find(|g| {
                        g.rgb == key && (g.norm_sum / g.count.max(1.0)).normalize_or_zero().dot(wn) > 0.45
                    }) {
                        grp.pos_sum += w_center;
                        grp.norm_sum += wn;
                        grp.area_sum += area;
                        grp.emit_sum += col[4];
                        grp.count += 1.0;
                    } else {
                        light_groups.push(PolyLightGrp {
                            rgb: key,
                            pos_sum: w_center,
                            norm_sum: wn,
                            area_sum: area,
                            emit_sum: col[4],
                            count: 1.0,
                        });
                    }
                }
            }

            for g in light_groups {
                let wn = (g.norm_sum / g.count).normalize_or_zero();
                let light_pos = (g.pos_sum / g.count) + wn * 0.05;
                let avg_int = g.emit_sum / g.count;
                let size_boost = g.area_sum.sqrt().clamp(0.65, 2.0);
                let final_intensity = avg_int * (1.0 + (g.count - 1.0) * 0.25) * size_boost;
                let dist = Self::min_dist_to_focus(light_pos, focus_points);
                lights_local.push(VisibleLight {
                    dist,
                    pos: light_pos,
                    color: Vec3::new(
                        g.rgb[0] as f32 / 100.0,
                        g.rgb[1] as f32 / 100.0,
                        g.rgb[2] as f32 / 100.0,
                    ),
                    intensity: final_intensity,
                    is_door_light: is_door_member,
                    portal_aperture_idx: None,
                });
            }

            let mut min_fa = 1.0f32;
            let mut max_fa = 0.0f32;
            for f in &poly.faces {
                let a = f.color[3].clamp(0.0, 1.0);
                min_fa = min_fa.min(a);
                max_fa = max_fa.max(a);
            }
            let is_mixed_trans = !is_door_member && ent.density >= 0.99 && min_fa < 0.98 && max_fa >= 0.98;
            let fc_len = poly.faces.len().max(1) as f32;
            let avg_alpha = sum_a / fc_len;
            let avg_emit = sum_emit / fc_len;
            let avg_col = if sum_a > 0.001 { sum_cw / sum_a } else { Vec3::ONE };
            let ext = max_p - min_p;
            let max_dim = ext.max_element();
            let is_glass = avg_alpha < 0.95;
            let skip_tiny = if is_mixed_trans {
                true
            } else if is_glass {
                max_dim < 0.15
            } else if is_door_member {
                max_dim < 0.15 || avg_emit > 0.25 || all_emissive
            } else {
                max_dim < 0.25 || avg_emit > 0.25 || all_emissive
            };

            if !skip_tiny && avg_alpha >= 0.01 && ent.density >= 0.01 && planes.len() >= 4 {
                let opacity = avg_alpha * ent.density;
                let dist = dist_sq_aabb.sqrt();
                let area_scale = ((ext.x * ext.y + ext.y * ext.z + ext.x * ext.z) * 0.3333).sqrt();
                let size_boost = area_scale.min(6.0) * 0.25;
                let sort_score = dist / (1.0 + size_boost);
                poly_occluders_local.push((
                    sort_score,
                    PolyOccluder {
                        aabb_min: min_p,
                        aabb_max: max_p,
                        color: [avg_col.x, avg_col.y, avg_col.z, opacity],
                        planes,
                    },
                ));
            }
            return;
        }

        let mut has_emission = false;
        for i in 0..6 {
            if ent.faces_colors[i][4] > 0.05 {
                has_emission = true;
                break;
            }
        }

        if has_emission {
            let half_scale = ent.scale * 0.5;
            let ent_q = ent.rot_quat();
            let is_id_rot = ent.is_identity_rot();
            let is_area_emitter = is_door_member || ent.scale.max_element() > 3.5;

            if is_area_emitter {
                for i in 0..6 {
                    let col = ent.faces_colors[i];
                    if col[4] <= 0.05 {
                        continue;
                    }
                    let local_n = normals[i];
                    let (u_ax, v_ax, span_u, span_v) = match i {
                        0 => (Vec3::NEG_Z, Vec3::Y, ent.scale.z, ent.scale.y),
                        1 => (Vec3::Z, Vec3::Y, ent.scale.z, ent.scale.y),
                        2 => (Vec3::Z, Vec3::X, ent.scale.z, ent.scale.x),
                        3 => (Vec3::X, Vec3::Z, ent.scale.x, ent.scale.z),
                        4 => (Vec3::X, Vec3::Y, ent.scale.x, ent.scale.y),
                        _ => (Vec3::NEG_X, Vec3::Y, ent.scale.x, ent.scale.y),
                    };
                    let l_hu = u_ax * (span_u * 0.5);
                    let l_hv = v_ax * (span_v * 0.5);
                    let (f_center, f_norm, f_hu, f_hv) = if is_id_rot {
                        (ent.pos + local_n * half_scale, local_n, l_hu, l_hv)
                    } else {
                        (
                            ent.pos + ent_q * (local_n * half_scale),
                            ent_q * local_n,
                            ent_q * l_hu,
                            ent_q * l_hv,
                        )
                    };
                    if let Some(al) = Self::make_area_light(
                        f_center,
                        f_hu,
                        f_hv,
                        f_norm,
                        span_u,
                        span_v,
                        col,
                        is_door_member,
                        focus_points,
                    ) {
                        area_lights_local.push(al);
                    }
                }
            } else {
                let mut color_groups: Vec<([u8; 3], Vec<Vec3>, f32)> = Vec::new();
                for i in 0..6 {
                    let col = ent.faces_colors[i];
                    let emission = col[4];
                    if emission > 0.05 {
                        let key = [
                            (col[0] * 100.0).round() as u8,
                            (col[1] * 100.0).round() as u8,
                            (col[2] * 100.0).round() as u8,
                        ];
                        if let Some(grp) = color_groups.iter_mut().find(|g| g.0 == key) {
                            grp.1.push(normals[i]);
                            grp.2 += emission;
                        } else {
                            color_groups.push((key, vec![normals[i]], emission));
                        }
                    }
                }

                for (rgb_key, norm_list, total_intensity) in color_groups {
                    let count = norm_list.len() as f32;
                    let mut avg_normal = Vec3::ZERO;
                    for n in &norm_list {
                        avg_normal += *n;
                    }
                    let norm_len = avg_normal.length();
                    let local_norm = if norm_len > 0.001 { avg_normal / norm_len } else { Vec3::ZERO };

                    let surface_offset = if is_id_rot {
                        local_norm * half_scale
                    } else {
                        ent_q * (local_norm * half_scale)
                    };
                    let world_norm = if is_id_rot {
                        local_norm
                    } else {
                        (ent_q * local_norm).normalize_or_zero()
                    };
                    let light_pos = ent.pos + surface_offset + world_norm * 0.05;

                    let avg_int = total_intensity / count;
                    let avg_dim = (ent.scale.x + ent.scale.y + ent.scale.z) * 0.3333;
                    let size_boost = avg_dim.sqrt().clamp(0.65, 2.0);
                    let final_intensity = avg_int * (1.0 + (count - 1.0) * 0.25) * size_boost;
                    let dist = Self::min_dist_to_focus(light_pos, focus_points);

                    lights_local.push(VisibleLight {
                        dist,
                        pos: light_pos,
                        color: Vec3::new(
                            rgb_key[0] as f32 / 100.0,
                            rgb_key[1] as f32 / 100.0,
                            rgb_key[2] as f32 / 100.0,
                        ),
                        intensity: final_intensity,
                        is_door_light: false,
                        portal_aperture_idx: None,
                    });
                }
            }
        }

        let mut sum_col_weighted = Vec3::ZERO;
        let mut sum_alpha = 0.0f32;
        let mut sum_emit = 0.0f32;
        let mut min_fa = 1.0f32;
        let mut max_fa = 0.0f32;
        for i in 0..6 {
            let c = ent.faces_colors[i];
            let a = c[3].clamp(0.0, 1.0);
            sum_col_weighted += Vec3::new(c[0], c[1], c[2]) * a;
            sum_alpha += a;
            sum_emit += c[4];
            min_fa = min_fa.min(a);
            max_fa = max_fa.max(a);
        }
        let is_mixed_trans = !is_door_member && ent.density >= 0.99 && min_fa < 0.98 && max_fa >= 0.98;
        let avg_alpha = sum_alpha / 6.0;
        let avg_emit = sum_emit / 6.0;
        let avg_col = if sum_alpha > 0.001 {
            sum_col_weighted / sum_alpha
        } else {
            Vec3::ONE
        };

        let max_dim = ent.scale.max_element();
        let is_glass = avg_alpha < 0.95;
        let all_emissive = ent.faces_colors.iter().all(|c| c[4] > 0.05);
        let skip_tiny_occluder = if is_mixed_trans {
            true
        } else if is_glass {
            max_dim < 0.15
        } else if is_door_member {
            max_dim < 0.15 || avg_emit > 0.25 || all_emissive
        } else {
            max_dim < 0.25 || avg_emit > 0.25 || all_emissive
        };
        if !skip_tiny_occluder && avg_alpha >= 0.01 && ent.density >= 0.01 {
            let opacity = avg_alpha * ent.density;
            let dist = dist_sq_aabb.sqrt();
            let area_scale = ((ent.scale.x * ent.scale.y
                + ent.scale.y * ent.scale.z
                + ent.scale.x * ent.scale.z)
                * 0.3333)
                .sqrt();
            let size_boost = area_scale.min(6.0) * 0.25;
            let sort_score = dist / (1.0 + size_boost);
            if ent.is_identity_rot() {
                occluders_local.push((
                    sort_score,
                    OccluderBox {
                        min: min_p,
                        max: max_p,
                        color: [avg_col.x, avg_col.y, avg_col.z, opacity],
                    },
                ));
            } else {
                let half_s = ent.scale * 0.5;
                let inv_mat = Mat4::from_quat(ent.rot_quat().inverse()) * Mat4::from_translation(-ent.pos);
                rot_occluders_local.push((
                    sort_score,
                    RotOccluderBox {
                        inv_mat,
                        min: -half_s,
                        max: half_s,
                        color: [avg_col.x, avg_col.y, avg_col.z, opacity],
                    },
                ));
            }
        }
    }

    fn compute_lighting_snapshot_inputs_multi_full(
        entities: &[LightEntityInput],
        focus_points: &[Vec3],
        anims_snapshot: &[(u64, DoorAnimation)],
        lights_out: &mut Vec<VisibleLight>,
        area_lights_out: &mut Vec<VisibleAreaLight>,
        occluders_scratch: &mut Vec<(f32, OccluderBox)>,
        rot_occluders_scratch: &mut Vec<(f32, RotOccluderBox)>,
        poly_occluders_scratch: &mut Vec<(f32, PolyOccluder)>,
    ) -> (
        Vec<OccluderBox>,
        Vec<RotOccluderBox>,
        Vec<PolyOccluder>,
        Vec<VisibleAreaLight>,
    ) {
        lights_out.clear();
        area_lights_out.clear();
        occluders_scratch.clear();
        rot_occluders_scratch.clear();
        poly_occluders_scratch.clear();
        let max_range_sq = 65.0 * 65.0;

        let mut door_groups: Vec<u64> = Vec::new();
        for e in entities {
            if e.is_door && e.group_hash != 0 && !door_groups.contains(&e.group_hash) {
                door_groups.push(e.group_hash);
            }
        }

        if entities.len() >= 128 {
            let chunk_results: Vec<(
                Vec<VisibleLight>,
                Vec<VisibleAreaLight>,
                Vec<(f32, OccluderBox)>,
                Vec<(f32, RotOccluderBox)>,
                Vec<(f32, PolyOccluder)>,
            )> = entities
                .par_chunks(64)
                .map(|chunk| {
                    let mut l_loc = Vec::new();
                    let mut a_loc = Vec::new();
                    let mut o_loc = Vec::new();
                    let mut r_loc = Vec::new();
                    let mut p_loc = Vec::new();
                    for ent in chunk {
                        let is_dm = ent.is_door
                            || (ent.group_hash != 0 && door_groups.contains(&ent.group_hash));
                        Self::process_entity_lighting(
                            ent,
                            is_dm,
                            focus_points,
                            anims_snapshot,
                            max_range_sq,
                            &mut l_loc,
                            &mut a_loc,
                            &mut o_loc,
                            &mut r_loc,
                            &mut p_loc,
                        );
                    }
                    (l_loc, a_loc, o_loc, r_loc, p_loc)
                })
                .collect();

            for (l_loc, a_loc, o_loc, r_loc, p_loc) in chunk_results {
                lights_out.extend(l_loc);
                area_lights_out.extend(a_loc);
                occluders_scratch.extend(o_loc);
                rot_occluders_scratch.extend(r_loc);
                poly_occluders_scratch.extend(p_loc);
            }
        } else {
            for ent in entities {
                let is_dm =
                    ent.is_door || (ent.group_hash != 0 && door_groups.contains(&ent.group_hash));
                Self::process_entity_lighting(
                    ent,
                    is_dm,
                    focus_points,
                    anims_snapshot,
                    max_range_sq,
                    lights_out,
                    area_lights_out,
                    occluders_scratch,
                    rot_occluders_scratch,
                    poly_occluders_scratch,
                );
            }
        }

        lights_out.sort_unstable_by(|a, b| {
            let sa = a.dist / (a.intensity + 0.35);
            let sb = b.dist / (b.intensity + 0.35);
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        });
        let max_active_lights = crate::config::MAX_POINT_LIGHTS.min(28);
        if lights_out.len() > max_active_lights {
            lights_out.truncate(max_active_lights);
        }

        area_lights_out.sort_unstable_by(|a, b| a.score.total_cmp(&b.score));
        let max_area = crate::config::MAX_AREA_LIGHTS;
        let dyn_area_lights: Vec<VisibleAreaLight> = area_lights_out
            .iter()
            .filter(|l| l.is_door_light)
            .take(max_area)
            .cloned()
            .collect();
        if area_lights_out.len() > max_area {
            area_lights_out.truncate(max_area);
        }

        occluders_scratch
            .sort_unstable_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let occs = occluders_scratch
            .drain(..)
            .take(crate::config::MAX_OCCLUDERS)
            .map(|o| o.1)
            .collect();

        rot_occluders_scratch
            .sort_unstable_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let rot_occs = rot_occluders_scratch
            .drain(..)
            .take(crate::config::MAX_ROT_OCCLUDERS)
            .map(|o| o.1)
            .collect();

        poly_occluders_scratch
            .sort_unstable_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let poly_occs = poly_occluders_scratch
            .drain(..)
            .take(MAX_POLY_OCCLUDERS)
            .map(|o| o.1)
            .collect();

        (occs, rot_occs, poly_occs, dyn_area_lights)
    }

    pub fn pack_occluders_for_light(pos: Vec3, range_sq: f32, occluders: &[OccluderBox]) -> [i32; 3] {
        if occluders.is_empty() {
            return [0, 0, 0];
        }
        let mut hits: Vec<(f32, i32)> = Vec::with_capacity(16);
        for (b_idx, occ) in occluders.iter().enumerate() {
            if pos.x >= occ.min.x - 0.01
                && pos.x <= occ.max.x + 0.01
                && pos.y >= occ.min.y - 0.01
                && pos.y <= occ.max.y + 0.01
                && pos.z >= occ.min.z - 0.01
                && pos.z <= occ.max.z + 0.01
            {
                continue;
            }
            let cp = pos.clamp(occ.min, occ.max);
            let d2 = (cp - pos).length_squared();
            if d2 <= range_sq {
                hits.push((d2, b_idx as i32));
            }
        }
        hits.sort_unstable_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut arr = [0i32; 11];
        let count = hits.len().min(11);
        for k in 0..count {
            arr[k] = hits[k].1 & 63;
        }
        let px = (count as i32) | (arr[0] << 8) | (arr[1] << 16) | (arr[2] << 24);
        let py = arr[3] | (arr[4] << 8) | (arr[5] << 16) | (arr[6] << 24);
        let pz = arr[7] | (arr[8] << 8) | (arr[9] << 16) | (arr[10] << 24);
        [px, py, pz]
    }

    pub fn pack_occluders_for_area_light(
        center: Vec3,
        face_normal: Vec3,
        area_min: Vec3,
        area_max: Vec3,
        range_sq: f32,
        occluders: &[OccluderBox],
    ) -> [i32; 3] {
        if occluders.is_empty() {
            return [0, 0, 0];
        }
        let mut hits: Vec<(f32, i32)> = Vec::with_capacity(16);
        for (b_idx, occ) in occluders.iter().enumerate() {
            let occ_c = (occ.min + occ.max) * 0.5;
            let occ_h = (occ.max - occ.min) * 0.5;
            let max_d_front = (occ_c - center).dot(face_normal)
                + occ_h.x * face_normal.x.abs()
                + occ_h.y * face_normal.y.abs()
                + occ_h.z * face_normal.z.abs();
            if max_d_front <= 0.005 {
                continue;
            }
            let dx = (occ.min.x - area_max.x).max(area_min.x - occ.max.x).max(0.0);
            let dy = (occ.min.y - area_max.y).max(area_min.y - occ.max.y).max(0.0);
            let dz = (occ.min.z - area_max.z).max(area_min.z - occ.max.z).max(0.0);
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 <= range_sq {
                hits.push((d2, b_idx as i32));
            }
        }
        hits.sort_unstable_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut arr = [0i32; 11];
        let count = hits.len().min(11);
        for k in 0..count {
            arr[k] = hits[k].1 & 63;
        }
        let px = (count as i32) | (arr[0] << 8) | (arr[1] << 16) | (arr[2] << 24);
        let py = arr[3] | (arr[4] << 8) | (arr[5] << 16) | (arr[6] << 24);
        let pz = arr[7] | (arr[8] << 8) | (arr[9] << 16) | (arr[10] << 24);
        [px, py, pz]
    }

    fn build_area_light_boxes(
        areas: &[VisibleAreaLight],
        occluders: &[OccluderBox],
    ) -> Vec<[i32; 3]> {
        if occluders.is_empty() {
            return vec![[0; 3]; areas.len()];
        }
        areas
            .par_iter()
            .map(|al| {
                let (a_min, a_max) = al.aabb();
                Self::pack_occluders_for_area_light(
                    al.center,
                    al.face_normal,
                    a_min,
                    a_max,
                    al.range_sq,
                    occluders,
                )
            })
            .collect()
    }

    fn build_bounds_and_per_light_boxes(
        lights: &[VisibleLight],
        occluders: &[OccluderBox],
    ) -> (Vec3, Vec3, Vec<[i32; 3]>) {
        if occluders.is_empty() {
            return (Vec3::ZERO, Vec3::ZERO, vec![[0; 3]; lights.len()]);
        }

        let mut b_min = Vec3::splat(f32::INFINITY);
        let mut b_max = Vec3::splat(f32::NEG_INFINITY);
        for o in occluders {
            b_min = b_min.min(o.min);
            b_max = b_max.max(o.max);
        }

        // Параллельно через rayon упаковываем (count + до 11 ближайших индексов окклюдеров) в ivec3 на источник света
        let packed: Vec<[i32; 3]> = lights
            .par_iter()
            .map(|l| {
                let col = l.color * (l.intensity * 1.9);
                let max_c = col.x.max(col.y).max(col.z).max(0.01);
                let target_inv = (max_c / 0.04 - 1.0).max(0.0);
                let range = ((-0.12 + (0.0144 + 4.0 * 0.055 * target_inv).sqrt()) / 0.11).clamp(4.0, 20.0);
                Self::pack_occluders_for_light(l.pos, range * range, occluders)
            })
            .collect();

        (b_min, b_max, packed)
    }

    #[inline]
    fn compute_portal_xform_raw(src: &LightEntityInput, dst: &LightEntityInput) -> Mat4 {
        let (r_a, u_a, n_a, _, _) = src.portal_axes_raw();
        let (r_b, u_b, n_b, _, _) = dst.portal_axes_raw();
        let basis_a = Mat3::from_cols(r_a, u_a, n_a);
        let basis_b = Mat3::from_cols(r_b, u_b, n_b);
        let rot_180_y = Mat3::from_cols(Vec3::NEG_X, Vec3::Y, Vec3::NEG_Z);
        let rot_mat = basis_b * rot_180_y * basis_a.transpose();
        Mat4::from_translation(dst.pos) * Mat4::from_mat3(rot_mat) * Mat4::from_translation(-src.pos)
    }

    #[inline]
    fn apply_glass_filter_lw(light_lin: Vec3, opacity: f32, glass_srgb: Vec3, path_len: f32) -> Vec3 {
        if opacity >= 0.98 {
            return Vec3::ZERO;
        }
        if opacity <= 0.005 {
            return light_lin;
        }
        let op = opacity.clamp(0.0, 0.98);
        let surf_trans = (1.0 - op).powf(1.35);
        let g_lin = Vec3::new(
            glass_srgb.x.max(0.0).powf(2.2),
            glass_srgb.y.max(0.0).powf(2.2),
            glass_srgb.z.max(0.0).powf(2.2),
        )
        .clamp(Vec3::splat(0.005), Vec3::ONE);
        let tint_surf = Vec3::ONE.lerp(g_lin, (op * 1.9).clamp(0.0, 1.0));
        let base_sigma = -(1.0 - op * 0.92).max(0.02).ln() * 1.4;
        let tint_sigma = Vec3::new(-g_lin.x.ln(), -g_lin.y.ln(), -g_lin.z.ln()) * (0.45 + op * 2.2);
        let d = path_len.max(0.0);
        let vol_atten = Vec3::new(
            (-(base_sigma + tint_sigma.x) * d).exp(),
            (-(base_sigma + tint_sigma.y) * d).exp(),
            (-(base_sigma + tint_sigma.z) * d).exp(),
        );
        light_lin * tint_surf * surf_trans * vol_atten
    }

    #[inline]
    fn trace_segment_occluders_lw(
        from_p: Vec3,
        to_p: Vec3,
        occluders: &[OccluderBox],
        poly_occluders: &[PolyOccluder],
    ) -> Vec3 {
        let diff = to_p - from_p;
        let dist = diff.length();
        if dist <= 0.02 {
            return Vec3::ONE;
        }
        let rd = diff / dist;
        let inv_r = Vec3::new(
            if rd.x.abs() > 1e-8 { 1.0 / rd.x } else { 1e30 * rd.x.signum() },
            if rd.y.abs() > 1e-8 { 1.0 / rd.y } else { 1e30 * rd.y.signum() },
            if rd.z.abs() > 1e-8 { 1.0 / rd.z } else { 1e30 * rd.z.signum() },
        );
        let seg_min = from_p.min(to_p) - Vec3::splat(0.01);
        let seg_max = from_p.max(to_p) + Vec3::splat(0.01);

        let mut vis_lin = Vec3::ONE;
        for occ in occluders {
            if occ.max.x < seg_min.x
                || occ.min.x > seg_max.x
                || occ.max.y < seg_min.y
                || occ.min.y > seg_max.y
                || occ.max.z < seg_min.z
                || occ.min.z > seg_max.z
            {
                continue;
            }
            if from_p.x >= occ.min.x - 0.01
                && from_p.x <= occ.max.x + 0.01
                && from_p.y >= occ.min.y - 0.01
                && from_p.y <= occ.max.y + 0.01
                && from_p.z >= occ.min.z - 0.01
                && from_p.z <= occ.max.z + 0.01
            {
                continue;
            }
            let tbot = inv_r * (occ.min - from_p);
            let ttop = inv_r * (occ.max - from_p);
            let tmin = tbot.min(ttop);
            let tmax = tbot.max(ttop);
            let t_en = tmin.x.max(tmin.y).max(tmin.z);
            let t_ex = tmax.x.min(tmax.y).min(tmax.z);
            if t_ex > 0.0 && t_en <= t_ex && t_en < dist - 0.015 {
                let path_len = (t_ex.min(dist - 0.01) - t_en.max(0.0)).max(0.0);
                let g_srgb = Vec3::new(occ.color[0], occ.color[1], occ.color[2]);
                vis_lin = Self::apply_glass_filter_lw(vis_lin, occ.color[3], g_srgb, path_len);
                if vis_lin.length_squared() < 1e-4 {
                    return Vec3::ZERO;
                }
            }
        }
        for p_occ in poly_occluders {
            if p_occ.aabb_max.x < seg_min.x
                || p_occ.aabb_min.x > seg_max.x
                || p_occ.aabb_max.y < seg_min.y
                || p_occ.aabb_min.y > seg_max.y
                || p_occ.aabb_max.z < seg_min.z
                || p_occ.aabb_min.z > seg_max.z
            {
                continue;
            }
            let inside_start = p_occ
                .planes
                .iter()
                .all(|pl| pl[0] * from_p.x + pl[1] * from_p.y + pl[2] * from_p.z <= pl[3] + 0.01);
            if inside_start {
                continue;
            }
            let mut t_en = f32::NEG_INFINITY;
            let mut t_ex = f32::INFINITY;
            let mut hit = true;
            for pl in &p_occ.planes {
                let n = Vec3::new(pl[0], pl[1], pl[2]);
                let num = pl[3] - n.dot(from_p);
                let den = n.dot(rd);
                if den.abs() < 1e-8 {
                    if num < -1e-4 {
                        hit = false;
                        break;
                    }
                } else {
                    let t = num / den;
                    if den < 0.0 {
                        t_en = t_en.max(t);
                    } else {
                        t_ex = t_ex.min(t);
                    }
                    if t_en > t_ex + 1e-4 {
                        hit = false;
                        break;
                    }
                }
            }
            if hit && t_ex > 0.0 && t_en <= t_ex && t_en < dist - 0.015 {
                let path_len = (t_ex.min(dist - 0.01) - t_en.max(0.0)).max(0.0);
                let g_srgb = Vec3::new(p_occ.color[0], p_occ.color[1], p_occ.color[2]);
                vis_lin = Self::apply_glass_filter_lw(vis_lin, p_occ.color[3], g_srgb, path_len);
                if vis_lin.length_squared() < 1e-4 {
                    return Vec3::ZERO;
                }
            }
        }
        vis_lin
    }

    fn propagate_portal_lights(
        subspaces: &mut [SubspaceLightData; 10],
        portal_buckets: &[Vec<LightEntityInput>; 10],
    ) {
        let has_any_portals = portal_buckets.iter().any(|b| !b.is_empty());
        if !has_any_portals {
            return;
        }

        let base_lights: [Vec<VisibleLight>; 10] =
            std::array::from_fn(|s| subspaces[s].visible_lights.clone());
        let base_dyn: [Vec<VisibleLight>; 10] =
            std::array::from_fn(|s| subspaces[s].dynamic_lights.clone());
        let base_area_lights: [Vec<VisibleAreaLight>; 10] =
            std::array::from_fn(|s| subspaces[s].visible_area_lights.clone());
        let base_dyn_area: [Vec<VisibleAreaLight>; 10] =
            std::array::from_fn(|s| subspaces[s].dynamic_area_lights.clone());

        let mut extra_vis: [Vec<VisibleLight>; 10] = std::array::from_fn(|_| Vec::new());
        let mut extra_dyn: [Vec<VisibleLight>; 10] = std::array::from_fn(|_| Vec::new());
        let mut extra_area_vis: [Vec<VisibleAreaLight>; 10] = std::array::from_fn(|_| Vec::new());
        let mut extra_area_dyn: [Vec<VisibleAreaLight>; 10] = std::array::from_fn(|_| Vec::new());
        let mut extra_aps: [Vec<PortalAperture>; 10] = std::array::from_fn(|_| Vec::new());

        for src_s in 0..10 {
            if portal_buckets[src_s].is_empty()
                || (base_lights[src_s].is_empty() && base_area_lights[src_s].is_empty())
            {
                continue;
            }
            let src_occ = &subspaces[src_s].occluders;
            let src_poly_occ = &subspaces[src_s].poly_occluders;

            for p_in in &portal_buckets[src_s] {
                if p_in.portal_target_hash == 0 {
                    continue;
                }
                let dst_s = (p_in.portal_target_subspace as usize).min(9);
                let Some(p_out) = portal_buckets[dst_s]
                    .iter()
                    .find(|d| d.uid_hash == p_in.portal_target_hash)
                else {
                    continue;
                };

                let (r_a, u_a, n_a, hw_a, hh_a) = p_in.portal_axes_raw();
                let (r_b, u_b, n_b, hw_b, hh_b) = p_out.portal_axes_raw();
                let m_a_to_b = Self::compute_portal_xform_raw(p_in, p_out);
                let base_ap_len = subspaces[dst_s].portal_apertures.len();

                let register_aperture =
                    |dst_aps: &mut Vec<PortalAperture>, existing_len: usize| -> Option<usize> {
                        let idx = existing_len + dst_aps.len();
                        if idx >= crate::config::MAX_LIGHT_PORTALS {
                            return None;
                        }
                        dst_aps.push(PortalAperture {
                            center: p_out.pos,
                            right: r_b,
                            up: u_b,
                            normal: n_b,
                            hw: hw_b,
                            hh: hh_b,
                            bidirectional: p_out.portal_bidirectional,
                            directional_mode: false,
                        });
                        Some(idx)
                    };

                let mut ap_idx_opt: Option<usize> = None;
                let probe_offs = [
                    (0.0f32, 0.0f32),
                    (0.55, 0.55),
                    (-0.55, 0.55),
                    (0.55, -0.55),
                    (-0.55, -0.55),
                ];

                for l in &base_lights[src_s] {
                    let rel = l.pos - p_in.pos;
                    let d_norm = rel.dot(n_a);
                    if !p_in.portal_bidirectional && d_norm < -0.02 {
                        continue;
                    }
                    let side_sign = if d_norm >= 0.0 { 1.0f32 } else { -1.0f32 };
                    let cu = rel.dot(r_a).clamp(-hw_a, hw_a);
                    let cv = rel.dot(u_a).clamp(-hh_a, hh_a);
                    let closest_on_a = p_in.pos + r_a * cu + u_a * cv;
                    let dist_to_portal = (l.pos - closest_on_a).length();
                    if dist_to_portal > 20.0 {
                        continue;
                    }

                    // Проверяем прохождение света от источника к 5 точкам входного окна A (с учётом витражей)
                    let mut best_vis_lin = Vec3::ZERO;
                    for &(fu, fv) in &probe_offs {
                        let target_a = p_in.pos
                            + r_a * (hw_a * fu)
                            + u_a * (hh_a * fv)
                            + n_a * (side_sign * 0.015);
                        let vis = Self::trace_segment_occluders_lw(l.pos, target_a, src_occ, src_poly_occ);
                        if vis.length_squared() > best_vis_lin.length_squared() {
                            best_vis_lin = vis;
                        }
                    }
                    if best_vis_lin.length_squared() < 1e-4 {
                        continue;
                    }

                    if ap_idx_opt.is_none() {
                        ap_idx_opt = register_aperture(&mut extra_aps[dst_s], base_ap_len);
                    }
                    let Some(ap_idx) = ap_idx_opt else {
                        break;
                    };

                    let vis_srgb = Vec3::new(
                        best_vis_lin.x.clamp(0.0, 1.0).powf(1.0 / 2.2),
                        best_vis_lin.y.clamp(0.0, 1.0).powf(1.0 / 2.2),
                        best_vis_lin.z.clamp(0.0, 1.0).powf(1.0 / 2.2),
                    );
                    let virt_pos = (m_a_to_b * l.pos.extend(1.0)).truncate();
                    let new_light = VisibleLight {
                        dist: l.dist.min(dist_to_portal + 1.0),
                        pos: virt_pos,
                        color: l.color * vis_srgb,
                        intensity: l.intensity,
                        is_door_light: l.is_door_light,
                        portal_aperture_idx: Some(ap_idx),
                    };
                    extra_vis[dst_s].push(new_light.clone());
                    if l.is_door_light || base_dyn[src_s].iter().any(|dl| (dl.pos - l.pos).length_squared() < 1e-4) {
                        extra_dyn[dst_s].push(new_light);
                    }
                }

                // Проброс площадных источников AreaLight из мира src_s в мир dst_s через портал
                let mut seen_dyn_area = Vec::with_capacity(base_dyn_area[src_s].len());
                for dal in &base_dyn_area[src_s] {
                    seen_dyn_area.push(dal.center);
                }
                for al in base_area_lights[src_s].iter().chain(
                    base_dyn_area[src_s].iter().filter(|dal| {
                        !base_area_lights[src_s]
                            .iter()
                            .any(|v| (v.center - dal.center).length_squared() < 1e-4 && v.face_normal.dot(dal.face_normal) > 0.99)
                    }),
                ) {
                    let max_front = (al.center - p_in.pos).dot(n_a)
                        + (al.half_u_vec.dot(n_a)).abs()
                        + (al.half_v_vec.dot(n_a)).abs();
                    if !p_in.portal_bidirectional && max_front < -0.02 {
                        continue;
                    }
                    let cp_on_al = al.closest_point(p_in.pos);
                    let rel = cp_on_al - p_in.pos;
                    let d_norm = rel.dot(n_a);
                    let side_sign = if d_norm >= 0.0 { 1.0f32 } else { -1.0f32 };
                    let cu = rel.dot(r_a).clamp(-hw_a, hw_a);
                    let cv = rel.dot(u_a).clamp(-hh_a, hh_a);
                    let closest_on_a = p_in.pos + r_a * cu + u_a * cv;
                    let dist_to_portal_sq = (cp_on_al - closest_on_a).length_squared();
                    if dist_to_portal_sq > al.range_sq {
                        continue;
                    }
                    let dist_to_portal = dist_to_portal_sq.sqrt();
                    let sample_origin = cp_on_al + al.face_normal * 0.015;
                    let mut best_vis_lin = Vec3::ZERO;
                    for &(fu, fv) in &probe_offs {
                        let target_a = p_in.pos
                            + r_a * (hw_a * fu)
                            + u_a * (hh_a * fv)
                            + n_a * (side_sign * 0.015);
                        let vis = Self::trace_segment_occluders_lw(
                            sample_origin,
                            target_a,
                            src_occ,
                            src_poly_occ,
                        );
                        if vis.length_squared() > best_vis_lin.length_squared() {
                            best_vis_lin = vis;
                        }
                    }
                    if best_vis_lin.length_squared() < 1e-4 {
                        continue;
                    }

                    if ap_idx_opt.is_none() {
                        ap_idx_opt = register_aperture(&mut extra_aps[dst_s], base_ap_len);
                    }
                    let Some(ap_idx) = ap_idx_opt else {
                        break;
                    };

                    let virt_center = (m_a_to_b * al.center.extend(1.0)).truncate();
                    let virt_hu = m_a_to_b.transform_vector3(al.half_u_vec);
                    let virt_hv = m_a_to_b.transform_vector3(al.half_v_vec);
                    let virt_norm = m_a_to_b.transform_vector3(al.face_normal).normalize_or_zero();
                    let new_area = VisibleAreaLight {
                        dist: al.dist.min(dist_to_portal + 1.0),
                        score: al.score + 0.15,
                        center: virt_center,
                        half_u_vec: virt_hu,
                        half_v_vec: virt_hv,
                        face_normal: virt_norm,
                        color_lin: al.color_lin * best_vis_lin,
                        range_sq: al.range_sq,
                        is_door_light: al.is_door_light,
                        portal_aperture_idx: Some(ap_idx),
                    };
                    if base_area_lights[src_s]
                        .iter()
                        .any(|v| (v.center - al.center).length_squared() < 1e-4)
                    {
                        extra_area_vis[dst_s].push(new_area.clone());
                    }
                    if al.is_door_light
                        || seen_dyn_area
                            .iter()
                            .any(|&c| (c - al.center).length_squared() < 1e-4)
                    {
                        extra_area_dyn[dst_s].push(new_area);
                    }
                }
            }
        }

        for s in 0..10 {
            if !extra_aps[s].is_empty() {
                subspaces[s].portal_apertures.extend(extra_aps[s].drain(..));
            }
            if !extra_vis[s].is_empty() {
                subspaces[s].visible_lights.extend(extra_vis[s].drain(..));
                subspaces[s].visible_lights.sort_unstable_by(|a, b| {
                    let sa = a.dist / (a.intensity + 0.35);
                    let sb = b.dist / (b.intensity + 0.35);
                    sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
                });
                let max_l = crate::config::MAX_POINT_LIGHTS.min(28);
                if subspaces[s].visible_lights.len() > max_l {
                    subspaces[s].visible_lights.truncate(max_l);
                }
                let (_, _, l_data) = Self::build_bounds_and_per_light_boxes(
                    &subspaces[s].visible_lights,
                    &subspaces[s].occluders,
                );
                subspaces[s].light_box_data = l_data;
            }
            if !extra_dyn[s].is_empty() {
                subspaces[s].dynamic_lights.extend(extra_dyn[s].drain(..));
                if subspaces[s].dynamic_lights.len() > 20 {
                    subspaces[s].dynamic_lights.truncate(20);
                }
                let (_, _, dyn_l_data) = Self::build_bounds_and_per_light_boxes(
                    &subspaces[s].dynamic_lights,
                    &subspaces[s].occluders,
                );
                subspaces[s].dyn_light_box_data = dyn_l_data;
            }
            if !extra_area_vis[s].is_empty() {
                subspaces[s].visible_area_lights.extend(extra_area_vis[s].drain(..));
                subspaces[s].visible_area_lights.sort_unstable_by(|a, b| a.score.total_cmp(&b.score));
                if subspaces[s].visible_area_lights.len() > crate::config::MAX_AREA_LIGHTS {
                    subspaces[s].visible_area_lights.truncate(crate::config::MAX_AREA_LIGHTS);
                }
                subspaces[s].area_light_box_data = Self::build_area_light_boxes(
                    &subspaces[s].visible_area_lights,
                    &subspaces[s].occluders,
                );
            }
            if !extra_area_dyn[s].is_empty() {
                subspaces[s].dynamic_area_lights.extend(extra_area_dyn[s].drain(..));
                subspaces[s].dynamic_area_lights.sort_unstable_by(|a, b| a.score.total_cmp(&b.score));
                if subspaces[s].dynamic_area_lights.len() > crate::config::MAX_AREA_LIGHTS {
                    subspaces[s].dynamic_area_lights.truncate(crate::config::MAX_AREA_LIGHTS);
                }
                subspaces[s].dyn_area_light_box_data = Self::build_area_light_boxes(
                    &subspaces[s].dynamic_area_lights,
                    &subspaces[s].occluders,
                );
            }
        }
    }

    fn build_subspace_focus_points(
        active_idx: usize,
        cam_pos: Vec3,
        portal_buckets: &[Vec<LightEntityInput>; 10],
    ) -> [Vec<Vec3>; 10] {
        let mut focus_points: [Vec<Vec3>; 10] = std::array::from_fn(|_| Vec::new());
        focus_points[active_idx].push(cam_pos);

        for p_a in &portal_buckets[active_idx] {
            if p_a.portal_target_hash == 0 {
                continue;
            }
            let dst_s = (p_a.portal_target_subspace as usize).min(9);
            if let Some(p_b) = portal_buckets[dst_s]
                .iter()
                .find(|d| d.uid_hash == p_a.portal_target_hash)
            {
                let m = Self::compute_portal_xform_raw(p_a, p_b);
                let virt_cam = (m * cam_pos.extend(1.0)).truncate();
                if !focus_points[dst_s]
                    .iter()
                    .any(|&fp| (fp - virt_cam).length_squared() < 16.0)
                {
                    focus_points[dst_s].push(virt_cam);
                }
                if !focus_points[dst_s]
                    .iter()
                    .any(|&fp| (fp - p_b.pos).length_squared() < 16.0)
                {
                    focus_points[dst_s].push(p_b.pos);
                }
            }
        }

        for s in 0..10 {
            if s == active_idx {
                continue;
            }
            for p_s in &portal_buckets[s] {
                if !focus_points[s]
                    .iter()
                    .any(|&fp| (fp - p_s.pos).length_squared() < 25.0)
                {
                    focus_points[s].push(p_s.pos);
                }
            }
            if focus_points[s].is_empty() {
                focus_points[s].push(cam_pos);
            }
        }

        focus_points
    }

    fn build_subspace_data(
        inputs: &[LightEntityInput],
        focus_points: &[Vec3],
        anims_snapshot: &[(u64, DoorAnimation)],
        lights_scratch: &mut Vec<VisibleLight>,
        area_lights_scratch: &mut Vec<VisibleAreaLight>,
        occ_scratch: &mut Vec<(f32, OccluderBox)>,
        rot_scratch: &mut Vec<(f32, RotOccluderBox)>,
        poly_scratch: &mut Vec<(f32, PolyOccluder)>,
    ) -> SubspaceLightData {
        if inputs.is_empty() {
            return SubspaceLightData::default();
        }
        let (final_occluders, final_rot_occluders, final_poly_occluders, dyn_area_lights) =
            Self::compute_lighting_snapshot_inputs_multi_full(
                inputs,
                focus_points,
                anims_snapshot,
                lights_scratch,
                area_lights_scratch,
                occ_scratch,
                rot_scratch,
                poly_scratch,
            );
        let glass_occluders: Vec<OccluderBox> = final_occluders
            .iter()
            .filter(|o| o.color[3] < 0.95 && o.color[3] >= 0.01)
            .take(crate::config::MAX_GLASS_OCCLUDERS)
            .cloned()
            .collect();
        let dyn_lights: Vec<VisibleLight> = lights_scratch
            .iter()
            .filter(|l| l.is_door_light)
            .take(20)
            .cloned()
            .collect();
        let door_fill: Vec<VisibleLight> = lights_scratch
            .iter()
            .filter(|l| !l.is_door_light)
            .take(4)
            .cloned()
            .collect();
        let (occ_min, occ_max, l_data) =
            Self::build_bounds_and_per_light_boxes(lights_scratch, &final_occluders);
        let (_, _, dyn_l_data) =
            Self::build_bounds_and_per_light_boxes(&dyn_lights, &final_occluders);
        let area_box_data = Self::build_area_light_boxes(area_lights_scratch, &final_occluders);
        let dyn_area_box_data = Self::build_area_light_boxes(&dyn_area_lights, &final_occluders);

        SubspaceLightData {
            visible_lights: lights_scratch.clone(),
            dynamic_lights: dyn_lights,
            visible_area_lights: area_lights_scratch.clone(),
            dynamic_area_lights: dyn_area_lights,
            door_fill_lights: door_fill,
            portal_apertures: Vec::new(),
            occluders: final_occluders,
            rot_occluders: final_rot_occluders,
            poly_occluders: final_poly_occluders,
            glass_occluders,
            occ_bounds_min: occ_min,
            occ_bounds_max: occ_max,
            light_box_data: l_data,
            dyn_light_box_data: dyn_l_data,
            area_light_box_data: area_box_data,
            dyn_area_light_box_data: dyn_area_box_data,
        }
    }

    pub fn sync_now(&self, entities: &[Entity], cam_pos: Vec3, door_anims: &[DoorAnimation]) {
        let mut buckets: [Vec<LightEntityInput>; 10] = std::array::from_fn(|_| Vec::new());
        let mut portal_buckets: [Vec<LightEntityInput>; 10] = std::array::from_fn(|_| Vec::new());
        for ent in entities {
            if ent.is_portal {
                if ent.portal_target_uid.is_some() {
                    let s_i = (ent.subspace as usize).min(9);
                    let inp = LightEntityInput::from_entity(ent);
                    portal_buckets[s_i].push(inp.clone());
                    buckets[s_i].push(inp);
                }
            } else if !ent.is_hole {
                buckets[(ent.subspace as usize).min(9)].push(LightEntityInput::from_entity(ent));
            }
        }
        let anims_hashed: Vec<(u64, DoorAnimation)> = door_anims
            .iter()
            .map(|a| (hash_uid(&a.ent_uid), a.clone()))
            .collect();

        let active_idx = (self.active_subspace.load(Ordering::Relaxed) as usize).min(9);
        let mut focus_points = Self::build_subspace_focus_points(active_idx, cam_pos, &portal_buckets);
        {
            let extra = self.extra_focus_points.read();
            for &(es, ep) in extra.iter() {
                let esi = (es as usize).min(9);
                if !focus_points[esi]
                    .iter()
                    .any(|&fp| (fp - ep).length_squared() < 9.0)
                {
                    focus_points[esi].push(ep);
                }
            }
        }
        let mut lights = Vec::with_capacity(crate::config::MAX_POINT_LIGHTS);
        let mut area_lights = Vec::with_capacity(crate::config::MAX_AREA_LIGHTS);
        let mut scratch = Vec::with_capacity(crate::config::MAX_OCCLUDERS * 2);
        let mut rot_scratch = Vec::with_capacity(crate::config::MAX_ROT_OCCLUDERS * 2);
        let mut poly_scratch = Vec::with_capacity(MAX_POLY_OCCLUDERS * 2);
        let mut subspaces: [SubspaceLightData; 10] = std::array::from_fn(|_| SubspaceLightData::default());
        for s in 0..10 {
            if !buckets[s].is_empty() {
                subspaces[s] = Self::build_subspace_data(
                    &buckets[s],
                    &focus_points[s],
                    &anims_hashed,
                    &mut lights,
                    &mut area_lights,
                    &mut scratch,
                    &mut rot_scratch,
                    &mut poly_scratch,
                );
            }
        }
        Self::propagate_portal_lights(&mut subspaces, &portal_buckets);

        let active_copy = subspaces[active_idx].clone();
        let mut lock = self.state.write();
        lock.subspaces = subspaces;
        lock.visible_lights = active_copy.visible_lights;
        lock.dynamic_lights = active_copy.dynamic_lights;
        lock.visible_area_lights = active_copy.visible_area_lights;
        lock.dynamic_area_lights = active_copy.dynamic_area_lights;
        lock.door_fill_lights = active_copy.door_fill_lights;
        lock.occluders = active_copy.occluders;
        lock.glass_occluders = active_copy.glass_occluders;
        lock.occ_bounds_min = active_copy.occ_bounds_min;
        lock.occ_bounds_max = active_copy.occ_bounds_max;
        lock.light_box_data = active_copy.light_box_data;
        lock.dyn_light_box_data = active_copy.dyn_light_box_data;
        lock.area_light_box_data = active_copy.area_light_box_data;
        lock.dyn_area_light_box_data = active_copy.dyn_area_light_box_data;
    }

    pub fn start(
        &mut self,
        scene_entities: Arc<RwLock<Vec<LightEntityInput>>>,
        cam_pos_lock: Arc<RwLock<Vec3>>,
        door_anims_lock: Arc<RwLock<Vec<DoorAnimation>>>,
    ) {
        let state_clone = Arc::clone(&self.state);
        let running_clone = Arc::clone(&self.running);
        let hz_clone = Arc::clone(&self.target_hz);
        let active_sub_clone = Arc::clone(&self.active_subspace);
        let extra_focus_clone = Arc::clone(&self.extra_focus_points);
        let wake_clone = Arc::clone(&self.wake);

        let handle = thread::spawn(move || {
            let mut lights = Vec::with_capacity(crate::config::MAX_POINT_LIGHTS * 2);
            let mut area_lights = Vec::with_capacity(crate::config::MAX_AREA_LIGHTS * 2);
            let mut occluders = Vec::with_capacity(crate::config::MAX_OCCLUDERS * 2);
            let mut rot_occluders = Vec::with_capacity(crate::config::MAX_ROT_OCCLUDERS * 2);
            let mut poly_occluders = Vec::with_capacity(MAX_POLY_OCCLUDERS * 2);
            let mut buckets: [Vec<LightEntityInput>; 10] = std::array::from_fn(|_| Vec::new());
            let mut portal_buckets: [Vec<LightEntityInput>; 10] = std::array::from_fn(|_| Vec::new());
            let mut hz_counter = 0u32;
            let mut hz_timer = std::time::Instant::now();

            while running_clone.load(Ordering::Relaxed) {
                let cam_pos = *cam_pos_lock.read();
                let active_idx = (active_sub_clone.load(Ordering::Relaxed) as usize).min(9);
                let anims_snapshot: Vec<(u64, DoorAnimation)> = door_anims_lock
                    .read()
                    .iter()
                    .map(|a| (hash_uid(&a.ent_uid), a.clone()))
                    .collect();

                for b in &mut buckets {
                    b.clear();
                }
                for pb in &mut portal_buckets {
                    pb.clear();
                }
                {
                    let entities = scene_entities.read();
                    for inp in entities.iter() {
                        if inp.is_portal {
                            if inp.portal_target_hash != 0 {
                                let s_i = (inp.subspace as usize).min(9);
                                portal_buckets[s_i].push(inp.clone());
                                buckets[s_i].push(inp.clone());
                            }
                        } else if !inp.is_hole {
                            buckets[(inp.subspace as usize).min(9)].push(inp.clone());
                        }
                    }
                }

                let mut focus_points = Self::build_subspace_focus_points(active_idx, cam_pos, &portal_buckets);
                {
                    let extra = extra_focus_clone.read();
                    for &(es, ep) in extra.iter() {
                        let esi = (es as usize).min(9);
                        if !focus_points[esi]
                            .iter()
                            .any(|&fp| (fp - ep).length_squared() < 9.0)
                        {
                            focus_points[esi].push(ep);
                        }
                    }
                }
                let mut subspaces: [SubspaceLightData; 10] = std::array::from_fn(|_| SubspaceLightData::default());
                for s in 0..10 {
                    if !buckets[s].is_empty() {
                        subspaces[s] = Self::build_subspace_data(
                            &buckets[s],
                            &focus_points[s],
                            &anims_snapshot,
                            &mut lights,
                            &mut area_lights,
                            &mut occluders,
                            &mut rot_occluders,
                            &mut poly_occluders,
                        );
                    }
                }
                Self::propagate_portal_lights(&mut subspaces, &portal_buckets);

                hz_counter += 1;
                let update_hz = if hz_timer.elapsed().as_secs_f32() >= 1.0 {
                    let hz = hz_counter;
                    hz_counter = 0;
                    hz_timer = std::time::Instant::now();
                    Some(hz)
                } else {
                    None
                };

                let active_copy = subspaces[active_idx].clone();
                {
                    let mut lock = state_clone.write();
                    lock.subspaces = subspaces;
                    lock.visible_lights = active_copy.visible_lights;
                    lock.dynamic_lights = active_copy.dynamic_lights;
                    lock.visible_area_lights = active_copy.visible_area_lights;
                    lock.dynamic_area_lights = active_copy.dynamic_area_lights;
                    lock.door_fill_lights = active_copy.door_fill_lights;
                    lock.occluders = active_copy.occluders;
                    lock.glass_occluders = active_copy.glass_occluders;
                    lock.occ_bounds_min = active_copy.occ_bounds_min;
                    lock.occ_bounds_max = active_copy.occ_bounds_max;
                    lock.light_box_data = active_copy.light_box_data;
                    lock.dyn_light_box_data = active_copy.dyn_light_box_data;
                    lock.area_light_box_data = active_copy.area_light_box_data;
                    lock.dyn_area_light_box_data = active_copy.dyn_area_light_box_data;
                    if let Some(hz) = update_hz {
                        lock.calc_hz = hz;
                    }
                }

                let hz = hz_clone.load(Ordering::Relaxed).clamp(10, 120);
                let sleep_ms = (1000 / hz).max(4) as u64;
                let guard = wake_clone.0.lock().unwrap();
                let _ = wake_clone.1.wait_timeout(guard, Duration::from_millis(sleep_ms));
            }
        });

        self.handle = Some(handle);
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.wake.1.notify_all();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LightWorker {
    fn drop(&mut self) {
        self.stop();
    }
}