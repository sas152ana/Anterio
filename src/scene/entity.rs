use glam::{Mat3, Quat, Vec3};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::math::{
    canonical_quat, quat_is_axis_aligned, quat_is_identity, ray_convex_polyhedron,
    snap_bounds_to_grid_3d, snap_quat_orthogonal, Obb, Ray,
};

fn deserialize_bool_or_int<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    struct BoolOrIntVisitor;

    impl<'de> de::Visitor<'de> for BoolOrIntVisitor {
        type Value = bool;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a boolean or an integer (0 or 1)")
        }

        fn visit_bool<E>(self, v: bool) -> Result<bool, E> {
            Ok(v)
        }

        fn visit_i64<E>(self, v: i64) -> Result<bool, E> {
            Ok(v != 0)
        }

        fn visit_u64<E>(self, v: u64) -> Result<bool, E> {
            Ok(v != 0)
        }

        fn visit_f64<E>(self, v: f64) -> Result<bool, E> {
            Ok(v.abs() > 1e-5)
        }
    }

    deserializer.deserialize_any(BoolOrIntVisitor)
}

#[inline]
fn is_zero_f32(v: &f32) -> bool {
    v.abs() < 1e-5
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UvData {
    pub off: [f32; 2],
    pub scl: [f32; 2],
    pub rot: i32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub angle: f32,
    #[serde(deserialize_with = "deserialize_bool_or_int")]
    pub fliph: bool,
    #[serde(deserialize_with = "deserialize_bool_or_int")]
    pub flipv: bool,
}

impl Default for UvData {
    fn default() -> Self {
        Self {
            off: [0.0, 0.0],
            scl: [1.0, 1.0],
            rot: 0,
            angle: 0.0,
            fliph: false,
            flipv: false,
        }
    }
}

impl UvData {
    #[inline]
    pub fn total_angle_deg(&self) -> f32 {
        (self.rot as f32 * 90.0 + self.angle).rem_euclid(360.0)
    }

    pub fn set_total_angle_deg(&mut self, deg: f32) {
        let mut norm = deg.rem_euclid(360.0);
        norm = (norm * 100.0).round() / 100.0;
        if norm >= 360.0 || norm < 0.005 {
            norm = 0.0;
        }
        let q = ((norm / 90.0).round() as i32).rem_euclid(4);
        let q_deg = (q as f32) * 90.0;
        let diff = (norm - q_deg).rem_euclid(360.0);
        let signed_diff = if diff > 180.0 { diff - 360.0 } else { diff };
        if signed_diff.abs() < 1e-3 {
            self.rot = q;
            self.angle = 0.0;
        } else {
            self.rot = ((norm / 90.0).floor() as i32).rem_euclid(4);
            self.angle = ((norm - self.rot as f32 * 90.0) * 100.0).round() / 100.0;
        }
    }

    #[inline]
    pub fn rotate_by_deg(&mut self, delta_deg: f32) {
        let next = self.total_angle_deg() + delta_deg;
        self.set_total_angle_deg(next);
    }

    #[inline]
    pub fn transform_face_uv(&self, raw_uv: glam::Vec2, face_aspect: f32) -> glam::Vec2 {
        let mut p = raw_uv - glam::Vec2::splat(0.5);
        p.x -= self.off[0];
        p.y -= self.off[1];
        if self.fliph {
            p.x = -p.x;
        }
        if self.flipv {
            p.y = -p.y;
        }
        let aspect = if face_aspect.abs() > 0.0001 {
            face_aspect
        } else {
            1.0
        };
        p.x *= aspect;

        let (sin_t, cos_t) = if is_zero_f32(&self.angle) {
            match self.rot.rem_euclid(4) {
                1 => (1.0f32, 0.0f32),
                2 => (0.0f32, -1.0f32),
                3 => (-1.0f32, 0.0f32),
                _ => (0.0f32, 1.0f32),
            }
        } else {
            (self.rot as f32 * 90.0 + self.angle)
                .to_radians()
                .sin_cos()
        };

        let rx = p.x * cos_t - p.y * sin_t;
        let ry = p.x * sin_t + p.y * cos_t;

        let mut res = glam::Vec2::new(rx / aspect, ry);
        if self.scl[0].abs() > 0.0001 {
            res.x /= self.scl[0];
        }
        if self.scl[1].abs() > 0.0001 {
            res.y /= self.scl[1];
        }
        res + glam::Vec2::splat(0.5)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum DoorType {
    Swing = 0,
    Slide = 1,
}

impl Default for DoorType {
    fn default() -> Self {
        DoorType::Swing
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PolyFace {
    pub indices: Vec<u16>,
    pub normal: [f32; 3],
    pub color: [f32; 6],
    #[serde(default)]
    pub texture: Option<String>,
    #[serde(default)]
    pub uv_data: UvData,
    #[serde(default)]
    pub tiling: bool,
    #[serde(default)]
    pub reflectivity: f32,
    pub uv_origin: [f32; 3],
    pub uv_u: [f32; 3],
    pub uv_v: [f32; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PolyhedronData {
    pub verts: Vec<[f32; 3]>,
    pub faces: Vec<PolyFace>,
}

pub fn default_face_uv_axes(verts: &[Vec3], indices: &[u16], n: Vec3) -> (Vec3, Vec3, Vec3) {
    let up_ref = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::NEG_Z };
    let u_dir = up_ref.cross(n).normalize_or_zero();
    let v_dir = n.cross(u_dir).normalize_or_zero();
    let mut min_u = f32::INFINITY;
    let mut max_u = f32::NEG_INFINITY;
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    let mut sum_n = 0.0f32;
    let mut cnt = 0.0f32;
    for &idx in indices {
        if let Some(&p) = verts.get(idx as usize) {
            min_u = min_u.min(p.dot(u_dir));
            max_u = max_u.max(p.dot(u_dir));
            min_v = min_v.min(p.dot(v_dir));
            max_v = max_v.max(p.dot(v_dir));
            sum_n += p.dot(n);
            cnt += 1.0;
        }
    }
    let avg_n = if cnt > 0.0 { sum_n / cnt } else { 0.0 };
    let span_u = (max_u - min_u).max(0.01);
    let span_v = (max_v - min_v).max(0.01);
    let origin = u_dir * min_u + v_dir * min_v + n * avg_n;
    (origin, u_dir * span_u, v_dir * span_v)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub uid: String,
    pub pos: Vec3,
    pub scale: Vec3,
    pub rot: [f32; 4], // Кватернион [x, y, z, w]
    pub subspace: u8,
    pub group_id: Option<String>,
    pub group_history: Vec<String>,
    pub faces_colors: [[f32; 6]; 6], // RGBA + Emission + Gloss
    pub faces_textures: [Option<String>; 6],
    pub faces_uv_data: [UvData; 6],
    pub faces_tiling: [bool; 6],
    pub faces_reflectivity: [f32; 6],
    pub density: f32,
    pub brightness: f32,
    pub is_door: bool,
    pub door_type: DoorType,
    pub door_open: bool,
    pub hinge_edge: i32,
    pub slide_dir: [f32; 3],
    pub door_angle: f32,
    pub is_animating: bool,
    pub is_hole: bool,
    pub is_portal: bool,
    pub portal_target_subspace: u8,
    pub portal_target_uid: Option<String>,
    pub portal_normal: [f32; 3],
    pub portal_up: [f32; 3],
    pub portal_bidirectional: bool,
    pub portal_is_primary: bool,
    pub video_volume: f32,
    pub poly: Option<PolyhedronData>,
}

impl Entity {
    pub fn new(pos: Vec3, scale: Vec3) -> Self {
        let (clean_pos, clean_scale) = snap_bounds_to_grid_3d(pos, scale, 0.01);
        Self {
            uid: Uuid::new_v4().simple().to_string(),
            pos: clean_pos,
            scale: clean_scale,
            rot: [0.0, 0.0, 0.0, 1.0],
            subspace: 0,
            group_id: None,
            group_history: Vec::new(),
            faces_colors: [[1.0, 1.0, 1.0, 1.0, 0.0, 0.0]; 6],
            faces_textures: [None, None, None, None, None, None],
            faces_uv_data: [
                UvData::default(),
                UvData::default(),
                UvData::default(),
                UvData::default(),
                UvData::default(),
                UvData::default(),
            ],
            faces_tiling: [false; 6],
            faces_reflectivity: [0.0; 6],
            density: 1.0,
            brightness: 1.0,
            is_door: false,
            door_type: DoorType::Swing,
            door_open: false,
            hinge_edge: -1,
            slide_dir: [0.0, 0.0, 0.0],
            door_angle: 0.0,
            is_animating: false,
            is_hole: false,
            is_portal: false,
            portal_target_subspace: 0,
            portal_target_uid: None,
            portal_normal: [0.0, 0.0, 1.0],
            portal_up: [0.0, 1.0, 0.0],
            portal_bidirectional: false,
            portal_is_primary: true,
            video_volume: 1.0,
            poly: None,
        }
    }

    #[inline]
    pub fn is_poly(&self) -> bool {
        self.poly.is_some()
    }

    pub fn sphere_diameter(&self) -> f32 {
        if self.poly.is_some() {
            let verts = self.get_local_verts();
            let (_, r) = crate::math::min_enclosing_sphere_points(&verts);
            r * 2.0
        } else {
            self.scale.length()
        }
    }

    pub fn fits_in_sphere(&self, max_diameter: f32) -> bool {
        if self.poly.is_some() {
            let verts = self.get_local_verts();
            crate::math::points_fit_in_sphere(&verts, max_diameter)
        } else {
            crate::math::box_fits_in_sphere(self.scale, max_diameter)
        }
    }

    #[inline]
    pub fn fits_in_max_sphere(&self) -> bool {
        self.fits_in_sphere(crate::config::MAX_OBJECT_SPHERE_DIAMETER)
    }

    #[inline]
    pub fn face_count(&self) -> usize {
        self.poly.as_ref().map_or(6, |p| p.faces.len())
    }

    #[inline]
    pub fn get_face_color(&self, idx: usize) -> [f32; 6] {
        if let Some(ref p) = self.poly {
            p.faces
                .get(idx.min(p.faces.len().saturating_sub(1)))
                .map_or(self.faces_colors[0], |f| f.color)
        } else {
            self.faces_colors[idx.min(5)]
        }
    }

    #[inline]
    pub fn get_face_texture(&self, idx: usize) -> &Option<String> {
        if let Some(ref p) = self.poly {
            if let Some(f) = p.faces.get(idx.min(p.faces.len().saturating_sub(1))) {
                return &f.texture;
            }
        }
        &self.faces_textures[idx.min(5)]
    }

    #[inline]
    pub fn get_face_uv_data(&self, idx: usize) -> &UvData {
        if let Some(ref p) = self.poly {
            if let Some(f) = p.faces.get(idx.min(p.faces.len().saturating_sub(1))) {
                return &f.uv_data;
            }
        }
        &self.faces_uv_data[idx.min(5)]
    }

    #[inline]
    pub fn get_face_uv_data_mut(&mut self, idx: usize) -> Option<&mut UvData> {
        if let Some(ref mut p) = self.poly {
            let safe_idx = idx.min(p.faces.len().saturating_sub(1));
            p.faces.get_mut(safe_idx).map(|f| &mut f.uv_data)
        } else {
            Some(&mut self.faces_uv_data[idx.min(5)])
        }
    }

    #[inline]
    pub fn get_face_tiling(&self, idx: usize) -> bool {
        if let Some(ref p) = self.poly {
            p.faces
                .get(idx.min(p.faces.len().saturating_sub(1)))
                .map_or(false, |f| f.tiling)
        } else {
            self.faces_tiling[idx.min(5)]
        }
    }

    #[inline]
    pub fn get_face_reflectivity(&self, idx: usize) -> f32 {
        if let Some(ref p) = self.poly {
            p.faces
                .get(idx.min(p.faces.len().saturating_sub(1)))
                .map_or(0.0, |f| f.reflectivity)
        } else {
            self.faces_reflectivity[idx.min(5)]
        }
    }

    pub fn set_face_material(
        &mut self,
        idx: usize,
        color: [f32; 6],
        tex: Option<String>,
        uv: UvData,
        tiling: bool,
        refl: f32,
    ) {
        if let Some(ref mut p) = self.poly {
            if let Some(f) = p.faces.get_mut(idx) {
                f.color = color;
                f.texture = tex;
                f.uv_data = uv;
                f.tiling = tiling;
                f.reflectivity = refl;
            }
        } else if idx < 6 {
            self.faces_colors[idx] = color;
            self.faces_textures[idx] = tex;
            self.faces_uv_data[idx] = uv;
            self.faces_tiling[idx] = tiling;
            self.faces_reflectivity[idx] = refl;
        }
    }

    #[inline]
    pub fn has_any_transparent_face(&self) -> bool {
        if let Some(ref p) = self.poly {
            p.faces.iter().any(|f| f.color[3] < 0.99)
        } else {
            self.faces_colors.iter().any(|c| c[3] < 0.99)
        }
    }

    #[inline]
    pub fn has_any_reflective_face(&self) -> bool {
        if let Some(ref p) = self.poly {
            p.faces.iter().any(|f| f.reflectivity >= 0.30)
        } else {
            self.faces_reflectivity.iter().any(|&r| r >= 0.30)
        }
    }

    #[inline]
    pub fn portal_normal_vec3(&self) -> Vec3 {
        let n = Vec3::from_array(self.portal_normal).normalize_or_zero();
        if n.length_squared() < 0.5 { Vec3::Z } else { n }
    }

    #[inline]
    pub fn portal_up_vec3(&self) -> Vec3 {
        let n = self.portal_normal_vec3();
        let raw = Vec3::from_array(self.portal_up).normalize_or_zero();
        let mut ortho = raw - n * raw.dot(n);
        if ortho.length_squared() < 0.1 {
            let fallback = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::NEG_Z };
            ortho = fallback - n * fallback.dot(n);
        }
        ortho.normalize_or_zero()
    }

    #[inline]
    pub fn rot_quat(&self) -> Quat {
        canonical_quat(Quat::from_array(self.rot))
    }

    #[inline]
    pub fn set_rot_quat(&mut self, q: Quat) {
        self.rot = snap_quat_orthogonal(q).to_array();
    }

    #[inline]
    pub fn is_identity_rot(&self) -> bool {
        quat_is_identity(Quat::from_array(self.rot))
    }

    #[inline]
    pub fn is_axis_aligned(&self) -> bool {
        quat_is_axis_aligned(Quat::from_array(self.rot))
    }

    #[inline]
    pub fn get_obb(&self) -> Obb {
        Obb::from_pos_scale_rot(self.pos, self.scale, self.rot_quat())
    }

    #[inline]
    pub fn get_obb_corners(&self) -> [Vec3; 8] {
        self.get_obb().corners()
    }

    #[inline]
    pub fn local_to_world_point(&self, local_p: Vec3) -> Vec3 {
        self.pos + self.rot_quat() * local_p
    }

    #[inline]
    pub fn world_to_local_point(&self, world_p: Vec3) -> Vec3 {
        self.rot_quat().inverse() * (world_p - self.pos)
    }

    #[inline]
    pub fn raycast_obb(&self, ray: &Ray, extra_half: Vec3) -> Option<(f32, Vec3, Vec3, usize)> {
        self.get_obb().intersects_ray(ray, extra_half)
    }

    pub fn get_poly_local_planes(&self) -> Vec<(Vec3, f32)> {
        if let Some(ref p) = self.poly {
            let mut planes = Vec::with_capacity(p.faces.len());
            for f in &p.faces {
                let n = Vec3::from_array(f.normal).normalize_or_zero();
                let v0 = f
                    .indices
                    .first()
                    .and_then(|&vi| p.verts.get(vi as usize))
                    .map(|&arr| Vec3::from_array(arr))
                    .unwrap_or(Vec3::ZERO);
                planes.push((n, n.dot(v0)));
            }
            planes
        } else {
            let h = self.scale * 0.5;
            vec![
                (Vec3::X, h.x),
                (Vec3::NEG_X, h.x),
                (Vec3::Y, h.y),
                (Vec3::NEG_Y, h.y),
                (Vec3::Z, h.z),
                (Vec3::NEG_Z, h.z),
            ]
        }
    }

    pub fn get_local_verts(&self) -> Vec<Vec3> {
        if let Some(ref p) = self.poly {
            p.verts.iter().map(|&v| Vec3::from_array(v)).collect()
        } else {
            let h = self.scale * 0.5;
            vec![
                Vec3::new(-h.x, -h.y, -h.z),
                Vec3::new(h.x, -h.y, -h.z),
                Vec3::new(h.x, h.y, -h.z),
                Vec3::new(-h.x, h.y, -h.z),
                Vec3::new(-h.x, -h.y, h.z),
                Vec3::new(h.x, -h.y, h.z),
                Vec3::new(h.x, h.y, h.z),
                Vec3::new(-h.x, h.y, h.z),
            ]
        }
    }

    pub fn get_world_vertices(&self) -> Vec<Vec3> {
        if let Some(ref p) = self.poly {
            if self.is_identity_rot() {
                p.verts
                    .iter()
                    .map(|&v| self.pos + Vec3::from_array(v))
                    .collect()
            } else {
                let q = self.rot_quat();
                p.verts
                    .iter()
                    .map(|&v| self.pos + q * Vec3::from_array(v))
                    .collect()
            }
        } else {
            self.get_obb_corners().to_vec()
        }
    }

    pub fn get_poly_edges(&self) -> Vec<(usize, usize)> {
        if let Some(ref p) = self.poly {
            let mut edges: Vec<(usize, usize)> = Vec::new();
            for f in &p.faces {
                let n = f.indices.len();
                for i in 0..n {
                    let a = f.indices[i] as usize;
                    let b = f.indices[(i + 1) % n] as usize;
                    let pair = if a <= b { (a, b) } else { (b, a) };
                    if !edges.contains(&pair) {
                        edges.push(pair);
                    }
                }
            }
            edges.sort_unstable();
            edges
        } else {
            vec![
                (0, 1), (1, 2), (2, 3), (3, 0),
                (4, 5), (5, 6), (6, 7), (7, 4),
                (0, 4), (1, 5), (2, 6), (3, 7),
            ]
        }
    }

    pub fn get_world_edge_dirs(&self) -> Vec<Vec3> {
        if let Some(ref p) = self.poly {
            let q = self.rot_quat();
            let is_id = self.is_identity_rot();
            let edges = self.get_poly_edges();
            let mut dirs: Vec<Vec3> = Vec::with_capacity(edges.len());
            for (a, b) in edges {
                if let (Some(&va), Some(&vb)) = (p.verts.get(a), p.verts.get(b)) {
                    let ld = Vec3::from_array(vb) - Vec3::from_array(va);
                    let wd = if is_id { ld } else { q * ld };
                    let dn = wd.normalize_or_zero();
                    if dn.length_squared() > 0.5
                        && !dirs.iter().any(|&ex| ex.dot(dn).abs() > 0.9999)
                    {
                        dirs.push(dn);
                    }
                }
            }
            dirs
        } else {
            self.get_obb().axes().to_vec()
        }
    }

    pub fn get_world_face_normals(&self) -> Vec<Vec3> {
        if let Some(ref p) = self.poly {
            let q = self.rot_quat();
            let is_id = self.is_identity_rot();
            let mut norms: Vec<Vec3> = Vec::with_capacity(p.faces.len());
            for f in &p.faces {
                let ln = Vec3::from_array(f.normal);
                let wn = (if is_id { ln } else { q * ln }).normalize_or_zero();
                if wn.length_squared() > 0.5
                    && !norms.iter().any(|&ex| ex.dot(wn).abs() > 0.9999)
                {
                    norms.push(wn);
                }
            }
            norms
        } else {
            self.get_obb().axes().to_vec()
        }
    }

    pub fn to_polyhedron(&self) -> PolyhedronData {
        if let Some(ref p) = self.poly {
            return p.clone();
        }
        let h = self.scale * 0.5;
        let verts = [
            Vec3::new(-h.x, -h.y, h.z),
            Vec3::new(h.x, -h.y, h.z),
            Vec3::new(h.x, -h.y, -h.z),
            Vec3::new(-h.x, -h.y, -h.z),
            Vec3::new(-h.x, h.y, h.z),
            Vec3::new(h.x, h.y, h.z),
            Vec3::new(h.x, h.y, -h.z),
            Vec3::new(-h.x, h.y, -h.z),
        ];
        let specs: [(usize, [u16; 4], Vec3); 6] = [
            (0, [1, 2, 6, 5], Vec3::X),
            (1, [3, 0, 4, 7], Vec3::NEG_X),
            (2, [4, 5, 6, 7], Vec3::Y),
            (3, [3, 2, 1, 0], Vec3::NEG_Y),
            (4, [0, 1, 5, 4], Vec3::Z),
            (5, [2, 3, 7, 6], Vec3::NEG_Z),
        ];
        let mut faces = Vec::with_capacity(6);
        for (f_idx, idx, norm) in specs {
            let c1 = verts[idx[0] as usize];
            let c2 = verts[idx[1] as usize];
            let c4 = verts[idx[3] as usize];
            faces.push(PolyFace {
                indices: idx.to_vec(),
                normal: norm.to_array(),
                color: self.faces_colors[f_idx],
                texture: self.faces_textures[f_idx].clone(),
                uv_data: self.faces_uv_data[f_idx].clone(),
                tiling: self.faces_tiling[f_idx],
                reflectivity: self.faces_reflectivity[f_idx],
                uv_origin: c1.to_array(),
                uv_u: (c2 - c1).to_array(),
                uv_v: (c4 - c1).to_array(),
            });
        }
        PolyhedronData {
            verts: verts.iter().map(|v| v.to_array()).collect(),
            faces,
        }
    }

    pub fn try_simplify_to_obb(&mut self) {
        let Some(ref poly) = self.poly else {
            return;
        };
        if poly.verts.len() != 8 || poly.faces.len() != 6 {
            return;
        }
        let mut l_min = Vec3::splat(f32::INFINITY);
        let mut l_max = Vec3::splat(f32::NEG_INFINITY);
        for &v in &poly.verts {
            let p = Vec3::from_array(v);
            l_min = l_min.min(p);
            l_max = l_max.max(p);
        }
        let l_center = (l_min + l_max) * 0.5;
        let l_size = l_max - l_min;
        if l_size.min_element() < 0.005 || l_center.length() > 1e-3 {
            return;
        }
        let half = l_size * 0.5;
        for &v in &poly.verts {
            let p = Vec3::from_array(v);
            let ex = (p.x.abs() - half.x).abs();
            let ey = (p.y.abs() - half.y).abs();
            let ez = (p.z.abs() - half.z).abs();
            if ex > 5e-4 || ey > 5e-4 || ez > 5e-4 {
                return;
            }
        }

        let target_norms = [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ];
        let mut mapped_idx: [Option<usize>; 6] = [None; 6];
        for (fi, f) in poly.faces.iter().enumerate() {
            if f.indices.len() != 4 {
                return;
            }
            let fn_v = Vec3::from_array(f.normal).normalize_or_zero();
            let mut matched = None;
            for (ti, &tn) in target_norms.iter().enumerate() {
                if fn_v.dot(tn) > 0.999 {
                    matched = Some(ti);
                    break;
                }
            }
            let Some(ti) = matched else {
                return;
            };
            if mapped_idx[ti].is_some() {
                return;
            }
            mapped_idx[ti] = Some(fi);
        }
        if mapped_idx.iter().any(|m| m.is_none()) {
            return;
        }

        let std_verts = [
            Vec3::new(-half.x, -half.y, half.z),
            Vec3::new(half.x, -half.y, half.z),
            Vec3::new(half.x, -half.y, -half.z),
            Vec3::new(-half.x, -half.y, -half.z),
            Vec3::new(-half.x, half.y, half.z),
            Vec3::new(half.x, half.y, half.z),
            Vec3::new(half.x, half.y, -half.z),
            Vec3::new(-half.x, half.y, -half.z),
        ];
        let std_c1c2c4: [(usize, usize, usize); 6] = [
            (1, 2, 5),
            (3, 0, 7),
            (4, 5, 7),
            (3, 2, 0),
            (0, 1, 4),
            (2, 3, 6),
        ];

        let mut new_colors = [[1.0; 6]; 6];
        let mut new_textures: [Option<String>; 6] = [None, None, None, None, None, None];
        let mut new_uv = [
            UvData::default(),
            UvData::default(),
            UvData::default(),
            UvData::default(),
            UvData::default(),
            UvData::default(),
        ];
        let mut new_tiling = [false; 6];
        let mut new_refl = [0.0; 6];

        for ti in 0..6 {
            let fi = mapped_idx[ti].unwrap();
            let f = &poly.faces[fi];
            new_colors[ti] = f.color;
            new_textures[ti] = f.texture.clone();
            new_tiling[ti] = f.tiling;
            new_refl[ti] = f.reflectivity;
            let (i1, i2, i4) = std_c1c2c4[ti];
            let c1 = std_verts[i1];
            let c2 = std_verts[i2];
            let c4 = std_verts[i4];
            let std_u = c2 - c1;
            let std_v = c4 - c1;
            let fu = Vec3::from_array(f.uv_u);
            let fv = Vec3::from_array(f.uv_v);
            let fo = Vec3::from_array(f.uv_origin);

            if f.texture.is_some() {
                let same_uv = (fo - c1).length() < 1e-3
                    && (fu - std_u).length() < 1e-3
                    && (fv - std_v).length() < 1e-3;
                if !same_uv {
                    return;
                }
                new_uv[ti] = f.uv_data.clone();
            }
        }

        self.scale = l_size;
        self.faces_colors = new_colors;
        self.faces_textures = new_textures;
        self.faces_uv_data = new_uv;
        self.faces_tiling = new_tiling;
        self.faces_reflectivity = new_refl;
        self.poly = None;
    }

    #[inline]
    pub fn raycast_shape(&self, ray: &Ray, extra_half: Vec3) -> Option<(f32, Vec3, Vec3, usize)> {
        if self.poly.is_some() {
            let q = self.rot_quat();
            let inv_q = q.inverse();
            let is_id = self.is_identity_rot();
            let local_ray = Ray {
                origin: if is_id {
                    ray.origin - self.pos
                } else {
                    inv_q * (ray.origin - self.pos)
                },
                dir: if is_id {
                    ray.dir
                } else {
                    (inv_q * ray.dir).normalize_or_zero()
                },
            };
            let planes = self.get_poly_local_planes();
            let (dist, _local_hit, local_norm, face_idx) =
                ray_convex_polyhedron(&local_ray, &planes, extra_half)?;
            let hit_world = ray.origin + ray.dir * dist;
            let world_norm = if is_id {
                local_norm
            } else {
                (q * local_norm).normalize_or_zero()
            };
            Some((dist, hit_world, world_norm, face_idx))
        } else {
            self.raycast_obb(ray, extra_half)
        }
    }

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
            self.get_obb().world_aabb()
        }
    }

    /// Если объект с ненулевым кватернионом выровнялся строго параллельно мировым осям (кратным 90°),
    /// «запекает» его поворот обратно в `Quat::IDENTITY`, переставляя размеры, грани, текстуры и петлю двери,
    /// а также выравнивает границы по `0.01 м` сетке. Возвращает итоговую перестановку граней `new -> old`.
    pub fn bake_orthogonal_rot_to_identity(&mut self) -> Option<[usize; 6]> {
        if !self.is_axis_aligned() {
            return None;
        }
        if self.poly.is_some() {
            let q = self.rot_quat();
            if !self.is_identity_rot() {
                if let Some(ref mut p) = self.poly {
                    let mut l_min = Vec3::splat(f32::INFINITY);
                    let mut l_max = Vec3::splat(f32::NEG_INFINITY);
                    for v in &mut p.verts {
                        let nv = q * Vec3::from_array(*v);
                        l_min = l_min.min(nv);
                        l_max = l_max.max(nv);
                        *v = nv.to_array();
                    }
                    let l_center = (l_min + l_max) * 0.5;
                    for v in &mut p.verts {
                        let nv = Vec3::from_array(*v) - l_center;
                        *v = nv.to_array();
                    }
                    for f in &mut p.faces {
                        f.normal = (q * Vec3::from_array(f.normal)).normalize_or_zero().to_array();
                        f.uv_origin = (q * Vec3::from_array(f.uv_origin) - l_center).to_array();
                        f.uv_u = (q * Vec3::from_array(f.uv_u)).to_array();
                        f.uv_v = (q * Vec3::from_array(f.uv_v)).to_array();
                    }
                    self.pos += l_center;
                    self.scale = (l_max - l_min).max(Vec3::splat(0.01));
                }
                self.rot = [0.0, 0.0, 0.0, 1.0];
            } else {
                self.rot = [0.0, 0.0, 0.0, 1.0];
            }
            if self.is_hole {
                self.pos.y = 0.0;
                self.scale.y = 0.05;
            }
            return None;
        }
        if self.is_identity_rot() {
            self.rot = [0.0, 0.0, 0.0, 1.0];
            let (clean_p, clean_s) = snap_bounds_to_grid_3d(self.pos, self.scale, 0.01);
            self.pos = clean_p;
            self.scale = clean_s;
            if self.is_hole {
                self.pos.y = 0.0;
                self.scale.y = 0.05;
            }
            return None;
        }

        let target_m = Mat3::from_quat(self.rot_quat());
        let to_i_mat = |m: Mat3| -> [i8; 9] {
            let cols = [m.x_axis, m.y_axis, m.z_axis];
            let mut arr = [0i8; 9];
            for (ci, c) in cols.iter().enumerate() {
                arr[ci * 3] = c.x.round() as i8;
                arr[ci * 3 + 1] = c.y.round() as i8;
                arr[ci * 3 + 2] = c.z.round() as i8;
            }
            arr
        };
        let target_key = to_i_mat(target_m);

        let rot_mats = [
            Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2),
            Mat3::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2),
        ];

        let mut visited: Vec<([i8; 9], Mat3, Vec<usize>)> = Vec::with_capacity(24);
        visited.push((to_i_mat(Mat3::IDENTITY), Mat3::IDENTITY, Vec::new()));

        let mut found_seq: Option<Vec<usize>> = None;
        let mut head = 0usize;
        'bfs: while head < visited.len() {
            let cur_mat = visited[head].1;
            let cur_seq = visited[head].2.clone();
            for ax in 0..3 {
                let next_mat = rot_mats[ax] * cur_mat;
                let next_key = to_i_mat(next_mat);
                if next_key == target_key {
                    let mut seq = cur_seq.clone();
                    seq.push(ax);
                    found_seq = Some(seq);
                    break 'bfs;
                }
                if !visited.iter().any(|(k, _, _)| *k == next_key) {
                    let mut seq = cur_seq.clone();
                    seq.push(ax);
                    visited.push((next_key, next_mat, seq));
                }
            }
            head += 1;
        }

        let seq = found_seq?;
        let corners_s: [[i32; 3]; 8] = [
            [-1, 1, 1], [1, 1, 1], [1, -1, 1], [-1, -1, 1],
            [-1, 1, -1], [1, 1, -1], [1, -1, -1], [-1, -1, -1],
        ];
        let edges_idx: [(usize, usize); 12] = [
            (0, 1), (1, 2), (2, 3), (3, 0),
            (4, 5), (5, 6), (6, 7), (7, 4),
            (0, 4), (1, 5), (2, 6), (3, 7),
        ];

        let mut face_perm: [usize; 6] = [0, 1, 2, 3, 4, 5];

        for ax in seq {
            match ax {
                1 => {
                    self.scale = Vec3::new(self.scale.z, self.scale.y, self.scale.x);
                }
                0 => {
                    self.scale = Vec3::new(self.scale.x, self.scale.z, self.scale.y);
                }
                2 => {
                    self.scale = Vec3::new(self.scale.y, self.scale.x, self.scale.z);
                }
                _ => {}
            }
            TextureUtils::rotate_entity_data(self, ax, 1);

            let step_perm = match ax {
                1 => [4, 5, 2, 3, 1, 0],
                0 => [0, 1, 5, 4, 2, 3],
                _ => [3, 2, 0, 1, 4, 5],
            };
            let prev_fp = face_perm;
            for i in 0..6 {
                face_perm[i] = prev_fp[step_perm[i]];
            }

            if self.is_door && self.hinge_edge >= 0 && (self.hinge_edge as usize) < edges_idx.len() {
                let (c1, c2) = edges_idx[self.hinge_edge as usize];
                let transform_vec = |v: [i32; 3]| -> [i32; 3] {
                    let mut nv = v;
                    if ax == 1 {
                        nv[0] = v[2];
                        nv[2] = -v[0];
                    } else if ax == 0 {
                        nv[1] = -v[2];
                        nv[2] = v[1];
                    } else if ax == 2 {
                        nv[0] = -v[1];
                        nv[1] = v[0];
                    }
                    nv
                };
                let nv1 = transform_vec(corners_s[c1]);
                let nv2 = transform_vec(corners_s[c2]);
                if let (Some(i1), Some(i2)) = (
                    corners_s.iter().position(|&c| c == nv1),
                    corners_s.iter().position(|&c| c == nv2),
                ) {
                    if let Some(new_edge) = edges_idx.iter().position(|&e| e == (i1, i2) || e == (i2, i1)) {
                        self.hinge_edge = new_edge as i32;
                    }
                }
            }
        }

        self.rot = [0.0, 0.0, 0.0, 1.0];
        let (clean_p, clean_s) = snap_bounds_to_grid_3d(self.pos, self.scale, 0.01);
        self.pos = clean_p;
        self.scale = clean_s;
        if self.is_hole {
            self.pos.y = 0.0;
            self.scale.y = 0.05;
        }
        Some(face_perm)
    }

    pub fn to_snapshot(&self) -> EntitySnapshot {
        EntitySnapshot {
            uid: self.uid.clone(),
            pos: self.pos.to_array(),
            scale: self.scale.to_array(),
            rot: self.rot,
            subspace: self.subspace.min(9),
            group_id: self.group_id.clone(),
            group_history: self.group_history.clone(),
            faces_colors: self.faces_colors,
            faces_textures: self.faces_textures.clone(),
            faces_uv_data: self.faces_uv_data.clone(),
            faces_tiling: self.faces_tiling,
            faces_reflectivity: self.faces_reflectivity,
            density: self.density,
            is_door: self.is_door,
            door_type: self.door_type,
            door_open: self.door_open,
            hinge_edge: self.hinge_edge,
            slide_dir: self.slide_dir,
            is_hole: self.is_hole,
            is_portal: self.is_portal,
            portal_target_subspace: self.portal_target_subspace.min(9),
            portal_target_uid: self.portal_target_uid.clone(),
            portal_normal: self.portal_normal,
            portal_up: self.portal_up,
            portal_bidirectional: self.portal_bidirectional,
            portal_is_primary: self.portal_is_primary,
            video_volume: self.video_volume.clamp(0.0, 1.0),
            poly: self.poly.clone(),
        }
    }

    pub fn from_snapshot(s: &EntitySnapshot) -> Self {
        Self {
            uid: s.uid.clone(),
            pos: Vec3::from_array(s.pos),
            scale: Vec3::from_array(s.scale),
            rot: canonical_quat(Quat::from_array(s.rot)).to_array(),
            subspace: s.subspace.min(9),
            group_id: s.group_id.clone(),
            group_history: s.group_history.clone(),
            faces_colors: s.faces_colors,
            faces_textures: s.faces_textures.clone(),
            faces_uv_data: s.faces_uv_data.clone(),
            faces_tiling: s.faces_tiling,
            faces_reflectivity: s.faces_reflectivity,
            density: s.density,
            brightness: 1.0,
            is_door: s.is_door,
            door_type: s.door_type,
            door_open: s.door_open,
            hinge_edge: s.hinge_edge,
            slide_dir: s.slide_dir,
            door_angle: 0.0,
            is_animating: false,
            is_hole: s.is_hole,
            is_portal: s.is_portal,
            portal_target_subspace: s.portal_target_subspace.min(9),
            portal_target_uid: s.portal_target_uid.clone(),
            portal_normal: s.portal_normal,
            portal_up: s.portal_up,
            portal_bidirectional: s.portal_bidirectional,
            portal_is_primary: s.portal_is_primary,
            video_volume: s.video_volume.clamp(0.0, 1.0),
            poly: s.poly.clone(),
        }
    }

    pub fn update_from_snapshot(&mut self, s: &EntitySnapshot) {
        self.pos = Vec3::from_array(s.pos);
        self.scale = Vec3::from_array(s.scale);
        self.rot = canonical_quat(Quat::from_array(s.rot)).to_array();
        self.subspace = s.subspace.min(9);
        self.group_id = s.group_id.clone();
        self.group_history = s.group_history.clone();
        self.faces_colors = s.faces_colors;
        self.faces_textures = s.faces_textures.clone();
        self.faces_uv_data = s.faces_uv_data.clone();
        self.faces_tiling = s.faces_tiling;
        self.faces_reflectivity = s.faces_reflectivity;
        self.density = s.density;
        self.is_door = s.is_door;
        self.door_type = s.door_type;
        self.door_open = s.door_open;
        self.hinge_edge = s.hinge_edge;
        self.slide_dir = s.slide_dir;
        self.is_hole = s.is_hole;
        self.is_portal = s.is_portal;
        self.portal_target_subspace = s.portal_target_subspace.min(9);
        self.portal_target_uid = s.portal_target_uid.clone();
        self.portal_normal = s.portal_normal;
        self.portal_up = s.portal_up;
        self.portal_bidirectional = s.portal_bidirectional;
        self.portal_is_primary = s.portal_is_primary;
        self.video_volume = s.video_volume.clamp(0.0, 1.0);
        self.poly = s.poly.clone();
    }
}

