use glam::{Mat3, Quat, Vec3};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};

use crate::math::{
    quat_is_axis_aligned, quat_is_identity, snap_bounds_to_grid_3d,
    snap_entity_nearest_vertex_to_grid, snap_points_nearest_vertex_to_grid, snap_quat_orthogonal,
    snap_value, Obb,
};
use crate::render::TextureManager;
use crate::scene::{
    build_local_meta_for_pose, check_coplanar_recess_against_unaligned,
    clip_axis_aligned_face_against_meta, get_chunk_coord, CoplanarCandidate, DoorType, Entity,
    EntityPlaneMeta, FaceClipRect, PlaneIndex, Scene, TextureUtils,
};

#[derive(Debug, Clone)]
pub struct DoorAnimation {
    pub ent_uid: String,
    pub master_uid: String,
    pub subspace: u8,
    pub door_type: DoorType,
    pub pivot: Vec3,
    pub axis: Vec3,
    pub current_angle: f32,
    pub target_delta: f32,
    pub speed: f32,
    pub original_pos: Vec3,
    pub original_scale: Vec3,
    pub slide_displacement: Vec3,
    pub current_progress: f32,
    pub smoothness: f32,
}

impl DoorAnimation {
    #[inline]
    pub fn eased_progress(&self) -> f32 {
        let t = self.current_progress.clamp(0.0, 1.0);
        let smooth = t * t * (3.0 - 2.0 * t);
        t + (smooth - t) * self.smoothness.clamp(0.0, 1.0)
    }
}

#[inline]
pub fn encode_surface_reflect_ex(reflectivity: f32, density: f32, is_transparent: bool) -> f32 {
    let refl = reflectivity.clamp(0.0, 1.0);
    if refl <= 0.005 {
        return 0.0;
    }
    if !is_transparent || density >= 0.9999 {
        refl
    } else if density <= 0.70 {
        -refl
    } else {
        let t = ((density - 0.70) / 0.30).clamp(0.0, 1.0);
        let smooth_t = t * t * (3.0 - 2.0 * t);
        let water_factor = 1.0 - smooth_t;
        let bucket = (1.0 + (water_factor * 100.0).round().max(1.0)).clamp(2.0, 101.0);
        -(bucket * 2.0 + refl)
    }
}

#[derive(Clone)]
struct CachedExtMeta {
    rot_q: Quat,
    is_id: bool,
    aabb_min: Vec3,
    aabb_max: Vec3,
    meta: EntityPlaneMeta,
}

struct CachedDoorAssembly {
    sig: Vec<(String, u64)>,
    box_clips: HashMap<String, [Vec<FaceClipRect>; 6]>,
    poly_recessed: HashMap<String, Vec<bool>>,
    ext_meta_cache: HashMap<String, CachedExtMeta>,
}

pub struct DoorManager {
    pub door_animations: Vec<DoorAnimation>,
    assembly_cache: Mutex<HashMap<String, CachedDoorAssembly>>,
}

