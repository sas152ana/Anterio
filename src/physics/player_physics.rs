use glam::{Mat4, Vec2, Vec3};

use crate::camera::FpsCamera;
use crate::math::{point_in_convex_polygon_2d, sat_polyhedron_vs_aabb, Obb, Ray};
use crate::scene::{Entity, Scene};
use crate::tools::{
    check_portal_crossing, compute_convex_hull_2d_f32, compute_portal_transform,
    is_blocked_only_behind_portal, is_ground_level_portal, transform_camera_through_portal,
};

#[derive(Clone)]
enum ShapeCollider {
    Box(Obb),
    Poly {
        verts: Vec<Vec3>,
        normals: Vec<Vec3>,
        edge_dirs: Vec<Vec3>,
        aabb_min: Vec3,
        aabb_max: Vec3,
    },
}

impl ShapeCollider {
    fn from_poly_entity(ent: &Entity) -> Self {
        let (aabb_min, aabb_max) = ent.get_aabb();
        Self::Poly {
            verts: ent.get_world_vertices(),
            normals: ent.get_world_face_normals(),
            edge_dirs: ent.get_world_edge_dirs(),
            aabb_min,
            aabb_max,
        }
    }

    #[inline]
    fn world_aabb(&self) -> (Vec3, Vec3) {
        match self {
            ShapeCollider::Box(obb) => obb.world_aabb(),
            ShapeCollider::Poly {
                aabb_min, aabb_max, ..
            } => (*aabb_min, *aabb_max),
        }
    }

    #[inline]
    fn sat_mtv_against_aabb(&self, aabb_center: Vec3, aabb_half: Vec3) -> Option<(Vec3, f32)> {
        match self {
            ShapeCollider::Box(obb) => obb.sat_mtv_against_aabb(aabb_center, aabb_half),
            ShapeCollider::Poly {
                verts,
                normals,
                edge_dirs,
                aabb_min,
                aabb_max,
            } => {
                let amin = aabb_center - aabb_half;
                let amax = aabb_center + aabb_half;
                if amax.x <= aabb_min.x
                    || amin.x >= aabb_max.x
                    || amax.y <= aabb_min.y
                    || amin.y >= aabb_max.y
                    || amax.z <= aabb_min.z
                    || amin.z >= aabb_max.z
                {
                    return None;
                }
                sat_polyhedron_vs_aabb(verts, normals, edge_dirs, aabb_center, aabb_half)
            }
        }
    }

    #[inline]
    fn contains_point(&self, pt: Vec3) -> bool {
        match self {
            ShapeCollider::Box(obb) => {
                let lp = obb.rot.inverse() * (pt - obb.center);
                lp.x.abs() <= obb.half.x && lp.y.abs() <= obb.half.y && lp.z.abs() <= obb.half.z
            }
            ShapeCollider::Poly { .. } => self
                .sat_mtv_against_aabb(pt, Vec3::splat(0.001))
                .is_some(),
        }
    }
}

#[derive(Clone)]
enum HoleShape {
    Obb(Obb),
    Poly2D(Vec<Vec2>),
}

#[inline]
fn point_in_convex_polygon_2d_inset(pt: Vec2, poly: &[Vec2], inset: f32) -> bool {
    if poly.len() < 3 {
        return false;
    }
    if inset <= 0.0 {
        return point_in_convex_polygon_2d(pt, poly, -inset);
    }
    let mut pos_ok = true;
    let mut neg_ok = true;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let e = b - a;
        let len = e.length();
        if len < 1e-6 {
            continue;
        }
        let signed_dist = e.perp_dot(pt - a) / len;
        if signed_dist < inset {
            pos_ok = false;
        }
        if signed_dist > -inset {
            neg_ok = false;
        }
        if !pos_ok && !neg_ok {
            return false;
        }
    }
    pos_ok || neg_ok
}

fn hole_poly_xz_from_entity(ent: &Entity) -> Vec<Vec2> {
    let pts: Vec<Vec2> = ent
        .get_world_vertices()
        .into_iter()
        .map(|v| Vec2::new(v.x, v.z))
        .collect();
    compute_convex_hull_2d_f32(&pts)
}

#[derive(Debug, Clone)]
pub struct PortalTransition {
    pub src_subspace: u8,
    pub dst_subspace: u8,
    pub transform: Mat4,
}

pub struct PlayerPhysics {
    pub gravity: f32,
    pub jump_force: f32,
    pub stand_height: f32,
    pub crouch_height: f32,
    pub player_height: f32,
    pub player_radius: f32,
    pub vertical_velocity: f32,
    pub horizontal_velocity: Vec3,
    pub is_grounded: bool,
    pub is_swimming: bool,
    pub height_delta_y: f32,
    pub walk_speed: f32,
    pub sprint_speed: f32,
    pub crouch_speed: f32,
    pub last_stable_pos: Vec3,
}

impl PlayerPhysics {
    pub fn new() -> Self {
        Self {
            gravity: 20.0,
            jump_force: 7.0,
            stand_height: 1.8,
            crouch_height: 1.2,
            player_height: 1.8,
            player_radius: 0.3,
            vertical_velocity: 0.0,
            horizontal_velocity: Vec3::ZERO,
            is_grounded: false,
            is_swimming: false,
            height_delta_y: 0.0,
            walk_speed: 5.0,
            sprint_speed: 10.0,
            crouch_speed: 3.0,
            last_stable_pos: Vec3::new(0.0, 1.8, 0.0),
        }
    }

    pub fn get_surface_height_in_subspace(&self, x: f32, z: f32, scene: &Scene, subspace: u8) -> f32 {
        let mut max_solid_h = f32::NEG_INFINITY;
        let mut max_fluid_h = f32::NEG_INFINITY;
        let mut is_hole_here = false;

        for ent in &scene.entities {
            if ent.subspace != subspace {
                continue;
            }
            let is_portal_hole = is_ground_level_portal(ent) && ent.portal_target_uid.is_some();
            if ent.is_hole || is_portal_hole {
                if ent.is_hole && ent.density < 0.7 {
                    continue;
                }
                let margin = if is_portal_hole { 0.02 } else { 0.05 };
                let inside = if ent.is_poly() {
                    let poly_xz = hole_poly_xz_from_entity(ent);
                    point_in_convex_polygon_2d_inset(Vec2::new(x, z), &poly_xz, margin)
                } else {
                    let half = ent.scale * 0.5;
                    if ent.is_identity_rot() {
                        x > ent.pos.x - half.x + margin
                            && x < ent.pos.x + half.x - margin
                            && z > ent.pos.z - half.z + margin
                            && z < ent.pos.z + half.z - margin
                    } else {
                        let up_n = ent.rot_quat() * Vec3::Y;
                        let proj_y = if up_n.y.abs() > 0.1 {
                            ent.pos.y
                                - (up_n.x * (x - ent.pos.x) + up_n.z * (z - ent.pos.z)) / up_n.y
                        } else {
                            ent.pos.y
                        };
                        let lp = ent.world_to_local_point(Vec3::new(x, proj_y, z));
                        lp.x.abs() < (half.x - margin) && lp.z.abs() < (half.z - margin)
                    }
                };
                if inside {
                    is_hole_here = true;
                    break;
                }
            }
        }

        if !is_hole_here {
            max_solid_h = 0.0;
        }

        for ent in &scene.entities {
            if ent.subspace != subspace || ent.is_hole || ent.is_portal || ent.is_animating {
                continue;
            }
            if ent.density < 0.5 {
                continue;
            }
            let top_opt = if ent.is_identity_rot() && !ent.is_poly() {
                let half = ent.scale * 0.5;
                if x >= ent.pos.x - half.x
                    && x <= ent.pos.x + half.x
                    && z >= ent.pos.z - half.z
                    && z <= ent.pos.z + half.z
                {
                    Some(ent.pos.y + half.y)
                } else {
                    None
                }
            } else {
                let (wmin, wmax) = ent.get_aabb();
                if x >= wmin.x && x <= wmax.x && z >= wmin.z && z <= wmax.z {
                    let down_ray = Ray::new(Vec3::new(x, wmax.y + 0.1, z), Vec3::NEG_Y);
                    ent.raycast_shape(&down_ray, Vec3::ZERO)
                        .map(|(_, hit_pt, _, _)| hit_pt.y)
                } else {
                    None
                }
            };
            if let Some(top) = top_opt {
                if ent.density >= 0.99 {
                    if top > max_solid_h {
                        max_solid_h = top;
                    }
                } else if top > max_fluid_h {
                    max_fluid_h = top;
                }
            }
        }

        if max_solid_h > f32::NEG_INFINITY {
            max_solid_h
        } else {
            max_fluid_h
        }
    }