fn default_group_history() -> Vec<String> {
    Vec::new()
}

fn default_faces_colors() -> [[f32; 6]; 6] {
    [[1.0, 1.0, 1.0, 1.0, 0.0, 0.0]; 6]
}

fn deserialize_faces_colors<'de, D>(deserializer: D) -> Result<[[f32; 6]; 6], D::Error>
where
    D: Deserializer<'de>,
{
    struct FacesColorsVisitor;

    impl<'de> de::Visitor<'de> for FacesColorsVisitor {
        type Value = [[f32; 6]; 6];

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a 6-element array of RGBA/emission/gloss float colors")
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: de::SeqAccess<'de>,
        {
            let mut result = [[1.0, 1.0, 1.0, 1.0, 0.0, 0.0]; 6];
            let mut idx = 0;

            while let Some(face_val) = seq.next_element::<serde_json::Value>()? {
                if idx < 6 {
                    if let Some(arr) = face_val.as_array() {
                        let r = arr.get(0).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                        let g = arr.get(1).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                        let b = arr.get(2).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                        let a = arr.get(3).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                        let emission = arr.get(4).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                        let gloss = arr.get(5).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                        result[idx] = [r, g, b, a, emission, gloss];
                    }
                    idx += 1;
                }
            }

            Ok(result)
        }
    }

    deserializer.deserialize_seq(FacesColorsVisitor)
}

