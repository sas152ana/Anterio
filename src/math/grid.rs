use glam::{Mat3, Quat, Vec3};

#[inline]
pub fn snap_value(val: f32, precision: f32) -> f32 {
    if precision <= 0.0 {
        return val;
    }
    ((val / precision) + 0.50001).floor() * precision
}

#[inline]
pub fn snap_vec3(vec: Vec3, precision: f32) -> Vec3 {
    Vec3::new(
        snap_value(vec.x, precision),
        snap_value(vec.y, precision),
        snap_value(vec.z, precision),
    )
}

pub fn snap_bounds_to_grid_3d(pos: Vec3, scale: Vec3, precision: f32) -> (Vec3, Vec3) {
    let half_scale = scale * 0.5;
    let p_min = pos - half_scale;
    let p_max = pos + half_scale;

    let p_min_snapped = snap_vec3(p_min, precision);
    let mut p_max_snapped = snap_vec3(p_max, precision);

    let mut new_scale = p_max_snapped - p_min_snapped;
    for i in 0..3 {
        if new_scale[i] < precision * 0.5 {
            new_scale[i] = precision;
            p_max_snapped[i] = p_min_snapped[i] + precision;
        }
    }

    let new_pos = p_min_snapped + new_scale * 0.5;
    (new_pos, new_scale)
}

#[inline]
pub fn canonical_quat(q: Quat) -> Quat {
    let n = if q.length_squared() < 1e-8 {
        Quat::IDENTITY
    } else {
        q.normalize()
    };
    if n.w < 0.0 {
        -n
    } else {
        n
    }
}

#[inline]
pub fn quat_is_identity(q: Quat) -> bool {
    let n = canonical_quat(q);
    (n.x.abs() < 1e-5) && (n.y.abs() < 1e-5) && (n.z.abs() < 1e-5) && ((n.w - 1.0).abs() < 1e-5)
}

#[inline]
pub fn quat_is_axis_aligned(q: Quat) -> bool {
    let m = Mat3::from_quat(canonical_quat(q));
    let cols = [m.x_axis, m.y_axis, m.z_axis];
    cols.iter()
        .all(|c| c.x.abs().max(c.y.abs()).max(c.z.abs()) > 0.9999)
}

/// Если поворот близок (< ~0.25°) к ортогональной ориентации (кратной 90°),
/// выравнивает матрицу в точные -1/0/+1 без накопленной тригонометрической погрешности.
pub fn snap_quat_orthogonal(q: Quat) -> Quat {
    let n = canonical_quat(q);
    let m = Mat3::from_quat(n);
    let cols = [m.x_axis, m.y_axis, m.z_axis];
    let is_close = cols
        .iter()
        .all(|c| c.x.abs().max(c.y.abs()).max(c.z.abs()) > 0.99998);
    if !is_close {
        return n;
    }

    let snap_axis = |v: Vec3| -> Vec3 {
        if v.x.abs() >= v.y.abs() && v.x.abs() >= v.z.abs() {
            Vec3::new(v.x.signum(), 0.0, 0.0)
        } else if v.y.abs() >= v.x.abs() && v.y.abs() >= v.z.abs() {
            Vec3::new(0.0, v.y.signum(), 0.0)
        } else {
            Vec3::new(0.0, 0.0, v.z.signum())
        }
    };
    let sx = snap_axis(cols[0]);
    let sy = snap_axis(cols[1]);
    let sz = sx.cross(sy);
    if sx == Vec3::X && sy == Vec3::Y && sz == Vec3::Z {
        return Quat::IDENTITY;
    }
    let snapped_m = Mat3::from_cols(sx, sy, sz);
    canonical_quat(Quat::from_mat3(&snapped_m))
}