    #[inline]
    fn player_aabb(&self, cam_pos: Vec3) -> (Vec3, Vec3) {
        let r = self.player_radius;
        let min_p = Vec3::new(cam_pos.x - r, cam_pos.y - self.player_height, cam_pos.z - r);
        let max_p = Vec3::new(cam_pos.x + r, cam_pos.y, cam_pos.z + r);
        (min_p, max_p)
    }

    #[inline]
    fn point_inside_hole_shape(pt: Vec2, shape: &HoleShape, inset: f32) -> bool {
        match shape {
            HoleShape::Obb(obb) => {
                let lp = obb.rot.inverse() * Vec3::new(pt.x - obb.center.x, 0.0, pt.y - obb.center.z);
                lp.x.abs() < (obb.half.x - inset) && lp.z.abs() < (obb.half.z - inset)
            }
            HoleShape::Poly2D(poly) => point_in_convex_polygon_2d_inset(pt, poly, inset),
        }
    }

    #[inline]
    fn is_support_disk_in_hole_union(
        x: f32,
        z: f32,
        support_r: f32,
        holes: &[(HoleShape, f32)],
        portal_only: bool,
    ) -> bool {
        if holes.is_empty() {
            return false;
        }
        let center = Vec2::new(x, z);
        let point_in_union = |pt: Vec2| -> bool {
            for (shape, margin) in holes {
                if portal_only && *margin >= 0.05 {
                    continue;
                }
                if Self::point_inside_hole_shape(pt, shape, 0.0) {
                    return true;
                }
            }
            false
        };
        if !point_in_union(center) {
            return false;
        }
        if support_r <= 1e-4 {
            return true;
        }
        const DIRS: [(f32, f32); 8] = [
            (1.0, 0.0),
            (0.70710677, 0.70710677),
            (0.0, 1.0),
            (-0.70710677, 0.70710677),
            (-1.0, 0.0),
            (-0.70710677, -0.70710677),
            (0.0, -1.0),
            (0.70710677, -0.70710677),
        ];
        for &(dx, dz) in &DIRS {
            let sp = Vec2::new(x + dx * support_r, z + dz * support_r);
            if !point_in_union(sp) {
                return false;
            }
        }
        true
    }

    #[inline]
    fn is_body_supported_in_holes(&self, x: f32, z: f32, holes: &[(HoleShape, f32)]) -> bool {
        let hole_r = (self.player_radius * 0.40).clamp(0.05, 0.14);
        if Self::is_support_disk_in_hole_union(x, z, hole_r, holes, false) {
            return true;
        }
        Self::is_support_disk_in_hole_union(x, z, 0.02, holes, true)
    }

    #[inline]
    fn is_point_in_portal_holes(x: f32, z: f32, holes: &[(HoleShape, f32)]) -> bool {
        Self::is_support_disk_in_hole_union(x, z, 0.02, holes, true)
    }

    #[inline]
    fn can_fit_aabb(
        &self,
        cam_pos: Vec3,
        solids: &[(Vec3, Vec3)],
        solids_obb: &[ShapeCollider],
    ) -> bool {
        let (p_min, p_max) = self.player_aabb(cam_pos);
        let eps = 0.0005;
        for (b_min, b_max) in solids {
            if p_max.x > b_min.x + eps
                && p_min.x < b_max.x - eps
                && p_max.y > b_min.y + eps
                && p_min.y < b_max.y - eps
                && p_max.z > b_min.z + eps
                && p_min.z < b_max.z - eps
            {
                return false;
            }
        }
        if !solids_obb.is_empty() {
            let p_c = (p_min + p_max) * 0.5;
            let p_h = ((p_max - p_min) * 0.5 - Vec3::splat(eps)).max(Vec3::splat(0.001));
            for obb in solids_obb {
                if obb.sat_mtv_against_aabb(p_c, p_h).is_some() {
                    return false;
                }
            }
        }
        true
    }

    fn can_stand_up_boxes(
        &self,
        cam_pos: Vec3,
        solids: &[(Vec3, Vec3)],
        solids_obb: &[ShapeCollider],
    ) -> bool {
        let feet_y = cam_pos.y - self.player_height;
        let check_min_y = cam_pos.y;
        let check_max_y = feet_y + self.stand_height + 0.02;
        if check_max_y <= check_min_y {
            return true;
        }
        let r = self.player_radius * 0.9;
        let min_px = cam_pos.x - r;
        let max_px = cam_pos.x + r;
        let min_pz = cam_pos.z - r;
        let max_pz = cam_pos.z + r;

        for (min_e, max_e) in solids {
            if max_px > min_e.x
                && min_px < max_e.x
                && max_pz > min_e.z
                && min_pz < max_e.z
                && check_max_y > min_e.y
                && check_min_y < max_e.y
            {
                return false;
            }
        }
        if !solids_obb.is_empty() {
            let c = Vec3::new(cam_pos.x, (check_min_y + check_max_y) * 0.5, cam_pos.z);
            let h = Vec3::new(r, (check_max_y - check_min_y) * 0.5, r);
            for obb in solids_obb {
                if obb.sat_mtv_against_aabb(c, h).is_some() {
                    return false;
                }
            }
        }
        true
    }