impl DoorManager {
    pub fn new() -> Self {
        Self {
            door_animations: Vec::new(),
            assembly_cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn get_edge_endpoints(ent: &Entity, edge: i32) -> Option<(Vec3, Vec3)> {
        if edge < 0 {
            return None;
        }
        if ent.is_poly() {
            let edges = ent.get_poly_edges();
            let &(s, e) = edges.get(edge as usize)?;
            let verts = ent.get_local_verts();
            if s >= verts.len() || e >= verts.len() {
                return None;
            }
            return Some((
                ent.local_to_world_point(verts[s]),
                ent.local_to_world_point(verts[e]),
            ));
        }
        let idx = edge as usize;
        if idx >= 12 {
            return None;
        }
        let corners_s: [[f32; 3]; 8] = [
            [-1.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, -1.0, 1.0], [-1.0, -1.0, 1.0],
            [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0], [1.0, -1.0, -1.0], [-1.0, -1.0, -1.0],
        ];
        let edges_idx: [(usize, usize); 12] = [
            (0, 1), (1, 2), (2, 3), (3, 0),
            (4, 5), (5, 6), (6, 7), (7, 4),
            (0, 4), (1, 5), (2, 6), (3, 7),
        ];
        let (s, e) = edges_idx[idx];
        let half = ent.scale * 0.5;
        Some((
            ent.local_to_world_point(Vec3::from_array(corners_s[s]) * half),
            ent.local_to_world_point(Vec3::from_array(corners_s[e]) * half),
        ))
    }

    pub fn get_swing_pivot_and_axis(ent: &Entity, edge: i32) -> Option<(Vec3, Vec3)> {
        let (p1, p2) = Self::get_edge_endpoints(ent, edge)?;
        let pivot = (p1 + p2) * 0.5;
        let mut axis = (p2 - p1).normalize_or_zero();
        if axis.length_squared() < 1e-6 {
            axis = Vec3::Y;
        }
        let sign_comp = if axis.y.abs() > 0.01 {
            axis.y
        } else if axis.z.abs() > 0.01 {
            axis.z
        } else {
            axis.x
        };
        if sign_comp < 0.0 {
            axis = -axis;
        }
        Some((pivot, axis))
    }

    pub fn get_closest_edge_info(ent: &Entity, hit_point: Vec3) -> (i32, Vec3, Vec3) {
        if ent.is_poly() {
            let world_verts = ent.get_world_vertices();
            let edges = ent.get_poly_edges();
            let mut best_dist = f32::INFINITY;
            let mut best_idx = -1i32;
            for (i, &(s_idx, e_idx)) in edges.iter().enumerate() {
                if s_idx >= world_verts.len() || e_idx >= world_verts.len() {
                    continue;
                }
                let p1 = world_verts[s_idx];
                let p2 = world_verts[e_idx];
                let line_vec = p2 - p1;
                let line_len = line_vec.length();
                if line_len < 1e-6 {
                    continue;
                }
                let line_unit = line_vec / line_len;
                let proj = (hit_point - p1).dot(line_unit);
                let closest = if proj < 0.0 {
                    p1
                } else if proj > line_len {
                    p2
                } else {
                    p1 + line_unit * proj
                };
                let dist = (hit_point - closest).length();
                if dist < best_dist {
                    best_dist = dist;
                    best_idx = i as i32;
                }
            }
            if best_idx != -1 {
                let (s, e) = edges[best_idx as usize];
                let pivot = (world_verts[s] + world_verts[e]) * 0.5;
                let axis = (world_verts[e] - world_verts[s]).normalize_or_zero();
                return (best_idx, pivot, axis);
            }
            return (-1, ent.pos, Vec3::Y);
        }

        let half = ent.scale * 0.5;
        let corners_signs: [[f32; 3]; 8] = [
            [-1.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, -1.0, 1.0], [-1.0, -1.0, 1.0],
            [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0], [1.0, -1.0, -1.0], [-1.0, -1.0, -1.0],
        ];
        let q = ent.rot_quat();
        let is_id = ent.is_identity_rot();
        let world_corners: Vec<Vec3> = corners_signs
            .iter()
            .map(|c| {
                let lp = Vec3::from_array(*c) * half;
                if is_id { ent.pos + lp } else { ent.pos + q * lp }
            })
            .collect();

        let edges_indices = [
            (0, 1), (1, 2), (2, 3), (3, 0),
            (4, 5), (5, 6), (6, 7), (7, 4),
            (0, 4), (1, 5), (2, 6), (3, 7),
        ];

        let mut best_dist = f32::INFINITY;
        let mut best_idx = -1i32;

        for (i, &(s_idx, e_idx)) in edges_indices.iter().enumerate() {
            let p1 = world_corners[s_idx];
            let p2 = world_corners[e_idx];
            let line_vec = p2 - p1;
            let point_vec = hit_point - p1;
            let line_len = line_vec.length();
            if line_len < 1e-6 {
                continue;
            }
            let line_unit = line_vec / line_len;
            let proj = point_vec.dot(line_unit);
            let closest = if proj < 0.0 {
                p1
            } else if proj > line_len {
                p2
            } else {
                p1 + line_unit * proj
            };
            let dist = (hit_point - closest).length();
            if dist < best_dist {
                best_dist = dist;
                best_idx = i as i32;
            }
        }

        if best_idx != -1 {
            let (s, e) = edges_indices[best_idx as usize];
            let pivot = (world_corners[s] + world_corners[e]) * 0.5;
            let axis = (world_corners[e] - world_corners[s]).normalize_or_zero();
            (best_idx, pivot, axis)
        } else {
            (-1, ent.pos, Vec3::Y)
        }
    }

    /// Определяет ось нормали к плоскости раздвижения (толщину полотна) в локальных координатах двери.
    pub fn get_slide_normal_axis(ent: &Entity, entities: &[Entity]) -> usize {
        let inv_q = ent.rot_quat().inverse();
        let mut sdir = inv_q * Vec3::from_array(ent.slide_dir);
        if sdir.length_squared() <= 0.01 {
            if let Some(gid) = &ent.group_id {
                if let Some(master) = entities.iter().find(|e| {
                    e.group_id.as_ref() == Some(gid)
                        && e.is_door
                        && e.door_type == DoorType::Slide
                        && Vec3::from_array(e.slide_dir).length_squared() > 0.01
                }) {
                    sdir = master.rot_quat().inverse() * Vec3::from_array(master.slide_dir);
                    let ms = master.scale;
                    let s_ax = if sdir.x.abs() >= sdir.y.abs() && sdir.x.abs() >= sdir.z.abs() {
                        0
                    } else if sdir.y.abs() >= sdir.x.abs() && sdir.y.abs() >= sdir.z.abs() {
                        1
                    } else {
                        2
                    };
                    let (a1, a2) = match s_ax {
                        0 => (1, 2),
                        1 => (0, 2),
                        _ => (0, 1),
                    };
                    return if ms[a1] <= ms[a2] { a1 } else { a2 };
                }
            }
        }

        let s = ent.scale;
        if sdir.length_squared() > 0.01 {
            let s_ax = if sdir.x.abs() >= sdir.y.abs() && sdir.x.abs() >= sdir.z.abs() {
                0
            } else if sdir.y.abs() >= sdir.x.abs() && sdir.y.abs() >= sdir.z.abs() {
                1
            } else {
                2
            };
            let (a1, a2) = match s_ax {
                0 => (1, 2),
                1 => (0, 2),
                _ => (0, 1),
            };
            if s[a1] <= s[a2] { a1 } else { a2 }
        } else if s.y <= s.x && s.y <= s.z {
            1
        } else if s.z <= s.x && s.z <= s.y {
            2
        } else {
            0
        }
    }

    /// Determines the sliding direction (Unit direction & 90% displacement vector)
    /// based on which quadrant of the door's wide face the cursor is hovering over
    pub fn get_slide_direction_info(ent: &Entity, hit_point: Vec3) -> (Vec3, Vec3) {
        let s = ent.scale;
        // Find the thinnest dimension (door thickness)
        let mut min_axis = 0;
        if s.y <= s.x && s.y <= s.z {
            min_axis = 1;
        } else if s.z <= s.x && s.z <= s.y {
            min_axis = 2;
        }

        // The remaining two axes lie in the plane of the door face
        let (horiz_axis, vert_axis) = match min_axis {
            0 => (2, 1), // Thickness along X -> Horizontal along Z, Vertical along Y
            1 => (0, 2), // Thickness along Y (Floor hatch) -> Horizontal along X, Vertical along Z
            _ => (0, 1), // Thickness along Z -> Horizontal along X, Vertical along Y
        };

        let q = ent.rot_quat();
        let rel = ent.world_to_local_point(hit_point);
        let half_h = s[horiz_axis] * 0.5;
        let half_v = s[vert_axis] * 0.5;

        let u_rel = if half_h > 1e-4 { rel[horiz_axis] / half_h } else { 0.0 };
        let v_rel = if half_v > 1e-4 { rel[vert_axis] / half_v } else { 0.0 };

        let mut local_unit = Vec3::ZERO;
        let mut local_disp = Vec3::ZERO;

        if u_rel.abs() >= v_rel.abs() {
            // Horizontal slide (Left / Right) — 90% ширины полотна
            let sign = if u_rel >= 0.0 { 1.0 } else { -1.0 };
            local_unit[horiz_axis] = sign;
            local_disp[horiz_axis] = sign * snap_value((s[horiz_axis] * 0.9).max(0.01), 0.01);
        } else {
            // Vertical slide (Up / Down: Gate / Shutter / Hatch) — 90% высоты полотна
            let sign = if v_rel >= 0.0 { 1.0 } else { -1.0 };
            local_unit[vert_axis] = sign;
            local_disp[vert_axis] = sign * snap_value((s[vert_axis] * 0.9).max(0.01), 0.01);
        }

        if ent.is_identity_rot() {
            (local_unit, local_disp)
        } else {
            ((q * local_unit).normalize_or_zero(), q * local_disp)
        }
    }

    pub fn trigger_door_animation_with_smoothness(&mut self, scene: &mut Scene, ent_uid: &str, smoothness: f32) {
        let smooth_clamped = smoothness.clamp(0.0, 1.0);
        let ent = match scene.get_entity_by_uid(ent_uid) {
            Some(e) => e.clone(),
            None => return,
        };

        // Determine all entities involved (either single or group members)
        let group_members: Vec<Entity> = if let Some(gid) = &ent.group_id {
            scene
                .entities
                .iter()
                .filter(|e| e.group_id.as_ref() == Some(gid))
                .cloned()
                .collect()
        } else {
            vec![ent.clone()]
        };

        // Do not re-trigger if any entity in the door assembly is already animating
        if group_members.iter().any(|t| t.is_animating) {
            return;
        }

        // Find all configured door masters (entities with an active hinge or slide direction)
        let configured_doors: Vec<Entity> = group_members
            .iter()
            .filter(|e| {
                if e.door_type == DoorType::Slide {
                    Vec3::from_array(e.slide_dir).length_squared() > 0.01
                } else {
                    e.hinge_edge != -1
                }
            })
            .cloned()
            .collect();

        if configured_doors.is_empty() {
            return;
        }

        // Partition group members: attach each unconfigured piece (handles, window inserts)
        // to its closest configured door master. This allows BOTH compound doors AND double doors!
        let mut sub_assemblies: Vec<(Entity, Vec<Entity>)> = Vec::new();
        for master in &configured_doors {
            sub_assemblies.push((master.clone(), Vec::new()));
        }

        for member in &group_members {
            let is_master = configured_doors.iter().any(|m| m.uid == member.uid);
            if is_master {
                // Add master itself to its assembly
                if let Some(entry) = sub_assemblies.iter_mut().find(|(m, _)| m.uid == member.uid) {
                    entry.1.push(member.clone());
                }
            } else {
                // Attach child piece to closest door master by distance to center
                let mut best_dist = f32::INFINITY;
                let mut best_idx = 0;
                for (idx, (master, _)) in sub_assemblies.iter().enumerate() {
                    let d = (member.pos - master.pos).length_squared();
                    if d < best_dist {
                        best_dist = d;
                        best_idx = idx;
                    }
                }
                sub_assemblies[best_idx].1.push(member.clone());
            }
        }

        // Trigger animations for all sub-assemblies in the group
        for (master_ent, pieces) in sub_assemblies {
            if master_ent.door_type == DoorType::Slide {
                let m_q = master_ent.rot_quat();
                let unit_dir_world = Vec3::from_array(master_ent.slide_dir);
                let local_unit = m_q.inverse() * unit_dir_world;
                let axis_idx = if local_unit.x.abs() > local_unit.y.abs() && local_unit.x.abs() > local_unit.z.abs() {
                    0
                } else if local_unit.y.abs() > local_unit.x.abs() && local_unit.y.abs() > local_unit.z.abs() {
                    1
                } else {
                    2
                };

                let (_slide_dist, full_disp) = if master_ent.is_poly() {
                    let lu_norm = local_unit.normalize_or_zero();
                    let l_verts = master_ent.get_local_verts();
                    let mut mn_p = f32::INFINITY;
                    let mut mx_p = f32::NEG_INFINITY;
                    for v in l_verts {
                        let p = v.dot(lu_norm);
                        mn_p = mn_p.min(p);
                        mx_p = mx_p.max(p);
                    }
                    let span = (mx_p - mn_p).max(0.01);
                    let dist = snap_value((span * 0.9).max(0.01), 0.01);
                    let wd = unit_dir_world.normalize_or_zero() * dist;
                    (dist, wd)
                } else {
                    let dist = snap_value((master_ent.scale[axis_idx] * 0.9).max(0.01), 0.01);
                    let sign = if local_unit[axis_idx] >= 0.0 { 1.0 } else { -1.0 };
                    let mut local_full_disp = Vec3::ZERO;
                    local_full_disp[axis_idx] = sign * dist;
                    let fd = if master_ent.is_identity_rot() {
                        local_full_disp
                    } else {
                        m_q * local_full_disp
                    };
                    (dist, fd)
                };
                let slide_dist = _slide_dist;

                let active_disp = if !master_ent.door_open { full_disp } else { -full_disp };
                let duration = 0.07 + (slide_dist * 0.1);
                let speed = 1.0 / duration.max(0.05);

                for piece in &pieces {
                    if let Some(piece_mut) = scene.get_entity_by_uid_mut(&piece.uid) {
                        piece_mut.is_animating = true;
                    }
                    self.door_animations.push(DoorAnimation {
                        ent_uid: piece.uid.clone(),
                        master_uid: master_ent.uid.clone(),
                        subspace: piece.subspace,
                        door_type: DoorType::Slide,
                        pivot: Vec3::ZERO,
                        axis: Vec3::ZERO,
                        current_angle: 0.0,
                        target_delta: 1.0,
                        speed,
                        original_pos: piece.pos,
                        original_scale: piece.scale,
                        slide_displacement: active_disp,
                        current_progress: 0.0,
                        smoothness: smooth_clamped,
                    });
                }
            } else {
                let Some((pivot, axis)) = Self::get_swing_pivot_and_axis(&master_ent, master_ent.hinge_edge) else {
                    continue;
                };

                let target_delta = if !master_ent.door_open { 90.0 } else { -90.0 };
                let dim_max = master_ent.scale.x.max(master_ent.scale.y).max(master_ent.scale.z);
                let duration = 0.07 + (dim_max * 0.1);
                let speed = target_delta / duration;

                for piece in &pieces {
                    if let Some(piece_mut) = scene.get_entity_by_uid_mut(&piece.uid) {
                        piece_mut.is_animating = true;
                    }
                    self.door_animations.push(DoorAnimation {
                        ent_uid: piece.uid.clone(),
                        master_uid: master_ent.uid.clone(),
                        subspace: piece.subspace,
                        door_type: DoorType::Swing,
                        pivot,
                        axis,
                        current_angle: 0.0,
                        target_delta,
                        speed,
                        original_pos: piece.pos,
                        original_scale: piece.scale,
                        slide_displacement: Vec3::ZERO,
                        current_progress: 0.0,
                        smoothness: smooth_clamped,
                    });
                }
            }
        }
    }

    #[inline]
    fn local_cube_face_basis(half: Vec3, f_idx: usize) -> (Vec3, Vec3, Vec3, Vec3) {
        let dx = half.x;
        let dy = half.y;
        let dz = half.z;
        match f_idx {
            0 => {
                // +X
                let lc1 = Vec3::new(dx, -dy, dz);
                let lc2 = Vec3::new(dx, -dy, -dz);
                let lc4 = Vec3::new(dx, dy, dz);
                (lc1, lc2 - lc1, lc4 - lc1, Vec3::X)
            }
            1 => {
                // -X
                let lc1 = Vec3::new(-dx, -dy, -dz);
                let lc2 = Vec3::new(-dx, -dy, dz);
                let lc4 = Vec3::new(-dx, dy, -dz);
                (lc1, lc2 - lc1, lc4 - lc1, Vec3::NEG_X)
            }
            2 => {
                // +Y
                let lc1 = Vec3::new(-dx, dy, dz);
                let lc2 = Vec3::new(dx, dy, dz);
                let lc4 = Vec3::new(-dx, dy, -dz);
                (lc1, lc2 - lc1, lc4 - lc1, Vec3::Y)
            }
            3 => {
                // -Y
                let lc1 = Vec3::new(-dx, -dy, -dz);
                let lc2 = Vec3::new(dx, -dy, -dz);
                let lc4 = Vec3::new(-dx, -dy, dz);
                (lc1, lc2 - lc1, lc4 - lc1, Vec3::NEG_Y)
            }
            4 => {
                // +Z
                let lc1 = Vec3::new(-dx, -dy, dz);
                let lc2 = Vec3::new(dx, -dy, dz);
                let lc4 = Vec3::new(-dx, dy, dz);
                (lc1, lc2 - lc1, lc4 - lc1, Vec3::Z)
            }
            _ => {
                // -Z
                let lc1 = Vec3::new(dx, -dy, -dz);
                let lc2 = Vec3::new(-dx, -dy, -dz);
                let lc4 = Vec3::new(dx, dy, -dz);
                (lc1, lc2 - lc1, lc4 - lc1, Vec3::NEG_Z)
            }
        }
    }

    #[inline]
    fn intersect_clip_rect_lists(a: &[FaceClipRect], b: &[FaceClipRect]) -> Vec<FaceClipRect> {
        let mut out = Vec::with_capacity(a.len().max(b.len()));
        for ra in a {
            for rb in b {
                let u0 = ra.u0.max(rb.u0);
                let v0 = ra.v0.max(rb.v0);
                let u1 = ra.u1.min(rb.u1);
                let v1 = ra.v1.min(rb.v1);
                if u1 - u0 > 1e-4 && v1 - v0 > 1e-4 {
                    out.push(FaceClipRect {
                        u0,
                        v0,
                        u1,
                        v1,
                        recessed: ra.recessed || rb.recessed,
                    });
                }
            }
        }
        out
    }

    fn compute_piece_fingerprint(
        ent: &Entity,
        meta: &EntityPlaneMeta,
        orig_pos: Vec3,
        orig_scale: Vec3,
    ) -> u64 {
        let mut h = 0xcbf29ce484222325u64;
        let mix_u32 = |h: &mut u64, v: u32| {
            for b in v.to_le_bytes() {
                *h ^= b as u64;
                *h = h.wrapping_mul(0x100000001b3);
            }
        };
        let mix_f32 = |h: &mut u64, f: f32| {
            mix_u32(h, (f * 10000.0).round() as i32 as u32);
        };
        for &v in orig_pos.to_array().iter().chain(orig_scale.to_array().iter()) {
            mix_f32(&mut h, v);
        }
        for &v in &ent.rot {
            mix_f32(&mut h, v);
        }
        mix_u32(&mut h, ent.subspace as u32);
        mix_f32(&mut h, ent.density);
        if let Some(ref poly) = ent.poly {
            mix_u32(&mut h, 0x504f4c59);
            mix_u32(&mut h, poly.verts.len() as u32);
            mix_u32(&mut h, poly.faces.len() as u32);
            for v in &poly.verts {
                for &c in v {
                    mix_f32(&mut h, c);
                }
            }
            for f in &poly.faces {
                mix_u32(&mut h, f.indices.len() as u32);
                for &idx in &f.indices {
                    mix_u32(&mut h, idx as u32);
                }
                for &c in &f.color {
                    mix_f32(&mut h, c);
                }
                mix_f32(&mut h, f.reflectivity);
                mix_u32(&mut h, if f.tiling { 1 } else { 0 });
                if let Some(ref tp) = f.texture {
                    for &b in tp.as_bytes() {
                        h ^= b as u64;
                        h = h.wrapping_mul(0x100000001b3);
                    }
                }
            }
        } else {
            for f in 0..6 {
                let fm = &meta.faces[f];
                mix_u32(
                    &mut h,
                    (fm.is_opaque as u32)
                        | ((fm.is_visible_trans as u32) << 1)
                        | ((fm.has_texture as u32) << 2)
                        | ((fm.is_tiling as u32) << 3),
                );
                mix_u32(&mut h, fm.mat_hash as u32);
                mix_u32(&mut h, (fm.mat_hash >> 32) as u32);
            }
        }
        h
    }

    pub fn generate_animating_door_vertices_with_bounds(
        &self,
        scene: &Scene,
        texture_manager: &mut TextureManager,
    ) -> std::collections::HashMap<(u8, crate::scene::BatchKey), (Vec<crate::render::Vertex>, Vec3, Vec3)> {
        use crate::render::Vertex;
        use crate::scene::BatchKey;

        if self.door_animations.is_empty() {
            self.assembly_cache.lock().clear();
            return std::collections::HashMap::new();
        }

        let mut batches: std::collections::HashMap<(u8, BatchKey), (Vec<Vertex>, Vec3, Vec3)> =
            std::collections::HashMap::new();
        let white_tex_id = texture_manager.get_white_texture();

        let base_normals = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ];
        let faces_indices: [([usize; 4], usize); 6] = [
            ([1, 5, 6, 2], 0), // Right (+X)
            ([4, 0, 3, 7], 1), // Left (-X)
            ([3, 2, 6, 7], 2), // Top (+Y)
            ([4, 5, 1, 0], 3), // Bottom (-Y)
            ([0, 1, 2, 3], 4), // Front (+Z)
            ([5, 4, 7, 6], 5), // Back (-Z)
        ];

        struct PreparedAnimPiece<'a> {
            ent: &'a Entity,
            anim: &'a DoorAnimation,
            orig_q: Quat,
            orig_is_id: bool,
            cur_pos: Vec3,
            cur_q: Quat,
            cur_is_id: bool,
            corners_orig: [Vec3; 8],
            cv: [Vec3; 8],
            rot_mat: Mat3,
            cur_min: Vec3,
            cur_max: Vec3,
            ent_meta: EntityPlaneMeta,
            fingerprint: u64,
        }

        let door_groups = PlaneIndex::collect_door_groups(&scene.entities);
        let mut pieces: Vec<PreparedAnimPiece<'_>> = Vec::with_capacity(self.door_animations.len());
        let mut total_min = Vec3::splat(f32::INFINITY);
        let mut total_max = Vec3::splat(f32::NEG_INFINITY);

        for anim in &self.door_animations {
            let ent = match scene.get_entity_by_uid(&anim.ent_uid) {
                Some(e) => e,
                None => continue,
            };

            if let Some(ref poly) = ent.poly {
                for f in &poly.faces {
                    if let Some(ref tex_path) = f.texture {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }
            } else {
                for tex_opt in &ent.faces_textures {
                    if let Some(tex_path) = tex_opt {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }
            }

            let half = anim.original_scale * 0.5;
            let orig_is_id = ent.is_identity_rot();
            let orig_q = ent.rot_quat();
            let xp = |lp: Vec3| -> Vec3 {
                if orig_is_id {
                    anim.original_pos + lp
                } else {
                    anim.original_pos + orig_q * lp
                }
            };

            let corners_orig = [
                xp(Vec3::new(-half.x, -half.y, half.z)),
                xp(Vec3::new(half.x, -half.y, half.z)),
                xp(Vec3::new(half.x, half.y, half.z)),
                xp(Vec3::new(-half.x, half.y, half.z)),
                xp(Vec3::new(-half.x, -half.y, -half.z)),
                xp(Vec3::new(half.x, -half.y, -half.z)),
                xp(Vec3::new(half.x, half.y, -half.z)),
                xp(Vec3::new(-half.x, half.y, -half.z)),
            ];

            let is_slide = anim.door_type == DoorType::Slide;
            let eased = anim.eased_progress();
            let slide_offset = if is_slide {
                anim.slide_displacement * eased
            } else {
                Vec3::ZERO
            };

            let angle_rad = if !is_slide {
                (anim.target_delta * eased).to_radians()
            } else {
                0.0
            };
            let rot_mat = if !is_slide {
                Mat3::from_axis_angle(anim.axis, angle_rad)
            } else {
                Mat3::IDENTITY
            };
            let rot_q = if !is_slide {
                Quat::from_axis_angle(anim.axis, angle_rad)
            } else {
                Quat::IDENTITY
            };
            let cur_pos = if is_slide {
                anim.original_pos + slide_offset
            } else {
                anim.pivot + rot_mat * (anim.original_pos - anim.pivot)
            };
            let cur_q = rot_q * orig_q;
            let cur_is_id = quat_is_identity(cur_q);

            let mut cv = [Vec3::ZERO; 8];
            let mut cur_min = Vec3::splat(f32::INFINITY);
            let mut cur_max = Vec3::splat(f32::NEG_INFINITY);
            if let Some(ref poly) = ent.poly {
                for (i, p) in corners_orig.iter().enumerate() {
                    cv[i] = if is_slide {
                        *p + slide_offset
                    } else {
                        anim.pivot + rot_mat * (*p - anim.pivot)
                    };
                }
                for &lv_arr in &poly.verts {
                    let lv = Vec3::from_array(lv_arr);
                    let wp_orig = if orig_is_id {
                        anim.original_pos + lv
                    } else {
                        anim.original_pos + orig_q * lv
                    };
                    let wp = if is_slide {
                        wp_orig + slide_offset
                    } else {
                        anim.pivot + rot_mat * (wp_orig - anim.pivot)
                    };
                    cur_min = cur_min.min(wp);
                    cur_max = cur_max.max(wp);
                }
                if !cur_min.x.is_finite() {
                    cur_min = cur_pos - half;
                    cur_max = cur_pos + half;
                }
            } else {
                for (i, p) in corners_orig.iter().enumerate() {
                    let final_p = if is_slide {
                        *p + slide_offset
                    } else {
                        anim.pivot + rot_mat * (*p - anim.pivot)
                    };
                    cv[i] = final_p;
                    cur_min = cur_min.min(final_p);
                    cur_max = cur_max.max(final_p);
                }
            }

            total_min = total_min.min(cur_min);
            total_max = total_max.max(cur_max);

            let mut ent_meta = PlaneIndex::build_entity_meta(ent, &door_groups, texture_manager);
            ent_meta.is_door_member = true;
            let fingerprint =
                Self::compute_piece_fingerprint(ent, &ent_meta, anim.original_pos, anim.original_scale);

            pieces.push(PreparedAnimPiece {
                ent,
                anim,
                orig_q,
                orig_is_id,
                cur_pos,
                cur_q,
                cur_is_id,
                corners_orig,
                cv,
                rot_mat,
                cur_min,
                cur_max,
                ent_meta,
                fingerprint,
            });
        }

        if pieces.is_empty() {
            self.assembly_cache.lock().clear();
            return std::collections::HashMap::new();
        }

        // Группируем детали по жёстким подсборкам (master_uid) и строим/переиспользуем кэш
        // внутригруппового клиппинга и подавления Z-fighting.
        let mut by_master: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, p) in pieces.iter().enumerate() {
            by_master.entry(p.anim.master_uid.clone()).or_default().push(i);
        }

        {
            let mut cache = self.assembly_cache.lock();
            cache.retain(|m_uid, _| by_master.contains_key(m_uid));

            for (m_uid, p_indices) in &by_master {
                let mut sig: Vec<(String, u64)> = p_indices
                    .iter()
                    .map(|&pi| (pieces[pi].ent.uid.clone(), pieces[pi].fingerprint))
                    .collect();
                sig.sort_unstable_by(|a, b| a.0.cmp(&b.0));

                if cache.get(m_uid).map_or(true, |c| c.sig != sig) {
                    let mut box_clips: HashMap<String, [Vec<FaceClipRect>; 6]> = HashMap::new();
                    let mut poly_recessed: HashMap<String, Vec<bool>> = HashMap::new();

                    let intra_cands: Vec<CoplanarCandidate<'_>> = if p_indices.len() > 1 {
                        p_indices
                            .iter()
                            .map(|&pi| {
                                let p = &pieces[pi];
                                let (omn, omx) = if p.ent.is_poly() {
                                    let mut mn = Vec3::splat(f32::INFINITY);
                                    let mut mx = Vec3::splat(f32::NEG_INFINITY);
                                    if let Some(ref poly) = p.ent.poly {
                                        for &lv_arr in &poly.verts {
                                            let lv = Vec3::from_array(lv_arr);
                                            let wp = if p.orig_is_id {
                                                p.anim.original_pos + lv
                                            } else {
                                                p.anim.original_pos + p.orig_q * lv
                                            };
                                            mn = mn.min(wp);
                                            mx = mx.max(wp);
                                        }
                                    }
                                    (mn, mx)
                                } else {
                                    Obb::from_pos_scale_rot(
                                        p.anim.original_pos,
                                        p.anim.original_scale,
                                        p.orig_q,
                                    )
                                    .world_aabb()
                                };
                                CoplanarCandidate {
                                    ent: p.ent,
                                    pos: p.anim.original_pos,
                                    rot_q: p.orig_q,
                                    is_id: p.orig_is_id,
                                    aabb_min: omn,
                                    aabb_max: omx,
                                    is_door_member: true,
                                }
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };

                    for (local_i, &pi) in p_indices.iter().enumerate() {
                        let piece = &pieces[pi];
                        let ent = piece.ent;

                        if let Some(ref poly) = ent.poly {
                            let mut recs = vec![false; poly.faces.len()];
                            if p_indices.len() > 1 {
                                for (fi, f) in poly.faces.iter().enumerate() {
                                    if f.indices.len() < 3 {
                                        continue;
                                    }
                                    let ln = Vec3::from_array(f.normal).normalize_or_zero();
                                    let wn = if piece.orig_is_id {
                                        ln
                                    } else {
                                        (piece.orig_q * ln).normalize_or_zero()
                                    };
                                    let face_pts_w: Vec<Vec3> = f
                                        .indices
                                        .iter()
                                        .map(|&vi| {
                                            let lv = Vec3::from_array(poly.verts[vi as usize]);
                                            if piece.orig_is_id {
                                                piece.anim.original_pos + lv
                                            } else {
                                                piece.anim.original_pos + piece.orig_q * lv
                                            }
                                        })
                                        .collect();
                                    let p0 = face_pts_w[0];
                                    let mut area = 0.0f32;
                                    for k in 1..(face_pts_w.len() - 1) {
                                        area += 0.5
                                            * (face_pts_w[k] - p0)
                                                .cross(face_pts_w[k + 1] - p0)
                                                .length();
                                    }
                                    let base_alpha = f.color[3];
                                    let has_alpha_tex = f
                                        .texture
                                        .as_deref()
                                        .filter(|tp| !texture_manager.is_audio_texture(tp))
                                        .map_or(false, |tp| {
                                            texture_manager
                                                .get_texture_info(tp)
                                                .map_or(true, |info| info.has_alpha)
                                        });
                                    let is_opq = ent.density >= 0.99
                                        && base_alpha >= 0.99
                                        && !has_alpha_tex;
                                    let is_vt = !is_opq && base_alpha >= 0.01;
                                    recs[fi] = check_coplanar_recess_against_unaligned(
                                        ent,
                                        piece.orig_q,
                                        true,
                                        &face_pts_w,
                                        wn,
                                        area,
                                        is_opq,
                                        is_vt,
                                        ent.density,
                                        false,
                                        &intra_cands,
                                        texture_manager,
                                    );
                                }
                            }
                            poly_recessed.insert(ent.uid.clone(), recs);
                        } else if p_indices.len() <= 1 {
                            let full = vec![FaceClipRect {
                                u0: 0.0,
                                v0: 0.0,
                                u1: 1.0,
                                v1: 1.0,
                                recessed: false,
                            }];
                            box_clips.insert(
                                ent.uid.clone(),
                                [
                                    full.clone(),
                                    full.clone(),
                                    full.clone(),
                                    full.clone(),
                                    full.clone(),
                                    full,
                                ],
                            );
                        } else {
                            let half = piece.anim.original_scale * 0.5;
                            let mut local_our = piece.ent_meta.clone();
                            local_our.min = -half;
                            local_our.max = half;
                            local_our.is_door_member = true;

                            let our_inv_q = piece.orig_q.inverse();
                            let our_cand = &intra_cands[local_i];
                            let mut local_aligned = Vec::new();
                            let mut has_unaligned_or_poly = false;

                            for (other_li, &other_pi) in p_indices.iter().enumerate() {
                                if other_pi == pi {
                                    continue;
                                }
                                let other_p = &pieces[other_pi];
                                let other_cand = &intra_cands[other_li];
                                if other_cand.aabb_max.x < our_cand.aabb_min.x - 0.02
                                    || other_cand.aabb_min.x > our_cand.aabb_max.x + 0.02
                                    || other_cand.aabb_max.y < our_cand.aabb_min.y - 0.02
                                    || other_cand.aabb_min.y > our_cand.aabb_max.y + 0.02
                                    || other_cand.aabb_max.z < our_cand.aabb_min.z - 0.02
                                    || other_cand.aabb_min.z > our_cand.aabb_max.z + 0.02
                                {
                                    continue;
                                }
                                if other_p.ent.is_poly()
                                    || !quat_is_axis_aligned(our_inv_q * other_p.orig_q)
                                {
                                    has_unaligned_or_poly = true;
                                } else {
                                    local_aligned.push(build_local_meta_for_pose(
                                        &other_p.ent_meta,
                                        other_p.anim.original_pos,
                                        other_p.anim.original_scale,
                                        other_p.orig_q,
                                        piece.anim.original_pos,
                                        our_inv_q,
                                    ));
                                }
                            }

                            let mut per_face: [Vec<FaceClipRect>; 6] = [
                                Vec::new(),
                                Vec::new(),
                                Vec::new(),
                                Vec::new(),
                                Vec::new(),
                                Vec::new(),
                            ];
                            for f_idx in 0..6 {
                                let (lc1, lu_vec, lv_vec, local_norm) =
                                    Self::local_cube_face_basis(half, f_idx);
                                let mut rects = if local_aligned.is_empty() {
                                    vec![FaceClipRect {
                                        u0: 0.0,
                                        v0: 0.0,
                                        u1: 1.0,
                                        v1: 1.0,
                                        recessed: false,
                                    }]
                                } else {
                                    clip_axis_aligned_face_against_meta(
                                        &local_our,
                                        f_idx,
                                        lc1,
                                        lu_vec,
                                        lv_vec,
                                        local_aligned.iter(),
                                    )
                                };
                                if has_unaligned_or_poly && !rects.is_empty() {
                                    let face_meta = local_our.faces[f_idx];
                                    let orig_wn = if piece.orig_is_id {
                                        local_norm
                                    } else {
                                        (piece.orig_q * local_norm).normalize_or_zero()
                                    };
                                    let xform_orig = |lp: Vec3| -> Vec3 {
                                        if piece.orig_is_id {
                                            piece.anim.original_pos + lp
                                        } else {
                                            piece.anim.original_pos + piece.orig_q * lp
                                        }
                                    };
                                    for cr in &mut rects {
                                        if cr.recessed {
                                            continue;
                                        }
                                        let rc1 = xform_orig(lc1 + lu_vec * cr.u0 + lv_vec * cr.v0);
                                        let rc2 = xform_orig(lc1 + lu_vec * cr.u1 + lv_vec * cr.v0);
                                        let rc3 = xform_orig(lc1 + lu_vec * cr.u1 + lv_vec * cr.v1);
                                        let rc4 = xform_orig(lc1 + lu_vec * cr.u0 + lv_vec * cr.v1);
                                        let sub_area =
                                            face_meta.area * (cr.u1 - cr.u0) * (cr.v1 - cr.v0);
                                        if check_coplanar_recess_against_unaligned(
                                            ent,
                                            piece.orig_q,
                                            true,
                                            &[rc1, rc2, rc3, rc4],
                                            orig_wn,
                                            sub_area,
                                            face_meta.is_opaque,
                                            face_meta.is_visible_trans,
                                            ent.density,
                                            true,
                                            &intra_cands,
                                            texture_manager,
                                        ) {
                                            cr.recessed = true;
                                        }
                                    }
                                }
                                per_face[f_idx] = rects;
                            }
                            box_clips.insert(ent.uid.clone(), per_face);
                        }
                    }

                    cache.insert(
                        m_uid.clone(),
                        CachedDoorAssembly {
                            sig,
                            box_clips,
                            poly_recessed,
                            ext_meta_cache: HashMap::new(),
                        },
                    );
                }
            }
        }

        // Собираем статических соседей вокруг всех анимируемых деталей двери из SpatialGrid с кэшем метаданных
        let pad = Vec3::splat(0.05);
        let (scx, scy, scz) = get_chunk_coord(total_min - pad);
        let (ecx, ecy, ecz) = get_chunk_coord(total_max + pad);
        let mut seen_idx = HashSet::new();

        struct StaticExtCandidate<'a> {
            ent: &'a Entity,
            rot_q: Quat,
            is_id: bool,
            aabb_min: Vec3,
            aabb_max: Vec3,
            meta: EntityPlaneMeta,
        }

        let mut static_ext_cands: Vec<StaticExtCandidate<'_>> = Vec::new();
        let active_subs: HashSet<u8> = pieces.iter().map(|p| p.ent.subspace).collect();
        let mut cache_guard = self.assembly_cache.lock();
        let first_master = pieces[0].anim.master_uid.clone();

        for &sub_id in &active_subs {
            for cx in scx..=ecx {
                for cy in scy..=ecy {
                    for cz in scz..=ecz {
                        for &idx in scene.spatial_grid.get_entities_in_chunk_subspace(sub_id, (cx, cy, cz)) {
                            if !seen_idx.insert(idx) {
                                continue;
                            }
                            if let Some(other) = scene.entities.get(idx) {
                                if other.is_hole || other.is_portal || other.is_animating {
                                    continue;
                                }
                                let (omin, omax) = other.get_aabb();
                                if omax.x < total_min.x - 0.05
                                    || omin.x > total_max.x + 0.05
                                    || omax.y < total_min.y - 0.05
                                    || omin.y > total_max.y + 0.05
                                    || omax.z < total_min.z - 0.05
                                    || omin.z > total_max.z + 0.05
                                {
                                    continue;
                                }
                                let cached_entry = cache_guard
                                    .get(&first_master)
                                    .and_then(|asm| asm.ext_meta_cache.get(&other.uid))
                                    .filter(|cm| cm.aabb_min == omin && cm.aabb_max == omax)
                                    .cloned();
                                let cm = if let Some(hit) = cached_entry {
                                    hit
                                } else {
                                    if let Some(ref poly) = other.poly {
                                        for f in &poly.faces {
                                            if let Some(ref tp) = f.texture {
                                                if texture_manager.get_texture_info(tp).is_none()
                                                    && !tp.starts_with("textures/tex_")
                                                {
                                                    let _ = texture_manager.load_from_file(tp);
                                                }
                                            }
                                        }
                                    } else {
                                        for tex_opt in &other.faces_textures {
                                            if let Some(tp) = tex_opt {
                                                if texture_manager.get_texture_info(tp).is_none()
                                                    && !tp.starts_with("textures/tex_")
                                                {
                                                    let _ = texture_manager.load_from_file(tp);
                                                }
                                            }
                                        }
                                    }
                                    let built = CachedExtMeta {
                                        rot_q: other.rot_quat(),
                                        is_id: other.is_identity_rot(),
                                        aabb_min: omin,
                                        aabb_max: omax,
                                        meta: PlaneIndex::build_entity_meta(
                                            other,
                                            &door_groups,
                                            texture_manager,
                                        ),
                                    };
                                    if let Some(asm) = cache_guard.get_mut(&first_master) {
                                        asm.ext_meta_cache.insert(other.uid.clone(), built.clone());
                                    }
                                    built
                                };
                                static_ext_cands.push(StaticExtCandidate {
                                    ent: other,
                                    rot_q: cm.rot_q,
                                    is_id: cm.is_id,
                                    aabb_min: cm.aabb_min,
                                    aabb_max: cm.aabb_max,
                                    meta: cm.meta,
                                });
                            }
                        }
                    }
                }
            }
        }

        for (pi, piece) in pieces.iter().enumerate() {
            let ent = piece.ent;
            let anim = piece.anim;
            let cv = &piece.cv;

            // Собираем внешние (статические и принадлежащие другим створкам) кандидаты, пересекающиеся с текущей позой детали
            let mut ext_aligned: Vec<EntityPlaneMeta> = Vec::new();
            let mut ext_coplanar: Vec<CoplanarCandidate<'_>> = Vec::new();
            let cur_inv_q = piece.cur_q.inverse();

            for sc in &static_ext_cands {
                if sc.ent.subspace != ent.subspace {
                    continue;
                }
                if sc.aabb_max.x < piece.cur_min.x - 0.02
                    || sc.aabb_min.x > piece.cur_max.x + 0.02
                    || sc.aabb_max.y < piece.cur_min.y - 0.02
                    || sc.aabb_min.y > piece.cur_max.y + 0.02
                    || sc.aabb_max.z < piece.cur_min.z - 0.02
                    || sc.aabb_min.z > piece.cur_max.z + 0.02
                {
                    continue;
                }
                ext_coplanar.push(CoplanarCandidate {
                    ent: sc.ent,
                    pos: sc.ent.pos,
                    rot_q: sc.rot_q,
                    is_id: sc.is_id,
                    aabb_min: sc.aabb_min,
                    aabb_max: sc.aabb_max,
                    is_door_member: sc.meta.is_door_member,
                });
                if !ent.is_poly()
                    && !sc.ent.is_poly()
                    && quat_is_axis_aligned(cur_inv_q * sc.rot_q)
                {
                    ext_aligned.push(build_local_meta_for_pose(
                        &sc.meta,
                        sc.ent.pos,
                        sc.ent.scale,
                        sc.rot_q,
                        piece.cur_pos,
                        cur_inv_q,
                    ));
                }
            }

            if by_master.len() > 1 {
                for (other_pi, other_p) in pieces.iter().enumerate() {
                    if other_pi == pi
                        || other_p.anim.master_uid == anim.master_uid
                        || other_p.ent.subspace != ent.subspace
                    {
                        continue;
                    }
                    if other_p.cur_max.x < piece.cur_min.x - 0.02
                        || other_p.cur_min.x > piece.cur_max.x + 0.02
                        || other_p.cur_max.y < piece.cur_min.y - 0.02
                        || other_p.cur_min.y > piece.cur_max.y + 0.02
                        || other_p.cur_max.z < piece.cur_min.z - 0.02
                        || other_p.cur_min.z > piece.cur_max.z + 0.02
                    {
                        continue;
                    }
                    ext_coplanar.push(CoplanarCandidate {
                        ent: other_p.ent,
                        pos: other_p.cur_pos,
                        rot_q: other_p.cur_q,
                        is_id: other_p.cur_is_id,
                        aabb_min: other_p.cur_min,
                        aabb_max: other_p.cur_max,
                        is_door_member: true,
                    });
                    if !ent.is_poly()
                        && !other_p.ent.is_poly()
                        && quat_is_axis_aligned(cur_inv_q * other_p.cur_q)
                    {
                        ext_aligned.push(build_local_meta_for_pose(
                            &other_p.ent_meta,
                            other_p.cur_pos,
                            other_p.anim.original_scale,
                            other_p.cur_q,
                            piece.cur_pos,
                            cur_inv_q,
                        ));
                    }
                }
            }

            let cached_asm = cache_guard.get(&anim.master_uid);

            if let Some(ref poly) = ent.poly {
                let is_slide = anim.door_type == DoorType::Slide;
                let eased = anim.eased_progress();
                let slide_offset = if is_slide {
                    anim.slide_displacement * eased
                } else {
                    Vec3::ZERO
                };
                let world_verts: Vec<Vec3> = poly
                    .verts
                    .iter()
                    .map(|&v| {
                        let lv = Vec3::from_array(v);
                        if piece.orig_is_id {
                            anim.original_pos + lv
                        } else {
                            anim.original_pos + piece.orig_q * lv
                        }
                    })
                    .collect();

                let cached_poly_recs = cached_asm
                    .and_then(|c| c.poly_recessed.get(&ent.uid));
                let poly_recess_dist = (ent.scale.min_element() * 0.25).clamp(0.0005, 0.002);

                for (f_idx, f) in poly.faces.iter().enumerate() {
                    if f.indices.len() < 3 {
                        continue;
                    }
                    let col = f.color;
                    let base_alpha = col[3];
                    let is_transparent = base_alpha < 0.99;
                    let emission = col[4];
                    let gloss = col[5];

                    let ent_norm = if piece.orig_is_id {
                        Vec3::from_array(f.normal)
                    } else {
                        (piece.orig_q * Vec3::from_array(f.normal)).normalize_or_zero()
                    };
                    let rot_norm = (piece.rot_mat * ent_norm).normalize_or_zero();
                    let normal_arr = rot_norm.to_array();
                    let color_rgba = [col[0], col[1], col[2], col[3]];

                    let mut target_tex_id = white_tex_id;
                    let mut target_mode = 0;
                    let mut has_texture = false;
                    if let Some(tex_path) = &f.texture {
                        if !texture_manager.is_audio_texture(tex_path) {
                            if let Some(found_id) = texture_manager.load_from_file(tex_path) {
                                target_tex_id = found_id;
                                target_mode = if f.tiling { 2 } else { 1 };
                                has_texture = true;
                            }
                        } else {
                            let _ = texture_manager.load_from_file(tex_path);
                        }
                    }
                    let tex_has_alpha = has_texture
                        && f.texture
                            .as_deref()
                            .and_then(|tp| texture_manager.get_texture_info(tp))
                            .map_or(false, |info| info.has_alpha);
                    let reflect = encode_surface_reflect_ex(
                        f.reflectivity,
                        ent.density,
                        is_transparent || tex_has_alpha,
                    );

                    let mut is_recessed = cached_poly_recs
                        .and_then(|v| v.get(f_idx))
                        .copied()
                        .unwrap_or(false);
                    if !is_recessed && !ext_coplanar.is_empty() {
                        let face_pts_w: Vec<Vec3> = f
                            .indices
                            .iter()
                            .map(|&vi| {
                                let wp_orig = world_verts[vi as usize];
                                if is_slide {
                                    wp_orig + slide_offset
                                } else {
                                    anim.pivot + piece.rot_mat * (wp_orig - anim.pivot)
                                }
                            })
                            .collect();
                        let p0_w = face_pts_w[0];
                        let mut face_area = 0.0f32;
                        for k in 1..(face_pts_w.len() - 1) {
                            face_area += 0.5
                                * (face_pts_w[k] - p0_w)
                                    .cross(face_pts_w[k + 1] - p0_w)
                                    .length();
                        }
                        let has_alpha_tex = f
                            .texture
                            .as_deref()
                            .filter(|tp| !texture_manager.is_audio_texture(tp))
                            .map_or(false, |tp| {
                                texture_manager
                                    .get_texture_info(tp)
                                    .map_or(true, |info| info.has_alpha)
                            });
                        let is_opq = ent.density >= 0.99 && base_alpha >= 0.99 && !has_alpha_tex;
                        let is_vt = !is_opq && base_alpha >= 0.01;
                        is_recessed = check_coplanar_recess_against_unaligned(
                            ent,
                            piece.cur_q,
                            true,
                            &face_pts_w,
                            rot_norm,
                            face_area,
                            is_opq,
                            is_vt,
                            ent.density,
                            false,
                            &ext_coplanar,
                            texture_manager,
                        );
                    }
                    let poly_recess_offset = if is_recessed {
                        -rot_norm * poly_recess_dist
                    } else {
                        Vec3::ZERO
                    };

                    let batch_key = (ent.subspace, (target_tex_id, target_mode, is_transparent));
                    let entry = batches.entry(batch_key).or_insert_with(|| {
                        (
                            Vec::new(),
                            Vec3::splat(f32::INFINITY),
                            Vec3::splat(f32::NEG_INFINITY),
                        )
                    });
                    let target_list = &mut entry.0;
                    entry.1 = entry.1.min(piece.cur_min);
                    entry.2 = entry.2.max(piece.cur_max);

                    let uv_o = Vec3::from_array(f.uv_origin);
                    let uv_u = Vec3::from_array(f.uv_u);
                    let uv_v = Vec3::from_array(f.uv_v);
                    let u_len = uv_u.length();
                    let v_len = uv_v.length();
                    let face_aspect = if v_len > 0.001 { u_len / v_len } else { 1.0 };
                    let uv_data = &f.uv_data;
                    let u_dir_n = if u_len > 1e-5 { uv_u / u_len } else { Vec3::X };
                    let v_dir_n = if v_len > 1e-5 { uv_v / v_len } else { Vec3::Y };
                    let w_u_dir = if piece.orig_is_id { u_dir_n } else { piece.orig_q * u_dir_n };
                    let w_v_dir = if piece.orig_is_id { v_dir_n } else { piece.orig_q * v_dir_n };

                    let map_vert = |vi: u16| -> (Vertex, Vec3) {
                        let lv = Vec3::from_array(poly.verts[vi as usize]);
                        let wp_orig = world_verts[vi as usize];
                        let wp = (if is_slide {
                            wp_orig + slide_offset
                        } else {
                            anim.pivot + piece.rot_mat * (wp_orig - anim.pivot)
                        }) + poly_recess_offset;
                        let uv = if has_texture {
                            let raw_u = if u_len > 1e-5 { (lv - uv_o).dot(uv_u) / (u_len * u_len) } else { 0.5 };
                            let raw_v = if v_len > 1e-5 { (lv - uv_o).dot(uv_v) / (v_len * v_len) } else { 0.5 };
                            uv_data
                                .transform_face_uv(glam::Vec2::new(raw_u, raw_v), face_aspect)
                                .to_array()
                        } else {
                            [wp_orig.dot(w_u_dir) * 0.03, wp_orig.dot(w_v_dir) * 0.03]
                        };
                        (
                            Vertex::new(wp.to_array(), color_rgba, normal_arr, uv, emission, gloss, reflect),
                            wp,
                        )
                    };

                    let (v0, p0) = map_vert(f.indices[0]);
                    for i in 1..(f.indices.len() - 1) {
                        let (v1, p1) = map_vert(f.indices[i]);
                        let (v2, p2) = map_vert(f.indices[i + 1]);
                        if (p1 - p0).cross(p2 - p0).dot(rot_norm) < 0.0 {
                            target_list.push(v0);
                            target_list.push(v2);
                            target_list.push(v1);
                        } else {
                            target_list.push(v0);
                            target_list.push(v1);
                            target_list.push(v2);
                        }
                    }
                }
                continue;
            }

            let half = anim.original_scale * 0.5;
            let mut local_our_cur = piece.ent_meta.clone();
            local_our_cur.min = -half;
            local_our_cur.max = half;
            local_our_cur.is_door_member = true;
            let cached_box_faces = cached_asm.and_then(|c| c.box_clips.get(&ent.uid));

            for &(indices, f_idx) in &faces_indices {
                let col = ent.faces_colors[f_idx];
                let base_alpha = col[3];
                let is_transparent = base_alpha < 0.99;
                let emission = col[4];
                let gloss = col[5];
                let tex_has_alpha = ent.faces_textures[f_idx]
                    .as_deref()
                    .filter(|tp| !texture_manager.is_audio_texture(tp))
                    .and_then(|tp| texture_manager.get_texture_info(tp))
                    .map_or(false, |info| info.has_alpha);
                let reflect = encode_surface_reflect_ex(
                    ent.faces_reflectivity[f_idx],
                    ent.density,
                    is_transparent || tex_has_alpha,
                );

                let ent_norm = if piece.orig_is_id {
                    base_normals[f_idx]
                } else {
                    piece.orig_q * base_normals[f_idx]
                };
                let rot_norm = (piece.rot_mat * ent_norm).normalize_or_zero();
                let c1 = cv[indices[0]];
                let c2 = cv[indices[1]];
                let c4 = cv[indices[3]];
                let u_vec = c2 - c1;
                let v_vec = c4 - c1;

                let mut clip_rects = if let Some(faces_arr) = cached_box_faces {
                    faces_arr[f_idx].clone()
                } else {
                    vec![FaceClipRect {
                        u0: 0.0,
                        v0: 0.0,
                        u1: 1.0,
                        v1: 1.0,
                        recessed: false,
                    }]
                };
                if clip_rects.is_empty() {
                    continue;
                }

                if !ext_aligned.is_empty() {
                    let (lc1, lu_vec, lv_vec, _) = Self::local_cube_face_basis(half, f_idx);
                    let ext_rects = clip_axis_aligned_face_against_meta(
                        &local_our_cur,
                        f_idx,
                        lc1,
                        lu_vec,
                        lv_vec,
                        ext_aligned.iter(),
                    );
                    clip_rects = Self::intersect_clip_rect_lists(&clip_rects, &ext_rects);
                    if clip_rects.is_empty() {
                        continue;
                    }
                }

                if !ext_coplanar.is_empty() {
                    let face_meta = local_our_cur.faces[f_idx];
                    for cr in &mut clip_rects {
                        if cr.recessed {
                            continue;
                        }
                        let rc1 = c1 + u_vec * cr.u0 + v_vec * cr.v0;
                        let rc2 = c1 + u_vec * cr.u1 + v_vec * cr.v0;
                        let rc3 = c1 + u_vec * cr.u1 + v_vec * cr.v1;
                        let rc4 = c1 + u_vec * cr.u0 + v_vec * cr.v1;
                        let sub_area = face_meta.area * (cr.u1 - cr.u0) * (cr.v1 - cr.v0);
                        if check_coplanar_recess_against_unaligned(
                            ent,
                            piece.cur_q,
                            true,
                            &[rc1, rc2, rc3, rc4],
                            rot_norm,
                            sub_area,
                            face_meta.is_opaque,
                            face_meta.is_visible_trans,
                            ent.density,
                            true,
                            &ext_coplanar,
                            texture_manager,
                        ) {
                            cr.recessed = true;
                        }
                    }
                }

                let mut target_tex_id = white_tex_id;
                let mut target_mode = 0;
                let mut has_texture = false;

                if let Some(tex_path) = &ent.faces_textures[f_idx] {
                    if !texture_manager.is_audio_texture(tex_path) {
                        if let Some(found_id) = texture_manager.load_from_file(tex_path) {
                            target_tex_id = found_id;
                            target_mode = if ent.faces_tiling[f_idx] { 2 } else { 1 };
                            has_texture = true;
                        }
                    } else {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }

                let batch_key = (ent.subspace, (target_tex_id, target_mode, is_transparent));
                let entry = batches.entry(batch_key).or_insert_with(|| {
                    (
                        Vec::new(),
                        Vec3::splat(f32::INFINITY),
                        Vec3::splat(f32::NEG_INFINITY),
                    )
                });
                let target_list = &mut entry.0;
                entry.1 = entry.1.min(piece.cur_min);
                entry.2 = entry.2.max(piece.cur_max);

                let normal_arr = rot_norm.to_array();
                let color_rgba = [col[0], col[1], col[2], col[3]];

                let mut face_aspect = 1.0f32;
                if f_idx == 0 || f_idx == 1 {
                    if anim.original_scale.y > 0.001 {
                        face_aspect = anim.original_scale.z / anim.original_scale.y;
                    }
                } else if f_idx == 2 || f_idx == 3 {
                    if anim.original_scale.z > 0.001 {
                        face_aspect = anim.original_scale.x / anim.original_scale.z;
                    }
                } else if f_idx == 4 || f_idx == 5 {
                    if anim.original_scale.y > 0.001 {
                        face_aspect = anim.original_scale.x / anim.original_scale.y;
                    }
                }

                let face_thick = match f_idx {
                    0 | 1 => anim.original_scale.x,
                    2 | 3 => anim.original_scale.y,
                    _ => anim.original_scale.z,
                };
                let recess_dist = (face_thick * 0.25).min(0.002);

                let o_c1 = piece.corners_orig[indices[0]];
                let o_u = piece.corners_orig[indices[1]] - o_c1;
                let o_v = piece.corners_orig[indices[3]] - o_c1;

                for cr in clip_rects {
                    let offset_vec = if cr.recessed {
                        -rot_norm * recess_dist
                    } else {
                        Vec3::ZERO
                    };
                    let p0 = (c1 + u_vec * cr.u0 + v_vec * cr.v0 + offset_vec).to_array();
                    let p1 = (c1 + u_vec * cr.u1 + v_vec * cr.v0 + offset_vec).to_array();
                    let p2 = (c1 + u_vec * cr.u1 + v_vec * cr.v1 + offset_vec).to_array();
                    let p3 = (c1 + u_vec * cr.u0 + v_vec * cr.v1 + offset_vec).to_array();

                    let (uv0, uv1, uv2, uv3) = if has_texture {
                        let uv_data = &ent.faces_uv_data[f_idx];
                        (
                            uv_data.transform_face_uv(glam::Vec2::new(cr.u0, cr.v0), face_aspect).to_array(),
                            uv_data.transform_face_uv(glam::Vec2::new(cr.u1, cr.v0), face_aspect).to_array(),
                            uv_data.transform_face_uv(glam::Vec2::new(cr.u1, cr.v1), face_aspect).to_array(),
                            uv_data.transform_face_uv(glam::Vec2::new(cr.u0, cr.v1), face_aspect).to_array(),
                        )
                    } else {
                        let noise_scale = 0.03f32;
                        let o0 = (o_c1 + o_u * cr.u0 + o_v * cr.v0).to_array();
                        let o1 = (o_c1 + o_u * cr.u1 + o_v * cr.v0).to_array();
                        let o2 = (o_c1 + o_u * cr.u1 + o_v * cr.v1).to_array();
                        let o3 = (o_c1 + o_u * cr.u0 + o_v * cr.v1).to_array();
                        let get_world_uv = |pt: [f32; 3]| -> [f32; 2] {
                            if f_idx == 0 || f_idx == 1 {
                                [pt[2] * noise_scale, pt[1] * noise_scale]
                            } else if f_idx == 2 || f_idx == 3 {
                                [pt[0] * noise_scale, pt[2] * noise_scale]
                            } else {
                                [pt[0] * noise_scale, pt[1] * noise_scale]
                            }
                        };
                        (get_world_uv(o0), get_world_uv(o1), get_world_uv(o2), get_world_uv(o3))
                    };

                    target_list.push(Vertex::new(p0, color_rgba, normal_arr, uv0, emission, gloss, reflect));
                    target_list.push(Vertex::new(p1, color_rgba, normal_arr, uv1, emission, gloss, reflect));
                    target_list.push(Vertex::new(p2, color_rgba, normal_arr, uv2, emission, gloss, reflect));

                    target_list.push(Vertex::new(p0, color_rgba, normal_arr, uv0, emission, gloss, reflect));
                    target_list.push(Vertex::new(p2, color_rgba, normal_arr, uv2, emission, gloss, reflect));
                    target_list.push(Vertex::new(p3, color_rgba, normal_arr, uv3, emission, gloss, reflect));
                }
            }
        }

        batches
    }

    pub fn update(&mut self, scene: &mut Scene, dt: f32) -> bool {
        let mut finished_indices = Vec::new();

        for (i, anim) in self.door_animations.iter_mut().enumerate() {
            let mut finished = false;
            if anim.door_type == DoorType::Slide {
                anim.current_progress += anim.speed * dt;
                if anim.current_progress >= 1.0 {
                    anim.current_progress = 1.0;
                    finished = true;
                }
            } else {
                let prog_speed = if anim.target_delta.abs() > 1e-4 {
                    (anim.speed / anim.target_delta).abs()
                } else {
                    5.0
                };
                anim.current_progress += prog_speed * dt;
                if anim.current_progress >= 1.0 {
                    anim.current_progress = 1.0;
                    anim.current_angle = anim.target_delta;
                    finished = true;
                } else {
                    anim.current_angle = anim.target_delta * anim.eased_progress();
                }
            }
            if finished {
                finished_indices.push(i);
            }
        }

        if finished_indices.is_empty() {
            return false;
        }

        finished_indices.sort_by(|a, b| b.cmp(a));
        let mut finished_anims = Vec::with_capacity(finished_indices.len());
        for idx in finished_indices {
            finished_anims.push(self.door_animations.remove(idx));
        }

        let mut master_rot_deltas: std::collections::HashMap<String, Vec3> =
            std::collections::HashMap::new();
        for anim in &finished_anims {
            if anim.door_type == DoorType::Swing && anim.ent_uid == anim.master_uid {
                if let Some(ent) = scene.get_entity_by_uid(&anim.ent_uid) {
                    if !ent.is_identity_rot() || ent.is_poly() {
                        let dq = Quat::from_axis_angle(anim.axis, anim.target_delta.to_radians());
                        let new_pos = anim.pivot + dq * (anim.original_pos - anim.pivot);
                        let new_q = snap_quat_orthogonal(dq * ent.rot_quat());
                        let snapped = if ent.is_poly() {
                            snap_points_nearest_vertex_to_grid(new_pos, new_q, &ent.get_local_verts(), 0.01)
                        } else {
                            snap_entity_nearest_vertex_to_grid(
                                new_pos,
                                anim.original_scale,
                                new_q,
                                0.01,
                            )
                        };
                        master_rot_deltas.insert(anim.master_uid.clone(), snapped - new_pos);
                    }
                }
            }
        }

        for anim in finished_anims {
            if anim.door_type == DoorType::Slide {
                if let Some(ent) = scene.get_entity_by_uid_mut(&anim.ent_uid) {
                    ent.is_animating = false;
                    let target_pos = anim.original_pos + anim.slide_displacement;
                    if ent.is_poly() {
                        let q = ent.rot_quat();
                        let l_verts = ent.get_local_verts();
                        ent.pos = snap_points_nearest_vertex_to_grid(target_pos, q, &l_verts, 0.01);
                        ent.scale = anim.original_scale;
                    } else if ent.is_identity_rot() {
                        let (p, s) = snap_bounds_to_grid_3d(target_pos, anim.original_scale, 0.01);
                        ent.pos = p;
                        ent.scale = s;
                    } else {
                        let q = ent.rot_quat();
                        ent.pos = snap_entity_nearest_vertex_to_grid(target_pos, anim.original_scale, q, 0.01);
                        ent.scale = anim.original_scale;
                    }
                    ent.door_open = !ent.door_open;
                }
            } else {
                let is_simple_id = scene
                    .get_entity_by_uid(&anim.ent_uid)
                    .map_or(true, |e| e.is_identity_rot() && !e.is_poly());
                if is_simple_id {
                    let pivot = anim.pivot;
                    let rotation_angle = anim.target_delta;
                    let axis_idx = if anim.axis.x.abs() > anim.axis.y.abs() && anim.axis.x.abs() > anim.axis.z.abs() {
                        0
                    } else if anim.axis.y.abs() > anim.axis.x.abs() && anim.axis.y.abs() > anim.axis.z.abs() {
                        1
                    } else {
                        2
                    };

                    let rel_pos = anim.original_pos - pivot;
                    let mut new_rel = rel_pos;
                    let mut new_scale = anim.original_scale;
                    let is_positive = rotation_angle > 0.0;

                    if axis_idx == 1 {
                        if is_positive {
                            new_rel.x = rel_pos.z;
                            new_rel.z = -rel_pos.x;
                        } else {
                            new_rel.x = -rel_pos.z;
                            new_rel.z = rel_pos.x;
                        }
                        new_scale.x = anim.original_scale.z;
                        new_scale.z = anim.original_scale.x;
                    } else if axis_idx == 0 {
                        if is_positive {
                            new_rel.y = -rel_pos.z;
                            new_rel.z = rel_pos.y;
                        } else {
                            new_rel.y = rel_pos.z;
                            new_rel.z = -rel_pos.y;
                        }
                        new_scale.y = anim.original_scale.z;
                        new_scale.z = anim.original_scale.y;
                    } else if axis_idx == 2 {
                        if is_positive {
                            new_rel.x = -rel_pos.y;
                            new_rel.y = rel_pos.x;
                        } else {
                            new_rel.x = rel_pos.y;
                            new_rel.y = -rel_pos.x;
                        }
                        new_scale.x = anim.original_scale.y;
                        new_scale.y = anim.original_scale.x;
                    }

                    if let Some(ent) = scene.get_entity_by_uid_mut(&anim.ent_uid) {
                        ent.is_animating = false;
                        let (p, s) = snap_bounds_to_grid_3d(pivot + new_rel, new_scale, 0.01);
                        ent.pos = p;
                        ent.scale = s;
                        let rot_dir = if rotation_angle > 0.0 { 1 } else { -1 };
                        TextureUtils::rotate_entity_data(ent, axis_idx, rot_dir);
                        ent.door_angle = 0.0;
                        ent.door_open = !ent.door_open;

                        if anim.ent_uid == anim.master_uid {
                            let (new_hinge, _, _) = Self::get_closest_edge_info(ent, pivot);
                            if new_hinge != -1 {
                                ent.hinge_edge = new_hinge;
                            }
                        }
                    }
                } else if let Some(ent) = scene.get_entity_by_uid_mut(&anim.ent_uid) {
                    ent.is_animating = false;
                    let dq = Quat::from_axis_angle(anim.axis, anim.target_delta.to_radians());
                    let new_pos = anim.pivot + dq * (anim.original_pos - anim.pivot);
                    let new_q = snap_quat_orthogonal(dq * ent.rot_quat());
                    let is_p = ent.is_poly();
                    let l_verts = ent.get_local_verts();
                    ent.pos = if let Some(&m_delta) = master_rot_deltas.get(&anim.master_uid) {
                        new_pos + m_delta
                    } else if is_p {
                        snap_points_nearest_vertex_to_grid(new_pos, new_q, &l_verts, 0.01)
                    } else {
                        snap_entity_nearest_vertex_to_grid(new_pos, anim.original_scale, new_q, 0.01)
                    };
                    ent.scale = anim.original_scale;
                    ent.set_rot_quat(new_q);
                    if is_p && ent.is_axis_aligned() {
                        ent.bake_orthogonal_rot_to_identity();
                    }
                    ent.door_angle = 0.0;
                    ent.door_open = !ent.door_open;
                    if is_p && anim.ent_uid == anim.master_uid {
                        let (new_hinge, _, _) = Self::get_closest_edge_info(ent, anim.pivot);
                        if new_hinge != -1 {
                            ent.hinge_edge = new_hinge;
                        }
                    }
                }
            }
        }

        scene.rebuild_spatial_grid();
        true
    }
}