/// Притягивает любой произвольный кватернион к ближайшей ортогональной ориентации (кратной 90°).
pub fn snap_quat_to_nearest_orthogonal(q: Quat) -> Quat {
    let n = canonical_quat(q);
    let m = Mat3::from_quat(n);
    let world_dirs = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ];

    let mut best_x = Vec3::X;
    let mut best_dx = f32::NEG_INFINITY;
    for &d in &world_dirs {
        let dp = m.x_axis.dot(d);
        if dp > best_dx {
            best_dx = dp;
            best_x = d;
        }
    }

    let mut best_y = Vec3::Y;
    let mut best_dy = f32::NEG_INFINITY;
    for &d in &world_dirs {
        if d.dot(best_x).abs() > 0.5 {
            continue;
        }
        let dp = m.y_axis.dot(d);
        if dp > best_dy {
            best_dy = dp;
            best_y = d;
        }
    }

    let best_z = best_x.cross(best_y);
    if best_x == Vec3::X && best_y == Vec3::Y && best_z == Vec3::Z {
        return Quat::IDENTITY;
    }
    let snapped_m = Mat3::from_cols(best_x, best_y, best_z);
    canonical_quat(Quat::from_mat3(&snapped_m))
}

#[inline]
pub fn quat_to_euler_deg(q: Quat) -> [f32; 3] {
    let (rx, ry, rz) = canonical_quat(q).to_euler(glam::EulerRot::XYZ);
    let norm_deg = |r: f32| -> f32 {
        let mut d = r.to_degrees().rem_euclid(360.0);
        if (d - 360.0).abs() < 0.05 || d.abs() < 0.05 {
            d = 0.0;
        }
        d
    };
    [norm_deg(rx), norm_deg(ry), norm_deg(rz)]
}

/// Выбирает ближайшую к `precision`-сетке вершину параллелепипеда, округляет её до сетки
/// и сдвигает центр `pos` так, чтобы размеры `scale` и угол `rot` остались неизменными.
pub fn snap_entity_nearest_vertex_to_grid(
    pos: Vec3,
    scale: Vec3,
    rot: Quat,
    precision: f32,
) -> Vec3 {
    if precision <= 0.0 {
        return pos;
    }
    let q = canonical_quat(rot);
    let half = scale * 0.5;
    let signs: [[f32; 3]; 8] = [
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ];

    let mut best_delta = Vec3::ZERO;
    let mut best_err_sq = f32::INFINITY;

    for s in signs {
        let local_c = Vec3::new(s[0] * half.x, s[1] * half.y, s[2] * half.z);
        let world_c = pos + q * local_c;
        let snapped_c = snap_vec3(world_c, precision);
        let delta = snapped_c - world_c;
        let err_sq = delta.length_squared();
        if err_sq < best_err_sq - 1e-10 {
            best_err_sq = err_sq;
            best_delta = delta;
        }
    }

    pos + best_delta
}

pub fn snap_points_nearest_vertex_to_grid(
    pos: Vec3,
    rot: Quat,
    local_verts: &[Vec3],
    precision: f32,
) -> Vec3 {
    if precision <= 0.0 || local_verts.is_empty() {
        return pos;
    }
    let q = canonical_quat(rot);
    let mut best_delta = Vec3::ZERO;
    let mut best_err_sq = f32::INFINITY;
    for &lv in local_verts {
        let world_c = pos + q * lv;
        let snapped_c = snap_vec3(world_c, precision);
        let delta = snapped_c - world_c;
        let err_sq = delta.length_squared();
        if err_sq < best_err_sq - 1e-10 {
            best_err_sq = err_sq;
            best_delta = delta;
        }
    }
    pos + best_delta
}

#[inline]
pub fn quantize_angle_deg(deg: f32, step_deg: f32) -> f32 {
    let step = step_deg.max(1.0);
    (deg / step).round() * step
}

/// Квантует вторую точку треугольника `p1` относительно первой `p0` в 2D-базисе плоскости:
/// угол стороны `p0 -> p1` строго кратен `angle_step_deg` (по умолчанию 1°),
/// а длина шага выравнивается по `dist_snap`. Возвращает `(p1, snapped_dist, angle_deg)`.
pub fn quantize_triangle_edge_p1(
    p0: glam::Vec2,
    cursor: glam::Vec2,
    dist_snap: f32,
    angle_step_deg: f32,
) -> (glam::Vec2, f32, f32) {
    let d = cursor - p0;
    let raw_len = d.length();
    if raw_len < 0.005 {
        return (
            p0 + glam::Vec2::new(dist_snap.max(0.05), 0.0),
            dist_snap.max(0.05),
            0.0,
        );
    }
    let raw_deg = d.y.atan2(d.x).to_degrees();
    let q_deg = quantize_angle_deg(raw_deg, angle_step_deg);
    let rad = q_deg.to_radians();
    let dir = glam::Vec2::new(rad.cos(), rad.sin());
    let proj_len = d.dot(dir).max(0.01);
    let snapped_len = if dist_snap > 0.0 {
        snap_value(proj_len, dist_snap).max(dist_snap.min(0.01))
    } else {
        proj_len
    };
    let final_len = snapped_len.max(0.01);
    let norm_deg = q_deg.rem_euclid(360.0);
    (p0 + dir * final_len, final_len, norm_deg)
}