fn deserialize_faces_tiling<'de, D>(deserializer: D) -> Result<[bool; 6], D::Error>
where
    D: Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    if let Some(arr) = val.as_array() {
        let mut res = [false; 6];
        for (i, v) in arr.iter().enumerate().take(6) {
            res[i] = v.as_bool().unwrap_or_else(|| {
                v.as_i64().map_or(false, |n| n != 0)
            });
        }
        Ok(res)
    } else if let Some(single_b) = val.as_bool() {
        Ok([single_b; 6])
    } else if let Some(n) = val.as_i64() {
        Ok([n != 0; 6])
    } else {
        Ok([false; 6])
    }
}

fn deserialize_density<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    if let Some(num) = val.as_f64() {
        Ok(num as f32)
    } else if let Some(b) = val.as_bool() {
        // If coming from legacy "is_ghost": true -> density 0.0, false -> density 1.0
        Ok(if b { 0.0 } else { 1.0 })
    } else {
        Ok(1.0)
    }
}

fn default_faces_textures() -> [Option<String>; 6] {
    [None, None, None, None, None, None]
}

fn default_faces_uv_data() -> [UvData; 6] {
    [
        UvData::default(),
        UvData::default(),
        UvData::default(),
        UvData::default(),
        UvData::default(),
        UvData::default(),
    ]
}