    #[inline]
    fn swept_aabb(
        p_min: Vec3,
        p_max: Vec3,
        delta: Vec3,
        b_min: Vec3,
        b_max: Vec3,
    ) -> Option<(f32, Vec3)> {
        let half = (p_max - p_min) * 0.5;
        let c = (p_min + p_max) * 0.5;
        let e_min = b_min - half;
        let e_max = b_max + half;

        let mut t_enter = f32::NEG_INFINITY;
        let mut t_exit = 1.0f32;
        let mut hit_normal = Vec3::ZERO;

        for i in 0..3 {
            let d = delta[i];
            if d.abs() < 1e-8 {
                if c[i] <= e_min[i] || c[i] >= e_max[i] {
                    return None;
                }
            } else {
                let inv_d = 1.0 / d;
                let mut t1 = (e_min[i] - c[i]) * inv_d;
                let mut t2 = (e_max[i] - c[i]) * inv_d;
                let n_axis = if t1 > t2 {
                    std::mem::swap(&mut t1, &mut t2);
                    1.0f32
                } else {
                    -1.0f32
                };

                if t1 > t_enter {
                    t_enter = t1;
                    hit_normal = Vec3::ZERO;
                    hit_normal[i] = n_axis;
                }
                if t2 < t_exit {
                    t_exit = t2;
                }
                if t_enter > t_exit {
                    return None;
                }
            }
        }

        if t_exit <= 0.0 {
            return None;
        }

        if t_enter >= 0.0 {
            if t_enter <= 1.0 && hit_normal.length_squared() > 0.5 {
                return Some((t_enter, hit_normal));
            }
            return None;
        }

        let mut best_pen = f32::INFINITY;
        let mut best_norm = Vec3::ZERO;
        for i in 0..3 {
            let d_min = c[i] - e_min[i];
            let d_max = e_max[i] - c[i];
            if d_min <= 0.0 || d_max <= 0.0 {
                return None;
            }
            if d_min < best_pen {
                best_pen = d_min;
                best_norm = Vec3::ZERO;
                best_norm[i] = -1.0;
            }
            if d_max < best_pen {
                best_pen = d_max;
                best_norm = Vec3::ZERO;
                best_norm[i] = 1.0;
            }
        }

        if delta.dot(best_norm) < -1e-7 {
            Some((0.0, best_norm))
        } else {
            None
        }
    }

    fn resolve_overlaps_boxes(
        &mut self,
        camera: &mut FpsCamera,
        solids: &[(Vec3, Vec3)],
        solids_obb: &[ShapeCollider],
    ) {
        const SKIN: f32 = 0.001;
        for _pass in 0..4 {
            let mut moved = false;
            for (b_min, b_max) in solids {
                let (p_min, p_max) = self.player_aabb(camera.pos);
                let dx1 = p_max.x - b_min.x;
                let dx2 = b_max.x - p_min.x;
                let dy1 = p_max.y - b_min.y;
                let dy2 = b_max.y - p_min.y;
                let dz1 = p_max.z - b_min.z;
                let dz2 = b_max.z - p_min.z;

                if dx1 > 1e-4 && dx2 > 1e-4 && dy1 > 1e-4 && dy2 > 1e-4 && dz1 > 1e-4 && dz2 > 1e-4 {
                    let min_x = dx1.min(dx2);
                    let min_y = dy1.min(dy2);
                    let min_z = dz1.min(dz2);
                    let min_all = min_x.min(min_y).min(min_z);

                    if (min_all - dy2).abs() < 1e-6 {
                        camera.pos.y = b_max.y + self.player_height + SKIN;
                        if self.vertical_velocity < 0.0 {
                            self.vertical_velocity = 0.0;
                        }
                        self.is_grounded = true;
                    } else if (min_all - dy1).abs() < 1e-6 {
                        camera.pos.y = b_min.y - SKIN;
                        if self.vertical_velocity > 0.0 {
                            self.vertical_velocity = 0.0;
                        }
                    } else if (min_all - dx1).abs() < 1e-6 {
                        camera.pos.x = b_min.x - self.player_radius - SKIN;
                    } else if (min_all - dx2).abs() < 1e-6 {
                        camera.pos.x = b_max.x + self.player_radius + SKIN;
                    } else if (min_all - dz1).abs() < 1e-6 {
                        camera.pos.z = b_min.z - self.player_radius - SKIN;
                    } else {
                        camera.pos.z = b_max.z + self.player_radius + SKIN;
                    }
                    moved = true;
                }
            }
            for obb in solids_obb {
                let (p_min, p_max) = self.player_aabb(camera.pos);
                let p_c = (p_min + p_max) * 0.5;
                let p_h = (p_max - p_min) * 0.5;
                if let Some((mtv_dir, pen)) = obb.sat_mtv_against_aabb(p_c, p_h) {
                    if pen > 1e-4 {
                        if mtv_dir.y > 0.52 {
                            // Пологая наклонная поверхность: поднимаем строго вверх (без отталкивания назад на рампе)
                            let up_push = (pen / mtv_dir.y).min(0.65) + SKIN;
                            let cand = Vec3::new(camera.pos.x, camera.pos.y + up_push, camera.pos.z);
                            if self.can_fit_aabb(cand, solids, solids_obb) {
                                camera.pos.y = cand.y;
                            } else {
                                camera.pos += mtv_dir * (pen + SKIN);
                            }
                            if self.vertical_velocity < 0.0 {
                                self.vertical_velocity = 0.0;
                            }
                            self.is_grounded = true;
                        } else if mtv_dir.y < -0.52 {
                            camera.pos += mtv_dir * (pen + SKIN);
                            if self.vertical_velocity > 0.0 {
                                self.vertical_velocity = 0.0;
                            }
                        } else {
                            let feet_y = camera.pos.y - self.player_height;
                            let (_, obb_max) = obb.world_aabb();
                            let rel_h = obb_max.y - feet_y;
                            if rel_h > 0.0 && rel_h <= 0.6 && mtv_dir.y >= -0.05 {
                                let elevated = Vec3::new(
                                    camera.pos.x,
                                    obb_max.y + SKIN + self.player_height,
                                    camera.pos.z,
                                );
                                if self.can_fit_aabb(elevated, solids, solids_obb) {
                                    camera.pos.y = elevated.y;
                                    if self.vertical_velocity < 0.0 {
                                        self.vertical_velocity = 0.0;
                                    }
                                    self.is_grounded = true;
                                    moved = true;
                                    continue;
                                }
                            }
                            camera.pos += mtv_dir * (pen + SKIN);
                        }
                        moved = true;
                    }
                }
            }
            if !moved {
                break;
            }
        }
    }