/// Квантует третью вершину треугольника `p2` по заданному основанию `p0 -> p1` так, чтобы:
/// 1) углы лучей `p0 -> p2` и `p1 -> p2` относительно базиса плоскости были кратны `angle_step_deg` (1°);
/// 2) все 3 внутренних угла `(alpha, beta, gamma)` были целыми градусами >= 1° с суммой ровно 180°.
pub fn quantize_triangle_vertex_p2(
    p0: glam::Vec2,
    p1: glam::Vec2,
    cursor: glam::Vec2,
    angle_step_deg: f32,
) -> Option<(glam::Vec2, i32, i32, i32)> {
    let base = p1 - p0;
    if base.length() < 0.005 {
        return None;
    }
    let base_deg = base.y.atan2(base.x).to_degrees().round() as i32;
    let rev_base_deg = (base_deg + 180).rem_euclid(360);

    let d0 = cursor - p0;
    let d1 = cursor - p1;
    if d0.length() < 0.005 || d1.length() < 0.005 {
        return None;
    }

    let step = angle_step_deg.round().max(1.0) as i32;
    let a0_base = ((d0.y.atan2(d0.x).to_degrees() / step as f32).round() as i32) * step;
    let a1_base = ((d1.y.atan2(d1.x).to_degrees() / step as f32).round() as i32) * step;

    let mut best: Option<(f32, glam::Vec2, i32, i32, i32)> = None;
    for radius in 0..=18i32 {
        for k0 in -radius..=radius {
            let rem = radius - k0.abs();
            let k1_list = if rem == 0 { [0, 0] } else { [-rem, rem] };
            let count_k1 = if rem == 0 { 1 } else { 2 };
            for &k1 in &k1_list[..count_k1] {
                let deg0 = (a0_base + k0 * step).rem_euclid(360);
                let deg1 = (a1_base + k1 * step).rem_euclid(360);

                let r0 = (deg0 as f32).to_radians();
                let r1 = (deg1 as f32).to_radians();
                let dir0 = glam::Vec2::new(r0.cos(), r0.sin());
                let dir1 = glam::Vec2::new(r1.cos(), r1.sin());
                let det = dir1.perp_dot(dir0);
                if det.abs() < 0.015 {
                    continue;
                }
                let t0 = dir1.perp_dot(base) / det;
                let t1 = dir0.perp_dot(base) / det;
                if t0 <= 0.01 || t1 <= 0.01 {
                    continue;
                }
                let cand_p2 = p0 + dir0 * t0;
                if (cand_p2 - p0).perp_dot(p1 - p0).abs() < 1e-4 {
                    continue;
                }

                let mut inner0 = (deg0 - base_deg).rem_euclid(360);
                if inner0 > 180 {
                    inner0 = 360 - inner0;
                }
                let mut inner1 = (deg1 - rev_base_deg).rem_euclid(360);
                if inner1 > 180 {
                    inner1 = 360 - inner1;
                }
                let inner2 = 180 - inner0 - inner1;
                if inner0 < 1 || inner1 < 1 || inner2 < 1 {
                    continue;
                }
                let dist_sq = (cand_p2 - cursor).length_squared();
                if best.as_ref().map_or(true, |b| dist_sq < b.0) {
                    best = Some((dist_sq, cand_p2, inner0, inner1, inner2));
                }
            }
        }
        if best.is_some() && radius >= 2 {
            break;
        }
    }

    best.map(|(_, p2, a, b, c)| (p2, a, b, c))
}