fn default_faces_tiling() -> [bool; 6] {
    [false; 6]
}

fn default_faces_reflectivity() -> [f32; 6] {
    [0.0; 6]
}

fn default_density() -> f32 {
    1.0
}

fn default_hinge_edge() -> i32 {
    -1
}

fn default_portal_normal() -> [f32; 3] {
    [0.0, 0.0, 1.0]
}

fn default_portal_up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}

fn default_portal_is_primary() -> bool {
    true
}

fn default_rot_quat() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

fn is_default_rot_quat(r: &[f32; 4]) -> bool {
    quat_is_identity(Quat::from_array(*r))
}

fn default_video_volume() -> f32 {
    1.0
}

fn is_default_video_volume(v: &f32) -> bool {
    (*v - 1.0).abs() < 1e-4
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntitySnapshot {
    pub uid: String,
    #[serde(rename = "position", alias = "pos")]
    pub pos: [f32; 3],
    pub scale: [f32; 3],
    #[serde(default = "default_rot_quat", skip_serializing_if = "is_default_rot_quat")]
    pub rot: [f32; 4],
    #[serde(default)]
    pub subspace: u8,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default = "default_group_history")]
    pub group_history: Vec<String>,
    #[serde(default = "default_faces_colors", deserialize_with = "deserialize_faces_colors")]
    pub faces_colors: [[f32; 6]; 6],
    #[serde(default = "default_faces_textures")]
    pub faces_textures: [Option<String>; 6],
    #[serde(default = "default_faces_uv_data")]
    pub faces_uv_data: [UvData; 6],
    #[serde(default = "default_faces_tiling", deserialize_with = "deserialize_faces_tiling", alias = "is_tiling")]
    pub faces_tiling: [bool; 6],
    #[serde(default = "default_faces_reflectivity")]
    pub faces_reflectivity: [f32; 6],
    #[serde(default = "default_density", deserialize_with = "deserialize_density", alias = "is_ghost")]
    pub density: f32,
    #[serde(default)]
    pub is_door: bool,
    #[serde(default)]
    pub door_type: DoorType,
    #[serde(default)]
    pub door_open: bool,
    #[serde(default = "default_hinge_edge")]
    pub hinge_edge: i32,
    #[serde(default)]
    pub slide_dir: [f32; 3],
    #[serde(default)]
    pub is_hole: bool,
    #[serde(default)]
    pub is_portal: bool,
    #[serde(default)]
    pub portal_target_subspace: u8,
    #[serde(default)]
    pub portal_target_uid: Option<String>,
    #[serde(default = "default_portal_normal")]
    pub portal_normal: [f32; 3],
    #[serde(default = "default_portal_up")]
    pub portal_up: [f32; 3],
    #[serde(default)]
    pub portal_bidirectional: bool,
    #[serde(default = "default_portal_is_primary")]
    pub portal_is_primary: bool,
    #[serde(default = "default_video_volume", skip_serializing_if = "is_default_video_volume")]
    pub video_volume: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poly: Option<PolyhedronData>,
}

