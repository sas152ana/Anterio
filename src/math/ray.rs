use glam::{DVec3, Mat3, Quat, Vec3};

#[derive(Debug, Clone, Copy)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

impl Ray {
    pub fn new(origin: Vec3, dir: Vec3) -> Self {
        Self {
            origin,
            dir: dir.normalize_or_zero(),
        }
    }

    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.dir * t
    }

    pub fn intersect_ground(&self) -> Option<Vec3> {
        if self.dir.y.abs() < 1e-6 {
            return None;
        }
        let t = -self.origin.y / self.dir.y;
        if t < 0.0 {
            return None;
        }
        Some(self.origin + self.dir * t)
    }

    pub fn intersect_plane(&self, plane_point: Vec3, plane_normal: Vec3) -> Option<Vec3> {
        let denom = plane_normal.dot(self.dir);
        if denom.abs() < 1e-6 {
            return None;
        }
        let t = plane_normal.dot(plane_point - self.origin) / denom;
        if t < 0.0 {
            return None;
        }
        Some(self.origin + self.dir * t)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    pub fn intersects_ray(&self, ray: &Ray) -> Option<(f32, Vec3, Vec3)> {
        let mut t1 = Vec3::ZERO;
        let mut t2 = Vec3::ZERO;

        for i in 0..3 {
            let inv_d = if ray.dir[i].abs() > 1e-9 {
                1.0 / ray.dir[i]
            } else {
                1e30 * ray.dir[i].signum()
            };
            t1[i] = (self.min[i] - ray.origin[i]) * inv_d;
            t2[i] = (self.max[i] - ray.origin[i]) * inv_d;
        }

        let t_min_v = t1.min(t2);
        let t_max_v = t1.max(t2);

        let t_enter = t_min_v.x.max(t_min_v.y).max(t_min_v.z);
        let t_exit = t_max_v.x.min(t_max_v.y).min(t_max_v.z);

        if t_exit < 0.0 || t_enter > t_exit {
            return None;
        }

        let dist = if t_enter >= 0.0 { t_enter } else { t_exit };
        let hit_point = ray.origin + ray.dir * dist;
        let center = self.center();
        let half_size = self.size() * 0.5 + Vec3::splat(1e-9);
        let local_point = hit_point - center;
        let bias = local_point / half_size;

        let abs_bias = bias.abs();
        let mut normal = Vec3::ZERO;
        if abs_bias.x >= abs_bias.y && abs_bias.x >= abs_bias.z {
            normal.x = bias.x.signum();
        } else if abs_bias.y >= abs_bias.x && abs_bias.y >= abs_bias.z {
            normal.y = bias.y.signum();
        } else {
            normal.z = bias.z.signum();
        }

        Some((dist, hit_point, normal))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Obb {
    pub center: Vec3,
    pub half: Vec3,
    pub rot: Quat,
}

impl Obb {
    #[inline]
    pub fn from_pos_scale_rot(center: Vec3, scale: Vec3, rot: Quat) -> Self {
        Self {
            center,
            half: scale * 0.5,
            rot: if rot.length_squared() < 1e-8 {
                Quat::IDENTITY
            } else {
                rot.normalize()
            },
        }
    }

    #[inline]
    pub fn axes(&self) -> [Vec3; 3] {
        let m = Mat3::from_quat(self.rot);
        [m.x_axis, m.y_axis, m.z_axis]
    }

    pub fn corners(&self) -> [Vec3; 8] {
        let m = Mat3::from_quat(self.rot);
        let vx = m.x_axis * self.half.x;
        let vy = m.y_axis * self.half.y;
        let vz = m.z_axis * self.half.z;
        [
            self.center - vx - vy - vz,
            self.center + vx - vy - vz,
            self.center + vx + vy - vz,
            self.center - vx + vy - vz,
            self.center - vx - vy + vz,
            self.center + vx - vy + vz,
            self.center + vx + vy + vz,
            self.center - vx + vy + vz,
        ]
    }

    pub fn world_aabb(&self) -> (Vec3, Vec3) {
        let m = Mat3::from_quat(self.rot);
        let ext = Vec3::new(
            (m.x_axis.x * self.half.x).abs()
                + (m.y_axis.x * self.half.y).abs()
                + (m.z_axis.x * self.half.z).abs(),
            (m.x_axis.y * self.half.x).abs()
                + (m.y_axis.y * self.half.y).abs()
                + (m.z_axis.y * self.half.z).abs(),
            (m.x_axis.z * self.half.x).abs()
                + (m.y_axis.z * self.half.y).abs()
                + (m.z_axis.z * self.half.z).abs(),
        );
        (self.center - ext, self.center + ext)
    }

    /// Пересечение луча с OBB. Возвращает `(dist, hit_world, normal_world, local_face_idx 0..5)`.
    pub fn intersects_ray(&self, ray: &Ray, extra_half: Vec3) -> Option<(f32, Vec3, Vec3, usize)> {
        let inv_q = self.rot.inverse();
        let local_origin = inv_q * (ray.origin - self.center);
        let local_dir = (inv_q * ray.dir).normalize_or_zero();
        let local_ray = Ray {
            origin: local_origin,
            dir: local_dir,
        };
        let eff_half = (self.half + extra_half).max(Vec3::splat(1e-5));
        let local_aabb = Aabb::new(-eff_half, eff_half);
        let (dist, _local_pt, local_norm) = local_aabb.intersects_ray(&local_ray)?;
        let hit_world = ray.origin + ray.dir * dist;
        let world_norm = (self.rot * local_norm).normalize_or_zero();
        let face_idx = if local_norm.x.abs() >= local_norm.y.abs()
            && local_norm.x.abs() >= local_norm.z.abs()
        {
            if local_norm.x >= 0.0 { 0 } else { 1 }
        } else if local_norm.y.abs() >= local_norm.z.abs() {
            if local_norm.y >= 0.0 { 2 } else { 3 }
        } else if local_norm.z >= 0.0 {
            4
        } else {
            5
        };
        Some((dist, hit_world, world_norm, face_idx))
    }

    pub fn sat_overlaps(&self, other: &Obb, margin: f32) -> bool {
        let a = self.axes();
        let b = other.axes();
        let ha = self.half + Vec3::splat(margin);
        let hb = other.half;
        let d = other.center - self.center;

        let test_axis = |axis: Vec3| -> bool {
            let len_sq = axis.length_squared();
            if len_sq < 1e-8 {
                return true;
            }
            let n = axis / len_sq.sqrt();
            let ra = ha.x * n.dot(a[0]).abs() + ha.y * n.dot(a[1]).abs() + ha.z * n.dot(a[2]).abs();
            let rb = hb.x * n.dot(b[0]).abs() + hb.y * n.dot(b[1]).abs() + hb.z * n.dot(b[2]).abs();
            d.dot(n).abs() <= ra + rb
        };

        for ax in a {
            if !test_axis(ax) { return false; }
        }
        for bx in b {
            if !test_axis(bx) { return false; }
        }
        for i in 0..3 {
            for j in 0..3 {
                if !test_axis(a[i].cross(b[j])) {
                    return false;
                }
            }
        }
        true
    }

    /// Проверяет пересечение AABB (заданный центром и полуразмером) с данным OBB методом SAT.
    /// При пересечении возвращает `(normal_toward_aabb, penetration_depth)`.
    pub fn sat_mtv_against_aabb(&self, aabb_center: Vec3, aabb_half: Vec3) -> Option<(Vec3, f32)> {
        let b_axes = self.axes();
        let w_axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let d = aabb_center - self.center;

        let mut best_pen = f32::INFINITY;
        let mut best_axis = Vec3::Y;

        let mut check = |raw_axis: Vec3| -> bool {
            let len_sq = raw_axis.length_squared();
            if len_sq < 1e-8 {
                return true;
            }
            let n = raw_axis / len_sq.sqrt();
            let r_aabb = aabb_half.x * n.x.abs() + aabb_half.y * n.y.abs() + aabb_half.z * n.z.abs();
            let r_obb = self.half.x * n.dot(b_axes[0]).abs()
                + self.half.y * n.dot(b_axes[1]).abs()
                + self.half.z * n.dot(b_axes[2]).abs();
            let dist = d.dot(n);
            let pen = r_aabb + r_obb - dist.abs();
            if pen <= 0.0 {
                return false;
            }
            if pen < best_pen {
                best_pen = pen;
                best_axis = if dist >= 0.0 { n } else { -n };
            }
            true
        };

        for ax in b_axes {
            if !check(ax) { return None; }
        }
        for ax in w_axes {
            if !check(ax) { return None; }
        }
        for i in 0..3 {
            for j in 0..3 {
                if !check(w_axes[i].cross(b_axes[j])) {
                    return None;
                }
            }
        }

        Some((best_axis, best_pen))
    }
}

#[inline]
pub fn point_in_convex_polygon_2d(pt: glam::Vec2, poly: &[glam::Vec2], margin: f32) -> bool {
    if poly.len() < 3 {
        return false;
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
        if signed_dist < -margin {
            pos_ok = false;
        }
        if signed_dist > margin {
            neg_ok = false;
        }
        if !pos_ok && !neg_ok {
            return false;
        }
    }
    pos_ok || neg_ok
}

pub fn ray_convex_polyhedron(
    ray: &Ray,
    planes: &[(Vec3, f32)],
    extra_half: Vec3,
) -> Option<(f32, Vec3, Vec3, usize)> {
    if planes.len() < 4 {
        return None;
    }
    let mut t_enter = f32::NEG_INFINITY;
    let mut t_exit = f32::INFINITY;
    let mut enter_face = 0usize;
    let mut exit_face = 0usize;
    let mut enter_norm = Vec3::Y;
    let mut exit_norm = Vec3::Y;

    for (i, &(n, d)) in planes.iter().enumerate() {
        let ext = n.x.abs() * extra_half.x + n.y.abs() * extra_half.y + n.z.abs() * extra_half.z;
        let eff_d = d + ext;
        let num = eff_d - n.dot(ray.origin);
        let den = n.dot(ray.dir);
        if den.abs() < 1e-8 {
            if num < -1e-5 {
                return None;
            }
        } else {
            let t = num / den;
            if den < 0.0 {
                if t > t_enter {
                    t_enter = t;
                    enter_face = i;
                    enter_norm = n;
                }
            } else if t < t_exit {
                t_exit = t;
                exit_face = i;
                exit_norm = n;
            }
            if t_enter > t_exit + 1e-5 {
                return None;
            }
        }
    }

    if t_exit < 0.0 {
        return None;
    }

    let (dist, face_idx, norm) = if t_enter >= 0.0 {
        (t_enter, enter_face, enter_norm)
    } else {
        (t_exit, exit_face, exit_norm)
    };
    let hit = ray.origin + ray.dir * dist;
    Some((dist, hit, norm, face_idx))
}

pub fn sat_polyhedron_vs_aabb(
    world_verts: &[Vec3],
    face_normals: &[Vec3],
    edge_dirs: &[Vec3],
    aabb_center: Vec3,
    aabb_half: Vec3,
) -> Option<(Vec3, f32)> {
    if world_verts.is_empty() {
        return None;
    }
    let w_axes = [Vec3::X, Vec3::Y, Vec3::Z];
    let mut best_pen = f32::INFINITY;
    let mut best_axis = Vec3::Y;

    let mut check = |raw_axis: Vec3| -> bool {
        let len_sq = raw_axis.length_squared();
        if len_sq < 1e-8 {
            return true;
        }
        let n = raw_axis / len_sq.sqrt();
        let mut min_p = f32::INFINITY;
        let mut max_p = f32::NEG_INFINITY;
        for &v in world_verts {
            let p = v.dot(n);
            if p < min_p {
                min_p = p;
            }
            if p > max_p {
                max_p = p;
            }
        }
        let c_b = aabb_center.dot(n);
        let r_b = aabb_half.x * n.x.abs() + aabb_half.y * n.y.abs() + aabb_half.z * n.z.abs();
        let min_b = c_b - r_b;
        let max_b = c_b + r_b;

        let pen_pos = max_p - min_b;
        let pen_neg = max_b - min_p;
        if pen_pos <= 0.0 || pen_neg <= 0.0 {
            return false;
        }
        let (pen, dir) = if pen_pos <= pen_neg {
            (pen_pos, n)
        } else {
            (pen_neg, -n)
        };
        if pen < best_pen {
            best_pen = pen;
            best_axis = dir;
        }
        true
    };

    for &ax in &w_axes {
        if !check(ax) {
            return None;
        }
    }
    for &ax in face_normals {
        if !check(ax) {
            return None;
        }
    }
    for &wa in &w_axes {
        for &ed in edge_dirs {
            if !check(wa.cross(ed)) {
                return None;
            }
        }
    }

    Some((best_axis, best_pen))
}

pub fn sat_polyhedron_vs_polyhedron(
    verts_a: &[Vec3],
    normals_a: &[Vec3],
    edges_a: &[Vec3],
    verts_b: &[Vec3],
    normals_b: &[Vec3],
    edges_b: &[Vec3],
    margin: f32,
) -> bool {
    if verts_a.is_empty() || verts_b.is_empty() {
        return false;
    }

    let test_axis = |raw_axis: Vec3| -> bool {
        let len_sq = raw_axis.length_squared();
        if len_sq < 1e-8 {
            return true;
        }
        let n = raw_axis / len_sq.sqrt();
        let mut min_a = f32::INFINITY;
        let mut max_a = f32::NEG_INFINITY;
        for &v in verts_a {
            let p = v.dot(n);
            min_a = min_a.min(p);
            max_a = max_a.max(p);
        }
        let mut min_b = f32::INFINITY;
        let mut max_b = f32::NEG_INFINITY;
        for &v in verts_b {
            let p = v.dot(n);
            min_b = min_b.min(p);
            max_b = max_b.max(p);
        }
        max_a + margin >= min_b && max_b + margin >= min_a
    };

    for &ax in normals_a {
        if !test_axis(ax) {
            return false;
        }
    }
    for &bx in normals_b {
        if !test_axis(bx) {
            return false;
        }
    }
    for &ea in edges_a {
        for &eb in edges_b {
            if !test_axis(ea.cross(eb)) {
                return false;
            }
        }
    }
    true
}

#[inline]
fn welzl_sphere2(a: DVec3, b: DVec3) -> (DVec3, f64) {
    let c = (a + b) * 0.5;
    let r2 = (b - c).length_squared();
    (c, r2)
}

fn welzl_sphere3(a: DVec3, b: DVec3, c: DVec3) -> (DVec3, f64) {
    let pairs = [(a, b, c), (a, c, b), (b, c, a)];
    let mut best: Option<(DVec3, f64)> = None;
    for (p, q, other) in pairs {
        let (cen, r2) = welzl_sphere2(p, q);
        let eps = 1e-11 * r2.max(1.0);
        if (other - cen).length_squared() <= r2 + eps {
            if best.map_or(true, |b_s| r2 < b_s.1) {
                best = Some((cen, r2));
            }
        }
    }
    if let Some(res) = best {
        return res;
    }

    let ab = b - a;
    let ac = c - a;
    let cross = ab.cross(ac);
    let denom = 2.0 * cross.length_squared();
    if denom <= 1e-18 {
        return welzl_sphere2(a, b);
    }
    let ab2 = ab.length_squared();
    let ac2 = ac.length_squared();
    let rel = cross.cross(ac2 * ab - ab2 * ac) / denom;
    let cen = a + rel;
    let r2 = rel
        .length_squared()
        .max((b - cen).length_squared())
        .max((c - cen).length_squared());
    (cen, r2)
}

fn welzl_sphere4(a: DVec3, b: DVec3, c: DVec3, d: DVec3) -> (DVec3, f64) {
    let quads = [(a, b, c, d), (a, b, d, c), (a, c, d, b), (b, c, d, a)];
    let mut best: Option<(DVec3, f64)> = None;
    for (p, q, r, other) in quads {
        let (cen, r2) = welzl_sphere3(p, q, r);
        let eps = 1e-11 * r2.max(1.0);
        if (other - cen).length_squared() <= r2 + eps {
            if best.map_or(true, |b_s| r2 < b_s.1) {
                best = Some((cen, r2));
            }
        }
    }
    if let Some(res) = best {
        return res;
    }

    let u = b - a;
    let v = c - a;
    let w = d - a;
    let vc = v.cross(w);
    let wc = w.cross(u);
    let uc = u.cross(v);
    let det = u.dot(vc);
    let scale_cubed = (u.length() * v.length() * w.length()).max(1e-18);
    if det.abs() <= 1e-12 * scale_cubed {
        let cen = (a + b + c + d) * 0.25;
        let r2 = (a - cen)
            .length_squared()
            .max((b - cen).length_squared())
            .max((c - cen).length_squared())
            .max((d - cen).length_squared());
        return (cen, r2);
    }
    let u2 = u.length_squared();
    let v2 = v.length_squared();
    let w2 = w.length_squared();
    let rel = (u2 * vc + v2 * wc + w2 * uc) / (2.0 * det);
    let cen = a + rel;
    let r2 = rel
        .length_squared()
        .max((b - cen).length_squared())
        .max((c - cen).length_squared())
        .max((d - cen).length_squared());
    (cen, r2)
}

/// Вычисляет точный минимальный ограничивающий шар `(center, radius)` для множества точек в 3D
/// (итеративный алгоритм Вельца в `f64` со сдвигом начала координат).
pub fn min_enclosing_sphere_points(points: &[Vec3]) -> (Vec3, f32) {
    if points.is_empty() {
        return (Vec3::ZERO, 0.0);
    }
    if points.len() == 1 {
        return (points[0], 0.0);
    }

    let origin = DVec3::new(points[0].x as f64, points[0].y as f64, points[0].z as f64);
    let mut pts: Vec<DVec3> = Vec::with_capacity(points.len());
    for &p in points {
        if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite() {
            return (Vec3::ZERO, f32::INFINITY);
        }
        let dp = DVec3::new(p.x as f64, p.y as f64, p.z as f64) - origin;
        if pts.len() < 256 || !pts.iter().any(|&ex| (ex - dp).length_squared() < 1e-12) {
            pts.push(dp);
        }
    }
    if pts.len() <= 1 {
        return (points[0], 0.0);
    }

    // Детерминированное перемешивание (Xorshift64) для линейного в среднем времени O(N)
    let mut rng = 0x9E37_79B9_7F4A_7C15u64 ^ (pts.len() as u64);
    for i in (1..pts.len()).rev() {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let j = (rng as usize) % (i + 1);
        pts.swap(i, j);
    }

    let mut c = pts[0];
    let mut r2 = 0.0f64;

    for i in 1..pts.len() {
        let pi = pts[i];
        if (pi - c).length_squared() > r2 + 1e-10 * r2.max(1.0) {
            c = pi;
            r2 = 0.0;
            for j in 0..i {
                let pj = pts[j];
                if (pj - c).length_squared() > r2 + 1e-10 * r2.max(1.0) {
                    (c, r2) = welzl_sphere2(pi, pj);
                    for k in 0..j {
                        let pk = pts[k];
                        if (pk - c).length_squared() > r2 + 1e-10 * r2.max(1.0) {
                            (c, r2) = welzl_sphere3(pi, pj, pk);
                            for m in 0..k {
                                let pm = pts[m];
                                if (pm - c).length_squared() > r2 + 1e-10 * r2.max(1.0) {
                                    (c, r2) = welzl_sphere4(pi, pj, pk, pm);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut exact_r2 = 0.0f64;
    for &p in &pts {
        exact_r2 = exact_r2.max((p - c).length_squared());
    }
    let world_c = origin + c;
    (
        Vec3::new(world_c.x as f32, world_c.y as f32, world_c.z as f32),
        exact_r2.sqrt() as f32,
    )
}

#[inline]
pub fn box_fits_in_sphere(scale: Vec3, max_diameter: f32) -> bool {
    if !scale.x.is_finite() || !scale.y.is_finite() || !scale.z.is_finite() {
        return false;
    }
    let s = scale.abs();
    let diag_sq = (s.x as f64).powi(2) + (s.y as f64).powi(2) + (s.z as f64).powi(2);
    let max_d = (max_diameter as f64) + 1e-4;
    diag_sq <= max_d * max_d
}

pub fn points_fit_in_sphere(points: &[Vec3], max_diameter: f32) -> bool {
    if points.is_empty() {
        return true;
    }
    let mut mn = Vec3::splat(f32::INFINITY);
    let mut mx = Vec3::splat(f32::NEG_INFINITY);
    for &p in points {
        if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite() {
            return false;
        }
        mn = mn.min(p);
        mx = mx.max(p);
    }
    let span = mx - mn;
    let max_d = (max_diameter as f64) + 1e-4;
    if (span.max_element() as f64) > max_d {
        return false;
    }
    let aabb_diag_sq =
        (span.x as f64).powi(2) + (span.y as f64).powi(2) + (span.z as f64).powi(2);
    if aabb_diag_sq <= max_d * max_d {
        return true;
    }
    let (_, radius) = min_enclosing_sphere_points(points);
    radius.is_finite() && (radius as f64) * 2.0 <= max_d
}

pub fn prism_2d_fits_in_sphere(
    points: &[Vec3],
    thickness: f32,
    normal: Vec3,
    max_diameter: f32,
) -> bool {
    if points.is_empty() {
        return true;
    }
    let n = if normal.length_squared() > 0.5 {
        normal.normalize()
    } else {
        Vec3::Y
    };
    let half_t = thickness.abs() * 0.5;
    let mut pts = Vec::with_capacity(points.len() * 2);
    for &p in points {
        pts.push(p - n * half_t);
        pts.push(p + n * half_t);
    }
    points_fit_in_sphere(&pts, max_diameter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_min_enclosing_sphere_exact_cases() {
        // 1. Единичный куб [-1, 1]^3 -> диаметр 2 * sqrt(3)
        let cube = [
            Vec3::new(-1.0, -1.0, -1.0),
            Vec3::new(1.0, -1.0, -1.0),
            Vec3::new(-1.0, 1.0, -1.0),
            Vec3::new(1.0, 1.0, -1.0),
            Vec3::new(-1.0, -1.0, 1.0),
            Vec3::new(1.0, -1.0, 1.0),
            Vec3::new(-1.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
        ];
        let (c, r) = min_enclosing_sphere_points(&cube);
        assert!(c.length() < 1e-4);
        assert!((r - 3.0f32.sqrt()).abs() < 1e-4);

        // 2. Равносторонний треугольник со стороной 900м -> диаметр описанной окружности ~1039.23м > 1000м
        let side = 900.0f32;
        let tri_big = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(side, 0.0, 0.0),
            Vec3::new(side * 0.5, 0.0, side * 3.0f32.sqrt() * 0.5),
        ];
        assert!(!points_fit_in_sphere(&tri_big, 1000.0));

        // 3. Равносторонний треугольник со стороной 865м -> диаметр ~998.8м <= 1000м
        let side_ok = 865.0f32;
        let tri_ok = [
            Vec3::new(50000.0, 0.0, 50000.0),
            Vec3::new(50000.0 + side_ok, 0.0, 50000.0),
            Vec3::new(50000.0 + side_ok * 0.5, 0.0, 50000.0 + side_ok * 3.0f32.sqrt() * 0.5),
        ];
        assert!(points_fit_in_sphere(&tri_ok, 1000.0));

        // 4. Тупоугольный треугольник с длинной стороной ровно 1000м
        let tri_obtuse = [
            Vec3::new(-500.0, 0.0, 0.0),
            Vec3::new(500.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ];
        assert!(points_fit_in_sphere(&tri_obtuse, 1000.0));

        // 5. Куб 577x577x577 помещается (диагональ ~999.39м), 578x578x578 не помещается (~1001.13м)
        assert!(box_fits_in_sphere(Vec3::splat(577.0), 1000.0));
        assert!(!box_fits_in_sphere(Vec3::splat(578.0), 1000.0));
    }
}