    fn move_vertical_swept(
        &mut self,
        camera: &mut FpsCamera,
        dy: f32,
        in_hole: bool,
        solids: &[(Vec3, Vec3)],
        solids_obb: &[ShapeCollider],
    ) {
        const SKIN: f32 = 0.001;
        let prev_feet_y = camera.pos.y - self.player_height;

        if dy.abs() <= 1e-7 {
            if !in_hole && prev_feet_y >= -0.05 && prev_feet_y <= 0.002 {
                camera.pos.y = self.player_height;
                self.vertical_velocity = self.vertical_velocity.max(0.0);
                self.is_grounded = true;
            }
            return;
        }

        if solids_obb.is_empty() {
            let (p_min, p_max) = self.player_aabb(camera.pos);
            let delta = Vec3::new(0.0, dy, 0.0);
            let mut best_t = 1.0f32;
            let mut best_norm = Vec3::ZERO;
            let mut hit_solid = false;

            for (b_min, b_max) in solids {
                if let Some((t, norm)) = Self::swept_aabb(p_min, p_max, delta, *b_min, *b_max) {
                    if t < best_t {
                        best_t = t;
                        best_norm = norm;
                        hit_solid = true;
                    }
                }
            }

            if !in_hole && dy < 0.0 && prev_feet_y >= -0.10 {
                let next_feet_y = prev_feet_y + dy;
                if next_feet_y <= 0.0 {
                    let t_floor = (-prev_feet_y / dy).clamp(0.0, 1.0);
                    if !hit_solid || t_floor <= best_t {
                        camera.pos.y = self.player_height;
                        self.vertical_velocity = 0.0;
                        self.is_grounded = true;
                        return;
                    }
                }
            }

            if hit_solid {
                let skin_t = (SKIN / dy.abs()).min(best_t);
                let move_t = (best_t - skin_t).max(0.0);
                camera.pos.y += dy * move_t;
                if best_norm.y > 0.5 {
                    self.vertical_velocity = 0.0;
                    self.is_grounded = true;
                } else if best_norm.y < -0.5 {
                    self.vertical_velocity = 0.0;
                }
            } else {
                camera.pos.y += dy;
            }

            if !in_hole && prev_feet_y >= -0.10 && (camera.pos.y - self.player_height) < 0.0 {
                camera.pos.y = self.player_height;
                self.vertical_velocity = 0.0;
                self.is_grounded = true;
            }
            return;
        }

        // При наличии повёрнутых OBB шагаем вертикально порциями <= 0.08м без туннелирования
        let sub_cnt = ((dy.abs() / 0.08).ceil() as usize).clamp(1, 32);
        let sub_dy = dy / sub_cnt as f32;
        for _ in 0..sub_cnt {
            let step_prev_feet = camera.pos.y - self.player_height;
            let (p_min, p_max) = self.player_aabb(camera.pos);
            let delta = Vec3::new(0.0, sub_dy, 0.0);
            let mut best_t = 1.0f32;
            let mut best_norm = Vec3::ZERO;
            let mut hit_solid = false;
            for (b_min, b_max) in solids {
                if let Some((t, norm)) = Self::swept_aabb(p_min, p_max, delta, *b_min, *b_max) {
                    if t < best_t {
                        best_t = t;
                        best_norm = norm;
                        hit_solid = true;
                    }
                }
            }
            if !in_hole && sub_dy < 0.0 && step_prev_feet >= -0.10 && step_prev_feet + sub_dy <= 0.0 {
                let t_floor = (-step_prev_feet / sub_dy).clamp(0.0, 1.0);
                if !hit_solid || t_floor <= best_t {
                    camera.pos.y = self.player_height;
                    self.vertical_velocity = 0.0;
                    self.is_grounded = true;
                    self.resolve_overlaps_boxes(camera, solids, solids_obb);
                    return;
                }
            }
            if hit_solid {
                let skin_t = (SKIN / sub_dy.abs()).min(best_t);
                let move_t = (best_t - skin_t).max(0.0);
                camera.pos.y += sub_dy * move_t;
                if best_norm.y > 0.5 {
                    self.vertical_velocity = 0.0;
                    self.is_grounded = true;
                } else if best_norm.y < -0.5 {
                    self.vertical_velocity = 0.0;
                }
                self.resolve_overlaps_boxes(camera, solids, solids_obb);
                return;
            }
            camera.pos.y += sub_dy;
            let before_y = camera.pos.y;
            let prev_ground = self.is_grounded;
            self.resolve_overlaps_boxes(camera, solids, solids_obb);
            if (camera.pos.y - before_y).abs() > 1e-4 && (self.is_grounded != prev_ground || self.vertical_velocity == 0.0) {
                break;
            }
        }

        if !in_hole && prev_feet_y >= -0.10 && (camera.pos.y - self.player_height) < 0.0 {
            camera.pos.y = self.player_height;
            self.vertical_velocity = 0.0;
            self.is_grounded = true;
        }
    }

    fn try_step_up_move(
        &self,
        camera: &mut FpsCamera,
        target_top_y: f32,
        step_delta: Vec3,
        solids: &[(Vec3, Vec3)],
        solids_obb: &[ShapeCollider],
    ) -> bool {
        const SKIN: f32 = 0.001;
        let new_cam_y = target_top_y + SKIN + self.player_height;
        let elevated_pos = Vec3::new(camera.pos.x, new_cam_y, camera.pos.z);
        if !self.can_fit_aabb(elevated_pos, solids, solids_obb) {
            return false;
        }

        let (ep_min, ep_max) = self.player_aabb(elevated_pos);
        let mut best_t = 1.0f32;
        for (b_min, b_max) in solids {
            if let Some((t, _)) = Self::swept_aabb(ep_min, ep_max, step_delta, *b_min, *b_max) {
                if t < best_t {
                    best_t = t;
                }
            }
        }

        let step_len = step_delta.length();
        if step_len < 1e-6 {
            camera.pos.y = new_cam_y;
            return true;
        }
        let skin_t = (SKIN / step_len).min(best_t);
        let move_t = (best_t - skin_t).max(0.0);
        if move_t * step_len > 0.0005 {
            camera.pos = elevated_pos + step_delta * move_t;
            true
        } else {
            false
        }
    }