pub struct TextureUtils;

impl TextureUtils {
    pub fn preserve_texture_pos(old_ent: &Entity, new_ent: &mut Entity) {
        if old_ent.is_poly() || new_ent.is_poly() {
            return;
        }
        let diff = old_ent.rot_quat().inverse() * (new_ent.pos - old_ent.pos);
        let old_s = old_ent.scale;
        let new_s = new_ent.scale;

        struct Mapping {
            u: usize,
            v: usize,
            u_sgn: f32,
            v_sgn: f32,
        }

        let face_axes = [
            Mapping { u: 2, v: 1, u_sgn: -1.0, v_sgn: 1.0 }, // Face 0 (+X)
            Mapping { u: 2, v: 1, u_sgn:  1.0, v_sgn: 1.0 }, // Face 1 (-X)
            Mapping { u: 0, v: 2, u_sgn:  1.0, v_sgn: -1.0 },// Face 2 (+Y)
            Mapping { u: 0, v: 2, u_sgn:  1.0, v_sgn: 1.0 }, // Face 3 (-Y)
            Mapping { u: 0, v: 1, u_sgn:  1.0, v_sgn: 1.0 }, // Face 4 (+Z)
            Mapping { u: 0, v: 1, u_sgn: -1.0, v_sgn: 1.0 }, // Face 5 (-Z)
        ];

        for i in 0..6 {
            let m = &face_axes[i];
            let old_su = old_s[m.u];
            let old_sv = old_s[m.v];
            let new_su = new_s[m.u];
            let new_sv = new_s[m.v];

            let mut rat_u = if old_su > 1e-6 { new_su / old_su } else { 1.0 };
            let mut rat_v = if old_sv > 1e-6 { new_sv / old_sv } else { 1.0 };
            if rat_u < 0.0001 { rat_u = 1.0; }
            if rat_v < 0.0001 { rat_v = 1.0; }

            new_ent.faces_uv_data[i].scl[0] /= rat_u;
            new_ent.faces_uv_data[i].scl[1] /= rat_v;

            let delta_pos_u = diff[m.u] * m.u_sgn;
            let delta_pos_v = diff[m.v] * m.v_sgn;
            let shift_u = if old_su > 1e-6 { delta_pos_u / old_su } else { 0.0 };
            let shift_v = if old_sv > 1e-6 { delta_pos_v / old_sv } else { 0.0 };

            let old_off = old_ent.faces_uv_data[i].off;
            new_ent.faces_uv_data[i].off[0] = (old_off[0] - shift_u) / rat_u;
            new_ent.faces_uv_data[i].off[1] = (old_off[1] - shift_v) / rat_v;
        }
    }

    pub fn rotate_entity_data(ent: &mut Entity, axis: usize, direction: i32) {
        if let Some(ref mut p) = ent.poly {
            let angle = (direction as f32) * std::f32::consts::FRAC_PI_2;
            let q = match axis {
                0 => Quat::from_rotation_x(angle),
                1 => Quat::from_rotation_y(-angle),
                2 => Quat::from_rotation_z(angle),
                _ => return,
            };
            let mut l_min = Vec3::splat(f32::INFINITY);
            let mut l_max = Vec3::splat(f32::NEG_INFINITY);
            for v in &mut p.verts {
                let nv = q * Vec3::from_array(*v);
                l_min = l_min.min(nv);
                l_max = l_max.max(nv);
                *v = nv.to_array();
            }
            let l_center = (l_min + l_max) * 0.5;
            for v in &mut p.verts {
                *v = (Vec3::from_array(*v) - l_center).to_array();
            }
            for f in &mut p.faces {
                f.normal = (q * Vec3::from_array(f.normal)).normalize_or_zero().to_array();
                f.uv_origin = (q * Vec3::from_array(f.uv_origin) - l_center).to_array();
                f.uv_u = (q * Vec3::from_array(f.uv_u)).to_array();
                f.uv_v = (q * Vec3::from_array(f.uv_v)).to_array();
            }
            ent.pos += l_center;
            ent.scale = (l_max - l_min).max(Vec3::splat(0.01));
            return;
        }
        let perm = match axis {
            1 => [4, 5, 2, 3, 1, 0], // Y axis
            0 => [0, 1, 5, 4, 2, 3], // X axis
            2 => [3, 2, 0, 1, 4, 5], // Z axis
            _ => return,
        };

        let effective_perm = if direction == -1 {
            let mut rev = [0; 6];
            for (i, &p) in perm.iter().enumerate() {
                rev[p] = i;
            }
            rev
        } else {
            perm
        };

        let mut new_colors = [[0.0; 6]; 6];
        let mut new_textures = [None, None, None, None, None, None];
        let mut new_uv = [UvData::default(), UvData::default(), UvData::default(), UvData::default(), UvData::default(), UvData::default()];
        let mut new_tiling = [false; 6];
        let mut new_refl = [0.0; 6];

        for i in 0..6 {
            let src = effective_perm[i];
            new_colors[i] = ent.faces_colors[src];
            new_textures[i] = ent.faces_textures[src].clone();
            new_uv[i] = ent.faces_uv_data[src].clone();
            new_tiling[i] = ent.faces_tiling[src];
            new_refl[i] = ent.faces_reflectivity[src];
        }

        ent.faces_colors = new_colors;
        ent.faces_textures = new_textures;
        ent.faces_uv_data = new_uv;
        ent.faces_tiling = new_tiling;
        ent.faces_reflectivity = new_refl;

        let mut delta_rot = [0i32; 6];
        match axis {
            1 => {
                // Вокруг Y: верхняя (+Y=2) вращается на -direction, нижняя (-Y=3) на +direction
                delta_rot[2] = -direction;
                delta_rot[3] = direction;
            }
            0 => {
                // Вокруг X: боковые 0 (+X) на -direction, 1 (-X) на +direction;
                // переходы между {2, 3} и гранью 5 (-Z) переворачиваются на 180 градусов
                delta_rot[0] = -direction;
                delta_rot[1] = direction;
                for (i, &src) in effective_perm.iter().enumerate() {
                    let flips_180 = matches!((src, i), (5, 2) | (2, 5) | (3, 5) | (5, 3));
                    if flips_180 {
                        delta_rot[i] += 2;
                    }
                }
            }
            2 => {
                // Вокруг Z: боковые и верх/низ [0,1,2,3] и передняя (4) на -direction, задняя (5) на +direction
                for f_idx in [0usize, 1, 2, 3, 4] {
                    delta_rot[f_idx] = -direction;
                }
                delta_rot[5] = direction;
            }
            _ => {}
        }

        let old_scale = match axis {
            1 => Vec3::new(ent.scale.z, ent.scale.y, ent.scale.x),
            0 => Vec3::new(ent.scale.x, ent.scale.z, ent.scale.y),
            2 => Vec3::new(ent.scale.y, ent.scale.x, ent.scale.z),
            _ => ent.scale,
        };
        let face_dims = |s: Vec3, f_idx: usize| -> (f32, f32) {
            match f_idx {
                0 | 1 => (s.z.max(1e-4), s.y.max(1e-4)),
                2 | 3 => (s.x.max(1e-4), s.z.max(1e-4)),
                _ => (s.x.max(1e-4), s.y.max(1e-4)),
            }
        };

        for i in 0..6 {
            let d = delta_rot[i];
            if d != 0 {
                ent.faces_uv_data[i].rot = (ent.faces_uv_data[i].rot + d).rem_euclid(4);
            }
            let src = effective_perm[i];
            let (old_w, old_h) = face_dims(old_scale, src);
            let (new_w, new_h) = face_dims(ent.scale, i);
            let uv = &mut ent.faces_uv_data[i];
            if ent.faces_textures[i].is_some()
                || uv.off[0].abs() > 1e-5
                || uv.off[1].abs() > 1e-5
                || (uv.scl[0] - 1.0).abs() > 1e-5
                || (uv.scl[1] - 1.0).abs() > 1e-5
            {
                let ox_m = uv.off[0] * old_w;
                let oy_m = uv.off[1] * old_h;
                let (nx_m, ny_m) = match d.rem_euclid(4) {
                    1 => (oy_m, -ox_m),
                    2 => (-ox_m, -oy_m),
                    3 => (-oy_m, ox_m),
                    _ => (ox_m, oy_m),
                };
                uv.off[0] = nx_m / new_w;
                uv.off[1] = ny_m / new_h;
                uv.scl[0] *= old_w / new_w;
                uv.scl[1] *= old_h / new_h;
            }
        }
    }