    fn move_horizontal_swept(
        &mut self,
        camera: &mut FpsCamera,
        delta: Vec3,
        allow_step_up: bool,
        solids: &[(Vec3, Vec3)],
        solids_obb: &[ShapeCollider],
    ) {
        const SKIN: f32 = 0.001;
        const STEP_HEIGHT: f32 = 0.6;

        if delta.length_squared() < 1e-12 {
            self.resolve_overlaps_boxes(camera, solids, solids_obb);
            return;
        }

        // Если в начале шага уже есть пересечение со ступенькой, пробуем аккуратно подняться
        if allow_step_up {
            let feet_y = camera.pos.y - self.player_height;
            let (p_min, p_max) = self.player_aabb(camera.pos);
            for (b_min, b_max) in solids {
                if p_max.x > b_min.x + 1e-4
                    && p_min.x < b_max.x - 1e-4
                    && p_max.y > b_min.y + 1e-4
                    && p_min.y < b_max.y - 1e-4
                    && p_max.z > b_min.z + 1e-4
                    && p_min.z < b_max.z - 1e-4
                {
                    let rel_h = b_max.y - feet_y;
                    if rel_h > 0.0 && rel_h <= STEP_HEIGHT {
                        let elevated = Vec3::new(camera.pos.x, b_max.y + SKIN + self.player_height, camera.pos.z);
                        if self.can_fit_aabb(elevated, solids, solids_obb) {
                            camera.pos.y = elevated.y;
                            if self.vertical_velocity < 0.0 {
                                self.vertical_velocity = 0.0;
                            }
                            self.is_grounded = true;
                            break;
                        }
                    }
                }
            }
        }

        self.resolve_overlaps_boxes(camera, solids, solids_obb);

        let sub_steps = if solids_obb.is_empty() {
            1usize
        } else {
            ((delta.length() / 0.08).ceil() as usize).clamp(1, 16)
        };
        let sub_delta = delta / sub_steps as f32;

        for _ in 0..sub_steps {
            let mut rem = Vec3::new(sub_delta.x, 0.0, sub_delta.z);
            for _iter in 0..4 {
                let rem_len = rem.length();
                if rem_len < 1e-6 {
                    break;
                }

                let (p_min, p_max) = self.player_aabb(camera.pos);
                let mut best_t = 1.0f32;
                let mut best_norm = Vec3::ZERO;
                let mut hit_top_y = 0.0f32;
                let mut has_hit = false;

                for (b_min, b_max) in solids {
                    if let Some((t, norm)) = Self::swept_aabb(p_min, p_max, rem, *b_min, *b_max) {
                        if t < best_t {
                            best_t = t;
                            best_norm = norm;
                            hit_top_y = b_max.y;
                            has_hit = true;
                        }
                    }
                }

                if !has_hit {
                    camera.pos += rem;
                    break;
                }

                let skin_t = (SKIN / rem_len).min(best_t);
                let move_t = (best_t - skin_t).max(0.0);
                camera.pos += rem * move_t;
                let leftover = rem * (1.0 - move_t);

                if allow_step_up && best_norm.y.abs() < 0.5 {
                    let feet_y = camera.pos.y - self.player_height;
                    let rel_h = hit_top_y - feet_y;
                    if rel_h > 0.0 && rel_h <= STEP_HEIGHT {
                        if self.try_step_up_move(camera, hit_top_y, leftover, solids, solids_obb) {
                            if self.vertical_velocity < 0.0 {
                                self.vertical_velocity = 0.0;
                            }
                            self.is_grounded = true;
                            break;
                        }
                    }
                }

                rem = leftover - best_norm * leftover.dot(best_norm);
                rem.y = 0.0;
            }
            if !solids_obb.is_empty() {
                self.resolve_overlaps_boxes(camera, solids, solids_obb);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_subspace_broadphase(
        &self,
        cam_pos: Vec3,
        frame_dt: f32,
        subspace: u8,
        scene: &Scene,
        solids: &mut Vec<(Vec3, Vec3)>,
        solids_obb: &mut Vec<ShapeCollider>,
        holes: &mut Vec<(HoleShape, f32)>,
        fluids: &mut Vec<(Vec3, Vec3, f32)>,
        fluids_obb: &mut Vec<(ShapeCollider, f32)>,
        lowest_entity_y: &mut f32,
    ) {
        solids.clear();
        solids_obb.clear();
        holes.clear();
        fluids.clear();
        fluids_obb.clear();
        *lowest_entity_y = 0.0;

        let feet_y = cam_pos.y - self.player_height;
        let center_y = cam_pos.y - self.player_height * 0.5;
        let mut candidates = scene.spatial_grid.get_nearby_entities_in_subspace(
            subspace,
            Vec3::new(cam_pos.x, center_y, cam_pos.z),
            1,
        );
        let est_vert_disp = self.vertical_velocity.abs() * frame_dt + self.gravity * frame_dt * frame_dt;
        if est_vert_disp > 6.0 {
            let pred_y = center_y + self.vertical_velocity * frame_dt - 0.5 * self.gravity * frame_dt * frame_dt;
            let extra = scene.spatial_grid.get_nearby_entities_in_subspace(
                subspace,
                Vec3::new(cam_pos.x, pred_y, cam_pos.z),
                1,
            );
            for idx in extra {
                if !candidates.contains(&idx) {
                    candidates.push(idx);
                }
            }
        }

        for &idx in &candidates {
            if idx >= scene.entities.len() {
                continue;
            }
            let ent = &scene.entities[idx];
            if ent.subspace != subspace {
                continue;
            }
            let (min_p, max_p) = ent.get_aabb();
            if ent.is_portal {
                let active_from_top = ent.portal_bidirectional || ent.portal_normal_vec3().y > 0.0;
                if is_ground_level_portal(ent) && ent.portal_target_uid.is_some() && active_from_top {
                    let p_shape = if ent.is_poly() {
                        HoleShape::Poly2D(hole_poly_xz_from_entity(ent))
                    } else {
                        HoleShape::Obb(ent.get_obb())
                    };
                    let player_inside_portal = Self::point_inside_hole_shape(
                        Vec2::new(cam_pos.x, cam_pos.z),
                        &p_shape,
                        -0.05,
                    );
                    holes.push((p_shape.clone(), 0.02));
                    // Когда ноги игрока провалились в горизонтальный портал в земле, удерживаем тело в границах шахты портала,
                    // чтобы оно не пролетело под землёй за край портала до пересечения глазами плоскости y=0
                    let top_y = max_p.y;
                    if feet_y < top_y - 0.02 && cam_pos.y > min_p.y - 0.25 && player_inside_portal {
                        let shaft_bot = min_p.y - self.player_height - 0.6;
                        let shaft_top = top_y - 0.02;
                        let shaft_h = (shaft_top - shaft_bot).max(0.1);
                        let shaft_cy = (shaft_bot + shaft_top) * 0.5;
                        match &p_shape {
                            HoleShape::Obb(obb) if ent.is_identity_rot() => {
                                let cx = obb.center.x;
                                let cz = obb.center.z;
                                let hx = obb.half.x.max(self.player_radius + 0.02);
                                let hz = obb.half.z.max(self.player_radius + 0.02);
                                let x0 = cx - hx;
                                let x1 = cx + hx;
                                let z0 = cz - hz;
                                let z1 = cz + hz;
                                solids.push((Vec3::new(x0 - 1.0, shaft_bot, z0 - 1.0), Vec3::new(x0, shaft_top, z1 + 1.0)));
                                solids.push((Vec3::new(x1, shaft_bot, z0 - 1.0), Vec3::new(x1 + 1.0, shaft_top, z1 + 1.0)));
                                solids.push((Vec3::new(x0 - 1.0, shaft_bot, z0 - 1.0), Vec3::new(x1 + 1.0, shaft_top, z0)));
                                solids.push((Vec3::new(x0 - 1.0, shaft_bot, z1), Vec3::new(x1 + 1.0, shaft_top, z1 + 1.0)));
                            }
                            HoleShape::Obb(obb) => {
                                let hx = obb.half.x.max(self.player_radius + 0.02);
                                let hz = obb.half.z.max(self.player_radius + 0.02);
                                let q = ent.rot_quat();
                                let slabs = [
                                    (Vec3::new(-(hx + 0.5), 0.0, 0.0), Vec3::new(1.0, shaft_h, hz * 2.0 + 2.0)),
                                    (Vec3::new(hx + 0.5, 0.0, 0.0), Vec3::new(1.0, shaft_h, hz * 2.0 + 2.0)),
                                    (Vec3::new(0.0, 0.0, -(hz + 0.5)), Vec3::new(hx * 2.0 + 2.0, shaft_h, 1.0)),
                                    (Vec3::new(0.0, 0.0, hz + 0.5), Vec3::new(hx * 2.0 + 2.0, shaft_h, 1.0)),
                                ];
                                for (lo, sc) in slabs {
                                    let wc = Vec3::new(obb.center.x, shaft_cy, obb.center.z) + q * lo;
                                    solids_obb.push(ShapeCollider::Box(Obb::from_pos_scale_rot(wc, sc, q)));
                                }
                            }
                            HoleShape::Poly2D(poly) if poly.len() >= 3 => {
                                let centroid: Vec2 =
                                    poly.iter().copied().sum::<Vec2>() / (poly.len() as f32);
                                for i in 0..poly.len() {
                                    let a = poly[i];
                                    let b = poly[(i + 1) % poly.len()];
                                    let edge = b - a;
                                    let edge_len = edge.length();
                                    if edge_len < 1e-4 {
                                        continue;
                                    }
                                    let edge_dir = Vec3::new(edge.x / edge_len, 0.0, edge.y / edge_len);
                                    let mut out_n = Vec3::new(-edge_dir.z, 0.0, edge_dir.x);
                                    let mid = (a + b) * 0.5;
                                    if out_n.x * (mid.x - centroid.x) + out_n.z * (mid.y - centroid.y) < 0.0 {
                                        out_n = -out_n;
                                    }
                                    let q = glam::Quat::from_rotation_y((-out_n.z).atan2(out_n.x));
                                    let slab_center = Vec3::new(mid.x, shaft_cy, mid.y) + out_n * 0.5;
                                    let slab_scale = Vec3::new(1.0, shaft_h, edge_len + 0.5);
                                    solids_obb.push(ShapeCollider::Box(Obb::from_pos_scale_rot(
                                        slab_center,
                                        slab_scale,
                                        q,
                                    )));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                continue;
            }
            if min_p.y < *lowest_entity_y {
                *lowest_entity_y = min_p.y;
            }

            if ent.is_hole {
                if ent.is_poly() {
                    holes.push((HoleShape::Poly2D(hole_poly_xz_from_entity(ent)), 0.1));
                } else {
                    holes.push((HoleShape::Obb(ent.get_obb()), 0.1));
                }
            } else if ent.density >= 0.99 {
                if is_blocked_only_behind_portal(cam_pos, feet_y, min_p, max_p, subspace, &scene.entities) {
                    continue;
                }
                if ent.is_poly() {
                    solids_obb.push(ShapeCollider::from_poly_entity(ent));
                } else if ent.is_identity_rot() {
                    solids.push((min_p, max_p));
                } else {
                    solids_obb.push(ShapeCollider::Box(ent.get_obb()));
                }
            } else if !ent.is_animating && ent.density > 0.0 {
                if ent.is_poly() {
                    fluids_obb.push((ShapeCollider::from_poly_entity(ent), ent.density));
                } else if ent.is_identity_rot() {
                    fluids.push((min_p, max_p, ent.density));
                } else {
                    fluids_obb.push((ShapeCollider::Box(ent.get_obb()), ent.density));
                }
            }
        }
    }

    pub fn update_with_portals(
        &mut self,
        camera: &mut FpsCamera,
        scene: &mut Scene,
        forward: bool,
        backward: bool,
        left: bool,
        right: bool,
        jump: bool,
        crouch: bool,
        sprint: bool,
        dt: f32,
    ) -> (Option<&'static str>, Option<PortalTransition>) {
        let mut active_sub = scene.active_subspace;
        let res = self.update_internal(
            camera,
            scene,
            &mut active_sub,
            true,
            forward,
            backward,
            left,
            right,
            jump,
            crouch,
            sprint,
            dt,
        );
        scene.active_subspace = active_sub;
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn update_internal(
        &mut self,
        camera: &mut FpsCamera,
        scene: &Scene,
        active_sub: &mut u8,
        enable_portals: bool,
        forward: bool,
        backward: bool,
        left: bool,
        right: bool,
        jump: bool,
        crouch: bool,
        sprint: bool,
        dt: f32,
    ) -> (Option<&'static str>, Option<PortalTransition>) {
        self.height_delta_y = 0.0;
        let frame_dt = dt.clamp(0.0, 0.25);
        if frame_dt <= 0.0 {
            return (None, None);
        }
        camera.update_vectors();

        let start_px = camera.pos.x;
        let start_pz = camera.pos.z;

        let mut solids: Vec<(Vec3, Vec3)> = Vec::with_capacity(64);
        let mut solids_obb: Vec<ShapeCollider> = Vec::new();
        let mut holes: Vec<(HoleShape, f32)> = Vec::new();
        let mut fluids: Vec<(Vec3, Vec3, f32)> = Vec::new();
        let mut fluids_obb: Vec<(ShapeCollider, f32)> = Vec::new();
        let mut lowest_entity_y = 0.0f32;

        self.collect_subspace_broadphase(
            camera.pos,
            frame_dt,
            *active_sub,
            scene,
            &mut solids,
            &mut solids_obb,
            &mut holes,
            &mut fluids,
            &mut fluids_obb,
            &mut lowest_entity_y,
        );

        let compute_move_dir = |yaw: f32| -> (f32, f32, f32) {
            let rad = yaw.to_radians();
            let (s, c) = rad.sin_cos();
            let fwd_x = c;
            let fwd_z = s;
            let rgt_x = -s;
            let rgt_z = c;

            let mut mx = 0.0f32;
            let mut mz = 0.0f32;
            if forward { mx += fwd_x; mz += fwd_z; }
            if backward { mx -= fwd_x; mz -= fwd_z; }
            if right { mx += rgt_x; mz += rgt_z; }
            if left { mx -= rgt_x; mz -= rgt_z; }

            let len = (mx * mx + mz * mz).sqrt();
            if len > 1e-6 {
                mx /= len;
                mz /= len;
            }
            (mx, mz, len)
        };

        let (mut move_x, mut move_z, mut move_len) = compute_move_dir(camera.yaw);

        const MAX_SUBSTEP_DT: f32 = 1.0 / 120.0;
        let num_steps = ((frame_dt / MAX_SUBSTEP_DT).ceil() as usize).clamp(1, 30);
        let sub_dt = frame_dt / num_steps as f32;

        let mut want_jump = jump;
        let mut last_transition: Option<PortalTransition> = None;
        let mut blocked_return_src: Option<String> = None;

        for _step in 0..num_steps {
            let pre_step_pos = camera.pos;
            let px = camera.pos.x;
            let py = camera.pos.y;
            let pz = camera.pos.z;
            let feet_y = py - self.player_height;
            let head_y = py;
            let cur_center_y = py - self.player_height * 0.5;

            let mut current_medium_density = 0.0f32;
            let mut swim_density = 0.0f32;
            let mut max_water_top = f32::NEG_INFINITY;
            let mut touching_pool_water = false;
            let mut pool_water_density = 0.0f32;
            let mut pool_water_top = f32::NEG_INFINITY;
            let eps_xz = 0.005f32;
            for &(min_p, max_p, dens) in &fluids {
                if px > min_p.x + eps_xz
                    && px < max_p.x - eps_xz
                    && pz > min_p.z + eps_xz
                    && pz < max_p.z - eps_xz
                {
                    let ov_h = (head_y.min(max_p.y) - feet_y.max(min_p.y)).max(0.0);
                    let center_inside = cur_center_y > min_p.y + 0.05 && cur_center_y < max_p.y - 0.05;
                    if ov_h > 0.01 {
                        if (center_inside || ov_h >= 0.45) && dens > current_medium_density {
                            current_medium_density = dens;
                        }
                        if dens >= 0.25 && dens < 0.99 {
                            if (max_p.y - min_p.y) >= 0.45 {
                                touching_pool_water = true;
                                if dens > pool_water_density {
                                    pool_water_density = dens;
                                }
                                if max_p.y > pool_water_top {
                                    pool_water_top = max_p.y;
                                }
                            }
                            if center_inside || ov_h >= 0.45 {
                                if dens > swim_density {
                                    swim_density = dens;
                                }
                                if max_p.y > max_water_top {
                                    max_water_top = max_p.y;
                                }
                            }
                        }
                    }
                }
            }
            for (obb, dens_ref) in &fluids_obb {
                let dens = *dens_ref;
                let p_c = Vec3::new(px, cur_center_y, pz);
                let p_h = Vec3::new(self.player_radius * 0.8, self.player_height * 0.5, self.player_radius * 0.8);
                if obb.sat_mtv_against_aabb(p_c, p_h).is_some() {
                    let center_in = obb.contains_point(p_c);
                    if dens > current_medium_density {
                        current_medium_density = dens;
                    }
                    if dens >= 0.25 && dens < 0.99 {
                        let (_, wmax) = obb.world_aabb();
                        if center_in {
                            if dens > swim_density {
                                swim_density = dens;
                            }
                            if wmax.y > max_water_top {
                                max_water_top = wmax.y;
                            }
                        }
                    }
                }
            }

            let in_hole = self.is_body_supported_in_holes(px, pz, &holes);
            let in_portal_hole = Self::is_point_in_portal_holes(px, pz, &holes);
            let mut can_swim = swim_density >= 0.25;
            self.is_swimming = can_swim;

            let was_grounded = self.is_grounded;
            let want_stand = !crouch && self.can_stand_up_boxes(camera.pos, &solids, &solids_obb);
            let target_h = if want_stand { self.stand_height } else { self.crouch_height };
            let old_h = self.player_height;
            let diff_h = target_h - old_h;
            self.player_height += diff_h * (10.0 * sub_dt).min(1.0);
            let actual_dh = self.player_height - old_h;
            if was_grounded && !can_swim && actual_dh.abs() > 1e-6 {
                // На земле голова опускается/поднимается вместе с ростом, а ступни остаются на полу
                camera.pos.y += actual_dh;
                self.height_delta_y += actual_dh;
            }

            let base_speed = if crouch {
                self.crouch_speed
            } else if sprint {
                self.sprint_speed
            } else {
                self.walk_speed
            };

            let mut ledge_top_opt: Option<f32> = None;
            if (can_swim || touching_pool_water) && jump && move_len > 0.01 {
                let ref_water_top = if can_swim { max_water_top } else { pool_water_top };
                let r = self.player_radius;
                let reach = 0.35f32;
                let probe_min_x = px - r + move_x.min(0.0) * reach;
                let probe_max_x = px + r + move_x.max(0.0) * reach;
                let probe_min_z = pz - r + move_z.min(0.0) * reach;
                let probe_max_z = pz + r + move_z.max(0.0) * reach;
                let max_climbable_top = ref_water_top + 0.78;

                for &(b_min, b_max) in &solids {
                    if b_max.y > feet_y + 0.02
                        && b_max.y <= max_climbable_top
                        && probe_max_x > b_min.x - 0.02
                        && probe_min_x < b_max.x + 0.02
                        && probe_max_z > b_min.z - 0.02
                        && probe_min_z < b_max.z + 0.02
                    {
                        let cand_pos = Vec3::new(
                            px + move_x * (r + 0.12),
                            b_max.y + 0.002 + self.player_height,
                            pz + move_z * (r + 0.12),
                        );
                        if self.can_fit_aabb(cand_pos, &solids, &solids_obb) {
                            if ledge_top_opt.map_or(true, |cur| b_max.y > cur) {
                                ledge_top_opt = Some(b_max.y);
                            }
                        }
                    }
                }

                if in_hole && 0.0 > feet_y + 0.02 && 0.0 <= max_climbable_top {
                    let front_x = px + move_x * (r + 0.25);
                    let front_z = pz + move_z * (r + 0.25);
                    if !self.is_body_supported_in_holes(front_x, front_z, &holes) {
                        let cand_pos = Vec3::new(front_x, 0.002 + self.player_height, front_z);
                        if self.can_fit_aabb(cand_pos, &solids, &solids_obb) {
                            if ledge_top_opt.map_or(true, |cur| 0.0 > cur) {
                                ledge_top_opt = Some(0.0);
                            }
                        }
                    }
                }
            }

            if !can_swim && ledge_top_opt.is_some() && touching_pool_water {
                can_swim = true;
                current_medium_density = current_medium_density.max(pool_water_density);
                max_water_top = pool_water_top;
            }
            let movement_difficulty = (1.0 - current_medium_density).max(0.05);
            let speed = base_speed * movement_difficulty;

            if can_swim {
                let drag_factor = 2.0 + (current_medium_density * 15.0);
                self.vertical_velocity *= (-drag_factor * sub_dt).exp();

                let buoyancy_factor = 1.0 - current_medium_density;
                let effective_gravity = self.gravity * buoyancy_factor * movement_difficulty;
                self.vertical_velocity -= effective_gravity * sub_dt;

                let base_swim_power = 68.0;
                let final_swim_force = base_swim_power * movement_difficulty;
                if jump {
                    if let Some(ledge_y) = ledge_top_opt {
                        let need_climb = ledge_y + 0.08 - feet_y;
                        if need_climb > 0.0 {
                            let target_v = (need_climb * 9.0).clamp(4.0, 6.2);
                            if self.vertical_velocity < target_v {
                                self.vertical_velocity = (self.vertical_velocity + 42.0 * sub_dt).min(target_v);
                            }
                        }
                    } else {
                        let surface_cam_y = max_water_top + 0.18;
                        if py < surface_cam_y {
                            if was_grounded && self.vertical_velocity < 1.5 {
                                self.vertical_velocity = 2.2;
                            }
                            self.vertical_velocity += final_swim_force * sub_dt;
                        } else {
                            self.vertical_velocity = self.vertical_velocity.min(0.25);
                        }
                    }
                }
                if crouch {
                    self.vertical_velocity -= final_swim_force * sub_dt;
                }

                self.is_grounded = false;
                self.move_vertical_swept(camera, self.vertical_velocity * sub_dt, in_hole, &solids, &solids_obb);
                self.resolve_overlaps_boxes(camera, &solids, &solids_obb);
            } else {
                self.vertical_velocity -= self.gravity * sub_dt;
                self.is_grounded = false;
                self.move_vertical_swept(camera, self.vertical_velocity * sub_dt, in_hole, &solids, &solids_obb);
                self.resolve_overlaps_boxes(camera, &solids, &solids_obb);

                if self.is_grounded && self.vertical_velocity == 0.0 {
                    let surface_h = self.get_surface_height_in_subspace(camera.pos.x, camera.pos.z, scene, *active_sub);
                    if (surface_h - (camera.pos.y - self.player_height)).abs() < 0.1 {
                        self.last_stable_pos = camera.pos;
                    }
                }

                if want_jump && self.is_grounded {
                    self.vertical_velocity = self.jump_force;
                    self.is_grounded = false;
                    want_jump = false;
                }
            }

            let allow_step = if can_swim {
                !crouch
            } else {
                (was_grounded || self.is_grounded) && !(in_portal_hole && !jump)
            };
            let damp = if self.is_grounded { 8.0 } else { 1.5 };
            self.horizontal_velocity *= (-damp * sub_dt).exp();
            if self.horizontal_velocity.length_squared() < 0.0001 {
                self.horizontal_velocity = Vec3::ZERO;
            }

            let mut horiz_delta = Vec3::new(
                (move_x * speed + self.horizontal_velocity.x) * sub_dt,
                0.0,
                (move_z * speed + self.horizontal_velocity.z) * sub_dt,
            );
            if in_hole && ledge_top_opt == Some(0.0) && (camera.pos.y - self.player_height) < -0.58 {
                let next_x = camera.pos.x + horiz_delta.x;
                let next_z = camera.pos.z + horiz_delta.z;
                if !self.is_body_supported_in_holes(next_x, next_z, &holes) {
                    horiz_delta = Vec3::ZERO;
                }
            }
            self.move_horizontal_swept(camera, horiz_delta, allow_step, &solids, &solids_obb);

            // Плавное прижатие к наклонному пандусу/рампе при спуске вниз без прыжков
            if was_grounded
                && !can_swim
                && !want_jump
                && !self.is_grounded
                && !solids_obb.is_empty()
                && horiz_delta.length_squared() > 1e-8
                && self.vertical_velocity <= 0.05
            {
                let snap_drop = (horiz_delta.length() * 1.8 + 0.03).min(0.32);
                let probe_pos = Vec3::new(camera.pos.x, camera.pos.y - snap_drop, camera.pos.z);
                let (pp_min, pp_max) = self.player_aabb(probe_pos);
                let pc = (pp_min + pp_max) * 0.5;
                let ph = (pp_max - pp_min) * 0.5;
                let mut best_up = f32::NEG_INFINITY;
                for obb in &solids_obb {
                    if let Some((mtv, pen)) = obb.sat_mtv_against_aabb(pc, ph) {
                        if mtv.y > 0.52 {
                            let lift = (pen / mtv.y).min(snap_drop + 0.02);
                            let cand_y = probe_pos.y + lift + 0.001;
                            if cand_y <= camera.pos.y + 0.005 && cand_y > best_up {
                                best_up = cand_y;
                            }
                        }
                    }
                }
                if best_up.is_finite() {
                    camera.pos.y = best_up;
                    self.vertical_velocity = 0.0;
                    self.is_grounded = true;
                }
            }

            if allow_step && (in_hole || can_swim) && !(in_portal_hole && !jump) {
                let in_hole_after = self.is_body_supported_in_holes(camera.pos.x, camera.pos.z, &holes);
                let feet_after = camera.pos.y - self.player_height;
                if !in_hole_after && feet_after < 0.0 && feet_after >= -0.60 {
                    let elevated = Vec3::new(camera.pos.x, 0.001 + self.player_height, camera.pos.z);
                    if self.can_fit_aabb(elevated, &solids, &solids_obb) {
                        camera.pos.y = self.player_height;
                        if self.vertical_velocity < 0.0 {
                            self.vertical_velocity = 0.0;
                        }
                        self.is_grounded = true;
                    }
                }
            }

            if enable_portals {
                if let Some((src_idx, dst_idx, _hit)) = check_portal_crossing(
                    pre_step_pos,
                    camera.pos,
                    *active_sub,
                    &scene.entities,
                ) {
                    let src_ent = &scene.entities[src_idx];
                    let dst_ent = &scene.entities[dst_idx];
                    if blocked_return_src.as_deref() != Some(&src_ent.uid) {
                        let step_move = camera.pos - pre_step_pos;
                        let m_xform = compute_portal_transform(src_ent, dst_ent);
                        let (new_pos, _nf, _nu, new_yaw, new_pitch) = transform_camera_through_portal(
                            src_ent,
                            dst_ent,
                            camera.pos,
                            camera.front,
                            camera.up,
                        );
                        let full_vel = Vec3::new(
                            self.horizontal_velocity.x,
                            self.vertical_velocity,
                            self.horizontal_velocity.z,
                        );
                        let new_vel = m_xform.transform_vector3(full_vel);
                        self.vertical_velocity = new_vel.y;
                        self.horizontal_velocity = Vec3::new(new_vel.x, 0.0, new_vel.z);

                        let dst_norm = dst_ent.portal_normal_vec3();
                        let out_dir = m_xform.transform_vector3(step_move).normalize_or_zero();
                        let side_out = if out_dir.length_squared() > 0.01 {
                            if out_dir.dot(dst_norm) >= 0.0 { dst_norm } else { -dst_norm }
                        } else {
                            dst_norm
                        };
                        let d_out = (new_pos - dst_ent.pos).dot(side_out);
                        camera.pos = if d_out < 0.002 {
                            new_pos + side_out * (0.002 - d_out)
                        } else {
                            new_pos
                        };
                        camera.yaw = new_yaw;
                        camera.pitch = new_pitch;
                        camera.update_vectors();

                        let prev_sub = *active_sub;
                        *active_sub = dst_ent.subspace;
                        blocked_return_src = Some(dst_ent.uid.clone());

                        (move_x, move_z, move_len) = compute_move_dir(camera.yaw);
                        self.collect_subspace_broadphase(
                            camera.pos,
                            frame_dt,
                            *active_sub,
                            scene,
                            &mut solids,
                            &mut solids_obb,
                            &mut holes,
                            &mut fluids,
                            &mut fluids_obb,
                            &mut lowest_entity_y,
                        );

                        // Если выходной портал настенный у самого пола (или наземный с выходом вверх),
                        // не даём ногам оказаться провалившимися сквозь глобальный пол нового пространства
                        if side_out.y.abs() <= 0.7 || side_out.y > 0.7 {
                            let in_dst_hole = self.is_body_supported_in_holes(camera.pos.x, camera.pos.z, &holes);
                            if !in_dst_hole {
                                let surf_y = self.get_surface_height_in_subspace(
                                    camera.pos.x,
                                    camera.pos.z,
                                    scene,
                                    *active_sub,
                                );
                                let cur_feet = camera.pos.y - self.player_height;
                                if surf_y.is_finite() && cur_feet < surf_y && surf_y <= dst_ent.pos.y + 0.25 {
                                    let cand = Vec3::new(camera.pos.x, surf_y + self.player_height + 0.002, camera.pos.z);
                                    if self.can_fit_aabb(cand, &solids, &solids_obb) {
                                        camera.pos = cand;
                                        self.vertical_velocity = self.vertical_velocity.max(0.0);
                                        self.is_grounded = true;
                                    }
                                }
                            }
                        }

                        self.last_stable_pos = camera.pos;

                        last_transition = Some(PortalTransition {
                            src_subspace: prev_sub,
                            dst_subspace: *active_sub,
                            transform: m_xform,
                        });
                    }
                }
            }
        }

        let mut notif = None;
        let limit_y = (-20.0f32).min(lowest_entity_y - 10.0);
        if camera.pos.y < limit_y {
            self.vertical_velocity = 0.0;
            self.horizontal_velocity = Vec3::ZERO;
            let mut target_x = 0.0;
            let mut target_y = 0.0;
            let mut target_z = 0.0;
            let mut found_safe_spot = false;

            let check_h = self.get_surface_height_in_subspace(
                self.last_stable_pos.x,
                self.last_stable_pos.z,
                scene,
                *active_sub,
            );
            if check_h > f32::NEG_INFINITY {
                target_x = self.last_stable_pos.x;
                target_z = self.last_stable_pos.z;
                target_y = check_h;
                found_safe_spot = true;
                notif = Some("NOTIF_SAFE_SPOT");
            }

            if !found_safe_spot {
                let mut search_radius: i32 = 1;
                while !found_safe_spot && search_radius < 50 {
                    for dx in -search_radius..=search_radius {
                        for dz in -search_radius..=search_radius {
                            if dx.abs() != search_radius && dz.abs() != search_radius {
                                continue;
                            }
                            let check_x = start_px + dx as f32;
                            let check_z = start_pz + dz as f32;
                            let h = self.get_surface_height_in_subspace(check_x, check_z, scene, *active_sub);
                            if h > f32::NEG_INFINITY {
                                target_x = check_x;
                                target_z = check_z;
                                target_y = h;
                                found_safe_spot = true;
                                break;
                            }
                        }
                        if found_safe_spot {
                            break;
                        }
                    }
                    search_radius += 1;
                }

                if found_safe_spot {
                    notif = Some("NOTIF_RESPAWN");
                } else {
                    notif = Some("NOTIF_EMERGENCY_RESPAWN");
                }
            }

            camera.pos.x = target_x;
            camera.pos.z = target_z;
            camera.pos.y = target_y + self.player_height + 0.2;
            self.last_stable_pos = camera.pos;
        }

        (notif, last_transition)
    }
}