    pub fn mirror_entity_data(ent: &mut Entity, axis: usize) {
        if let Some(ref mut p) = ent.poly {
            if axis > 2 {
                return;
            }
            let mut l_min = Vec3::splat(f32::INFINITY);
            let mut l_max = Vec3::splat(f32::NEG_INFINITY);
            for v in &mut p.verts {
                v[axis] = -v[axis];
                let pv = Vec3::from_array(*v);
                l_min = l_min.min(pv);
                l_max = l_max.max(pv);
            }
            let l_center = (l_min + l_max) * 0.5;
            for v in &mut p.verts {
                *v = (Vec3::from_array(*v) - l_center).to_array();
            }
            for f in &mut p.faces {
                f.indices.reverse();
                f.normal[axis] = -f.normal[axis];
                f.uv_origin[axis] = -f.uv_origin[axis];
                f.uv_origin = (Vec3::from_array(f.uv_origin) - l_center).to_array();
                f.uv_u[axis] = -f.uv_u[axis];
                f.uv_v[axis] = -f.uv_v[axis];
            }
            return;
        }
        let (perm, flip_u_faces, flip_v_faces): ([usize; 6], &[usize], &[usize]) = match axis {
            0 => ([1, 0, 2, 3, 4, 5], &[2, 3, 4, 5], &[]),
            1 => ([0, 1, 3, 2, 4, 5], &[], &[0, 1, 4, 5]),
            2 => ([0, 1, 2, 3, 5, 4], &[0, 1], &[2, 3]),
            _ => return,
        };

        let mut new_colors = [[0.0; 6]; 6];
        let mut new_textures = [None, None, None, None, None, None];
        let mut new_uv = [UvData::default(), UvData::default(), UvData::default(), UvData::default(), UvData::default(), UvData::default()];
        let mut new_tiling = [false; 6];
        let mut new_refl = [0.0; 6];

        for i in 0..6 {
            let src = perm[i];
            new_colors[i] = ent.faces_colors[src];
            new_textures[i] = ent.faces_textures[src].clone();
            new_uv[i] = ent.faces_uv_data[src].clone();
            new_tiling[i] = ent.faces_tiling[src];
            new_refl[i] = ent.faces_reflectivity[src];
        }

        ent.faces_colors = new_colors;
        ent.faces_textures = new_textures;
        ent.faces_uv_data = new_uv;
        ent.faces_tiling = new_tiling;
        ent.faces_reflectivity = new_refl;

        for &f_idx in flip_u_faces {
            if ent.faces_uv_data[f_idx].rot % 2 == 0 {
                ent.faces_uv_data[f_idx].fliph = !ent.faces_uv_data[f_idx].fliph;
            } else {
                ent.faces_uv_data[f_idx].flipv = !ent.faces_uv_data[f_idx].flipv;
            }
        }
        for &f_idx in flip_v_faces {
            if ent.faces_uv_data[f_idx].rot % 2 == 0 {
                ent.faces_uv_data[f_idx].flipv = !ent.faces_uv_data[f_idx].flipv;
            } else {
                ent.faces_uv_data[f_idx].fliph = !ent.faces_uv_data[f_idx].fliph;
            }
        }
    }
}