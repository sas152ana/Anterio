use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use uuid::Uuid;

use crate::config::MAX_OBJECT_SPHERE_DIAMETER;
use crate::math::{
    box_fits_in_sphere, quat_is_identity, snap_bounds_to_grid_3d,
    snap_entity_nearest_vertex_to_grid, snap_vec3,
};
use crate::scene::{Entity, EntitySnapshot, Scene};
use crate::tools::cut_entity_by_convex_prism;

pub fn portal_by_2_points_fits_max_sphere(
    p1: Vec3,
    p2: Vec3,
    normal_hint: Vec3,
    basis_rot: Quat,
) -> bool {
    let is_id = quat_is_identity(basis_rot);
    let inv_q = basis_rot.inverse();
    let l_p1 = if is_id { p1 } else { inv_q * p1 };
    let l_p2 = if is_id { p2 } else { inv_q * p2 };
    let l_n = (if is_id { normal_hint } else { inv_q * normal_hint }).normalize_or_zero();

    let diff = (l_p2 - l_p1).abs();
    let mut norm_ax = if l_n.x.abs() >= l_n.y.abs() && l_n.x.abs() >= l_n.z.abs() {
        0usize
    } else if l_n.y.abs() >= l_n.x.abs() && l_n.y.abs() >= l_n.z.abs() {
        1usize
    } else {
        2usize
    };
    if diff.x >= 0.02 && diff.y >= 0.02 && diff.z >= 0.02 {
        norm_ax = if diff.x <= diff.y && diff.x <= diff.z {
            0
        } else if diff.y <= diff.x && diff.y <= diff.z {
            1
        } else {
            2
        };
    }
    let mut local_norm = Vec3::ZERO;
    local_norm[norm_ax] = if l_n[norm_ax] >= 0.0 { 1.0 } else { -1.0 };
    let mut scale = diff;
    scale[norm_ax] = 0.01;
    let mut local_pos = (l_p1 + l_p2) * 0.5;
    if diff[norm_ax] < 0.015 {
        local_pos[norm_ax] += local_norm[norm_ax] * 0.005;
    }
    let clean_scale = if is_id {
        snap_bounds_to_grid_3d(local_pos, scale, 0.01).1
    } else {
        snap_vec3(scale, 0.01).max(Vec3::splat(0.01))
    };
    box_fits_in_sphere(clean_scale, MAX_OBJECT_SPHERE_DIAMETER)
}

/// Возвращает ортонормированный базис портала: `(right, up, normal)`.
/// `normal` направлена наружу в сторону входа (откуда подходит игрок).
#[inline]
pub fn portal_axes(portal: &Entity) -> (Vec3, Vec3, Vec3) {
    let normal = portal.portal_normal_vec3();
    let up = portal.portal_up_vec3();
    let right = up.cross(normal).normalize_or_zero();
    (right, up, normal)
}

#[inline]
pub fn portal_half_extents(portal: &Entity) -> (f32, f32, f32) {
    let (right, up, normal) = portal_axes(portal);
    let (lr, lu, ln) = if portal.is_identity_rot() {
        (right, up, normal)
    } else {
        let inv_q = portal.rot_quat().inverse();
        (inv_q * right, inv_q * up, inv_q * normal)
    };
    let hw = (portal.scale.x * lr.x.abs()
        + portal.scale.y * lr.y.abs()
        + portal.scale.z * lr.z.abs())
        * 0.5;
    let hh = (portal.scale.x * lu.x.abs()
        + portal.scale.y * lu.y.abs()
        + portal.scale.z * lu.z.abs())
        * 0.5;
    let hd = (portal.scale.x * ln.x.abs()
        + portal.scale.y * ln.y.abs()
        + portal.scale.z * ln.z.abs())
        * 0.5;
    (hw, hh, hd)
}

#[inline]
pub fn portal_quad_corners(portal: &Entity) -> [Vec3; 4] {
    let (right, up, _) = portal_axes(portal);
    let (hw, hh, _) = portal_half_extents(portal);
    let rx = right * hw;
    let uy = up * hh;
    [
        portal.pos - rx - uy,
        portal.pos + rx - uy,
        portal.pos + rx + uy,
        portal.pos - rx + uy,
    ]
}

/// Строит матрицу жёсткого преобразования M_{A -> B} из пространства входного портала `src`
/// в пространство выходного портала `dst`:
///   - позиция `src.pos` переходит в `dst.pos`
///   - входное направление `-src.normal` переходит в выходное `+dst.normal`
///   - `src.up` переходит в `dst.up`
///   - `src.right` переходит в `-dst.right` (поворот на 180° вокруг локальной оси Up)
pub fn compute_portal_transform(src: &Entity, dst: &Entity) -> Mat4 {
    let (r_a, u_a, n_a) = portal_axes(src);
    let (r_b, u_b, n_b) = portal_axes(dst);

    let basis_a = Mat3::from_cols(r_a, u_a, n_a);
    let basis_b = Mat3::from_cols(r_b, u_b, n_b);
    let rot_180_y = Mat3::from_cols(Vec3::NEG_X, Vec3::Y, Vec3::NEG_Z);

    let rot_mat = basis_b * rot_180_y * basis_a.transpose();
    Mat4::from_translation(dst.pos) * Mat4::from_mat3(rot_mat) * Mat4::from_translation(-src.pos)
}

#[inline]
pub fn direction_to_yaw_pitch(dir: Vec3) -> (f32, f32) {
    let d = dir.normalize_or_zero();
    let pitch = d.y.clamp(-0.9999, 0.9999).asin().to_degrees().clamp(-89.0, 89.0);
    let yaw = d.z.atan2(d.x).to_degrees();
    (yaw, pitch)
}

/// Трансформирует позицию и базис камеры при переходе через портал `src -> dst`.
/// Возвращает `(new_pos, new_front, new_up, new_yaw, new_pitch)`.
pub fn transform_camera_through_portal(
    src: &Entity,
    dst: &Entity,
    pos: Vec3,
    front: Vec3,
    up: Vec3,
) -> (Vec3, Vec3, Vec3, f32, f32) {
    let m = compute_portal_transform(src, dst);
    let new_pos = (m * pos.extend(1.0)).truncate();
    let new_front = m.transform_vector3(front).normalize_or_zero();
    let new_up = m.transform_vector3(up).normalize_or_zero();
    let (yaw, pitch) = direction_to_yaw_pitch(new_front);
    (new_pos, new_front, new_up, yaw, pitch)
}

#[derive(Debug, Clone)]
pub struct PlayerPortalCrossing {
    pub dst_subspace: u8,
    pub transform: Mat4,
    pub src_clip_plane: Vec4,
    pub dst_clip_plane: Vec4,
    pub cloned_eye_pos: Vec3,
}

/// Определяет все порталы в `player_subspace`, плоскость и апертуру которых пересекает тело игрока,
/// и возвращает матрицы и плоскости отсечения для бесшовного рендеринга по обе стороны портала.
pub fn find_player_portal_crossings(
    eye_pos: Vec3,
    feet_y: f32,
    player_subspace: u8,
    entities: &[Entity],
) -> Vec<PlayerPortalCrossing> {
    let mut out = Vec::new();
    let sub = player_subspace.min(9);
    let p_min_y = feet_y - 0.08;
    let p_max_y = eye_pos.y + 0.35;
    let body_center = Vec3::new(eye_pos.x, (p_min_y + p_max_y) * 0.5, eye_pos.z);
    let body_half = Vec3::new(0.65, ((p_max_y - p_min_y) * 0.5).max(0.25), 0.65);

    for src in entities {
        if !src.is_portal || src.subspace != sub {
            continue;
        }
        let Some(ref dst_uid) = src.portal_target_uid else {
            continue;
        };
        let Some(dst) = find_portal_by_uid(entities, dst_uid) else {
            continue;
        };

        let (right, up, raw_n) = portal_axes(src);
        let (hw, hh, _) = portal_half_extents(src);
        let d_eye = (eye_pos - src.pos).dot(raw_n);
        if !src.portal_bidirectional && d_eye < -0.05 {
            continue;
        }

        let r_u = right.x.abs() * body_half.x
            + right.y.abs() * body_half.y
            + right.z.abs() * body_half.z;
        let r_v = up.x.abs() * body_half.x
            + up.y.abs() * body_half.y
            + up.z.abs() * body_half.z;
        let r_n = raw_n.x.abs() * body_half.x
            + raw_n.y.abs() * body_half.y
            + raw_n.z.abs() * body_half.z;

        let rel = body_center - src.pos;
        if rel.dot(right).abs() > hw + r_u || rel.dot(up).abs() > hh + r_v {
            continue;
        }
        if rel.dot(raw_n).abs() > r_n + 0.05 {
            continue;
        }

        let s = if src.portal_bidirectional && d_eye < 0.0 {
            -1.0f32
        } else {
            1.0f32
        };
        let n_src = raw_n * s;
        let src_clip_plane = Vec4::new(n_src.x, n_src.y, n_src.z, -n_src.dot(src.pos) + 0.001);
        let n_dst = dst.portal_normal_vec3() * s;
        let dst_clip_plane = Vec4::new(n_dst.x, n_dst.y, n_dst.z, -n_dst.dot(dst.pos) + 0.001);
        let transform = compute_portal_transform(src, dst);
        let cloned_eye_pos = (transform * eye_pos.extend(1.0)).truncate();

        out.push(PlayerPortalCrossing {
            dst_subspace: dst.subspace,
            transform,
            src_clip_plane,
            dst_clip_plane,
            cloned_eye_pos,
        });
    }
    out
}

pub fn find_portal_by_uid<'a>(entities: &'a [Entity], uid: &str) -> Option<&'a Entity> {
    entities.iter().find(|e| e.is_portal && e.uid == uid)
}

/// Проверяет, пересекает ли отрезок `[prev_pos -> curr_pos]` какой-либо связанный портал в `src_subspace`
/// с лицевой стороны (`portal_normal`) вглубь. Возвращает `(src_idx, dst_idx, hit_point)`.
pub fn check_portal_crossing(
    prev_pos: Vec3,
    curr_pos: Vec3,
    src_subspace: u8,
    entities: &[Entity],
) -> Option<(usize, usize, Vec3)> {
    let move_vec = curr_pos - prev_pos;
    if move_vec.length_squared() < 1e-10 {
        return None;
    }

    let mut best_t = f32::INFINITY;
    let mut best_pair = None;

    for (src_idx, ent) in entities.iter().enumerate() {
        if !ent.is_portal || ent.subspace != src_subspace {
            continue;
        }
        let Some(ref target_uid) = ent.portal_target_uid else {
            continue;
        };
        let Some(dst_idx) = entities.iter().position(|d| d.is_portal && &d.uid == target_uid) else {
            continue;
        };

        let (right, up, normal) = portal_axes(ent);
        let vn = move_vec.dot(normal);
        if vn.abs() <= 1e-6 {
            continue;
        }

        let eff_normal = if vn < 0.0 {
            normal
        } else if ent.portal_bidirectional {
            -normal
        } else {
            continue;
        };

        let d0 = (prev_pos - ent.pos).dot(eff_normal);
        let d1 = (curr_pos - ent.pos).dot(eff_normal);
        if d0 < -0.0002 || d1 >= 0.0 {
            continue;
        }

        let denom = d0 - d1;
        let t = if denom.abs() > 1e-7 {
            (d0 / denom).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let hit = prev_pos + move_vec * t;
        let rel = hit - ent.pos;
        let (hw, hh, _) = portal_half_extents(ent);

        if rel.dot(right).abs() <= hw + 0.08 && rel.dot(up).abs() <= hh + 0.08 {
            if t < best_t {
                best_t = t;
                best_pair = Some((src_idx, dst_idx, hit));
            }
        }
    }

    best_pair
}

/// Проверяет, является ли портал горизонтальным проёмом на уровне глобального пола (y ≈ 0).
#[inline]
pub fn is_ground_level_portal(ent: &Entity) -> bool {
    if !ent.is_portal {
        return false;
    }
    let n = ent.portal_normal_vec3();
    if n.y.abs() <= 0.7 {
        return false;
    }
    let (mn, mx) = ent.get_aabb();
    mn.y <= 0.35 && mx.y >= -0.35
}

/// Проверяет, лежит ли твёрдый объект строго позади открытого входа в портал `subspace`
/// (чтобы задняя стенка небольшой будки или тонкая плита строго под напольным порталом
/// не блокировали вход игрока до пересечения плоскости портала).
pub fn is_blocked_only_behind_portal(
    eye_pos: Vec3,
    feet_y: f32,
    b_min: Vec3,
    b_max: Vec3,
    subspace: u8,
    entities: &[Entity],
) -> bool {
    let b_center = (b_min + b_max) * 0.5;
    for ent in entities {
        if !ent.is_portal || ent.subspace != subspace || ent.portal_target_uid.is_none() {
            continue;
        }
        let (right, up, raw_normal) = portal_axes(ent);
        let raw_d_eye = (eye_pos - ent.pos).dot(raw_normal);
        let normal = if ent.portal_bidirectional && raw_d_eye < 0.0 {
            -raw_normal
        } else {
            raw_normal
        };
        let d_eye = (eye_pos - ent.pos).dot(normal);
        if normal.y.abs() > 0.7 {
            let feet_pos = Vec3::new(eye_pos.x, feet_y, eye_pos.z);
            let d_feet = (feet_pos - ent.pos).dot(normal);
            if d_eye < -0.05 || d_feet > 0.45 {
                continue;
            }
        } else if d_eye < -0.05 || d_eye > 0.45 {
            continue;
        }
        let (hw, hh, _) = portal_half_extents(ent);
        let rel_eye = eye_pos - ent.pos;
        if rel_eye.dot(right).abs() > hw + 0.25 || rel_eye.dot(up).abs() > hh + 0.25 {
            continue;
        }
        let d_box_center = (b_center - ent.pos).dot(normal);
        if d_box_center < -0.01 {
            let max_proj = (b_max.x - ent.pos.x) * normal.x.max(0.0)
                + (b_min.x - ent.pos.x) * normal.x.min(0.0)
                + (b_max.y - ent.pos.y) * normal.y.max(0.0)
                + (b_min.y - ent.pos.y) * normal.y.min(0.0)
                + (b_max.z - ent.pos.z) * normal.z.max(0.0)
                + (b_min.z - ent.pos.z) * normal.z.min(0.0);
            if max_proj <= 0.005 {
                let rel_box = b_center - ent.pos;
                if rel_box.dot(right).abs() <= hw + 0.35 && rel_box.dot(up).abs() <= hh + 0.35 {
                    return true;
                }
            }
        }
    }
    false
}

/// Находит окружающие или несущие вход `portal_a` стены в `src_sub`, копирует их в `dst_sub`
/// вокруг `portal_b` (вырезая проём под `portal_b`, если копия перекрывает портал)
/// без жёсткой привязки к порталу (`group_id = None`), чтобы их можно было удалить отдельно.
pub fn clone_surrounding_walls_for_portal(
    scene: &mut Scene,
    portal_a: &Entity,
    portal_b: &Entity,
) -> Vec<Entity> {
    let src_sub = portal_a.subspace.min(9);
    let dst_sub = portal_b.subspace.min(9);
    if src_sub == dst_sub {
        return Vec::new();
    }

    let (r_a, u_a, n_a) = portal_axes(portal_a);
    let (hw_a, hh_a, hd_a) = portal_half_extents(portal_a);
    let (r_b, u_b, _) = portal_axes(portal_b);
    let (hw_b, hh_b, _) = portal_half_extents(portal_b);

    let cut_planes = [
        (portal_b.pos - r_b * hw_b, -r_b),
        (portal_b.pos + r_b * hw_b, r_b),
        (portal_b.pos - u_b * hh_b, -u_b),
        (portal_b.pos + u_b * hh_b, u_b),
    ];

    let mut candidate_walls: Vec<Entity> = Vec::new();
    for ent in &scene.entities {
        if ent.subspace != src_sub || ent.is_portal || ent.is_hole || ent.is_animating || ent.density < 0.5 {
            continue;
        }
        let verts = ent.get_world_vertices();
        let mut min_u = f32::INFINITY;
        let mut max_u = f32::NEG_INFINITY;
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        let mut min_n = f32::INFINITY;
        let mut max_n = f32::NEG_INFINITY;
        for v in verts {
            let rel = v - portal_a.pos;
            let lu = rel.dot(r_a);
            let lv = rel.dot(u_a);
            let ln = rel.dot(n_a);
            min_u = min_u.min(lu);
            max_u = max_u.max(lu);
            min_v = min_v.min(lv);
            max_v = max_v.max(lv);
            min_n = min_n.min(ln);
            max_n = max_n.max(ln);
        }

        // Стена/перемычка должна лежать в плоскости портала (толщина вдоль нормали портала ограничена, не глубокий пол/перпендикулярная стена)
        let n_span = max_n - min_n;
        if n_span > 0.85 || max_n < -0.35 - hd_a || min_n > 0.35 + hd_a {
            continue;
        }
        // Не копируем перпендикулярные гигантские плиты пола для вертикальных порталов
        if n_a.y.abs() < 0.5 && ent.scale.y < 0.35 && ent.scale.x.max(ent.scale.z) > 2.5 && max_v <= -hh_a + 0.02 {
            // Горизонтальная тонкая полоса ровно под порталом (пол комнаты, а не стена)
            if (max_n - min_n) > 0.30 {
                continue;
            }
        }

        let pad_uv = 0.08f32;
        if max_u < -hw_a - pad_uv || min_u > hw_a + pad_uv || max_v < -hh_a - pad_uv || min_v > hh_a + pad_uv {
            continue;
        }
        let ov_u = max_u.min(hw_a) - min_u.max(-hw_a);
        let ov_v = max_v.min(hh_a) - min_v.max(-hh_a);
        if ov_u < 0.04 && ov_v < 0.04 {
            continue;
        }

        candidate_walls.push(ent.clone());
    }

    if candidate_walls.is_empty() {
        return Vec::new();
    }

    let existing_dst: Vec<(Vec3, Vec3)> = scene
        .entities
        .iter()
        .filter(|e| e.subspace == dst_sub && !e.is_portal && !e.is_hole)
        .map(|e| e.get_aabb())
        .collect();

    let mut cloned_walls = Vec::new();
    for src_w in candidate_walls {
        let mut copy_ent = src_w.clone();
        copy_ent.uid = Uuid::new_v4().simple().to_string();
        copy_ent.subspace = dst_sub;
        copy_ent.group_id = None;
        copy_ent.group_history.clear();
        copy_ent.is_door = false;
        copy_ent.hinge_edge = -1;
        copy_ent.slide_dir = [0.0, 0.0, 0.0];

        let pieces = if let Some(frags) = cut_entity_by_convex_prism(&copy_ent, &cut_planes) {
            frags
        } else {
            vec![copy_ent]
        };

        for mut piece in pieces {
            piece.uid = Uuid::new_v4().simple().to_string();
            piece.subspace = dst_sub;
            piece.group_id = None;
            piece.group_history.clear();
            let (pmn, pmx) = piece.get_aabb();
            let already_exists = existing_dst.iter().any(|(emn, emx)| {
                (emn.x - pmn.x).abs() < 0.02
                    && (emn.y - pmn.y).abs() < 0.02
                    && (emn.z - pmn.z).abs() < 0.02
                    && (emx.x - pmx.x).abs() < 0.02
                    && (emx.y - pmx.y).abs() < 0.02
                    && (emx.z - pmx.z).abs() < 0.02
            });
            if !already_exists {
                scene.entities.push(piece.clone());
                cloned_walls.push(piece);
            }
        }
    }

    if !cloned_walls.is_empty() {
        scene.rebuild_spatial_grid();
    }
    cloned_walls
}

pub fn create_4d_portal_pair_with_walls_oriented(
    scene: &mut Scene,
    p1: Vec3,
    p2: Vec3,
    normal_hint: Vec3,
    basis_rot: Quat,
    target_subspace: u8,
    viewer_pos: Option<Vec3>,
) -> Option<(Entity, Entity, Vec<Entity>)> {
    let (mut portal_a, mut portal_b) =
        create_4d_portal_pair_oriented(scene, p1, p2, normal_hint, basis_rot, target_subspace)?;

    if let Some(vp) = viewer_pos {
        let p_norm = portal_a.portal_normal_vec3();
        if (vp - portal_a.pos).dot(p_norm) < 0.0 {
            portal_a.portal_normal = (-p_norm).to_array();
            portal_b.portal_normal = p_norm.to_array();
            if let Some(sa) = scene.get_entity_by_uid_mut(&portal_a.uid) {
                sa.portal_normal = portal_a.portal_normal;
            }
            if let Some(sb) = scene.get_entity_by_uid_mut(&portal_b.uid) {
                sb.portal_normal = portal_b.portal_normal;
            }
            if let Some(last_act) = scene.undo_stack.undo_stack.last_mut() {
                for snap_e in &mut last_act.added {
                    if snap_e.uid == portal_a.uid {
                        snap_e.portal_normal = portal_a.portal_normal;
                    } else if snap_e.uid == portal_b.uid {
                        snap_e.portal_normal = portal_b.portal_normal;
                    }
                }
            }
        }
    }

    let cloned_walls = clone_surrounding_walls_for_portal(scene, &portal_a, &portal_b);
    if !cloned_walls.is_empty() {
        if let Some(last_act) = scene.undo_stack.undo_stack.last_mut() {
            for w in &cloned_walls {
                last_act.added.push(w.to_snapshot());
            }
        }
    }

    Some((portal_a, portal_b, cloned_walls))
}

pub fn create_4d_portal_pair_oriented(
    scene: &mut Scene,
    p1: Vec3,
    p2: Vec3,
    normal_hint: Vec3,
    basis_rot: Quat,
    target_subspace: u8,
) -> Option<(Entity, Entity)> {
    let is_id = quat_is_identity(basis_rot);
    let inv_q = basis_rot.inverse();
    let l_p1 = if is_id { p1 } else { inv_q * p1 };
    let l_p2 = if is_id { p2 } else { inv_q * p2 };
    let l_n = (if is_id { normal_hint } else { inv_q * normal_hint }).normalize_or_zero();

    let diff = (l_p2 - l_p1).abs();
    let mut norm_ax = if l_n.x.abs() >= l_n.y.abs() && l_n.x.abs() >= l_n.z.abs() {
        0usize
    } else if l_n.y.abs() >= l_n.x.abs() && l_n.y.abs() >= l_n.z.abs() {
        1usize
    } else {
        2usize
    };

    if diff.x >= 0.02 && diff.y >= 0.02 && diff.z >= 0.02 {
        norm_ax = if diff.x <= diff.y && diff.x <= diff.z {
            0
        } else if diff.y <= diff.x && diff.y <= diff.z {
            1
        } else {
            2
        };
    }

    let u_ax = (norm_ax + 1) % 3;
    let v_ax = (norm_ax + 2) % 3;
    if diff[u_ax] < 0.05 || diff[v_ax] < 0.05 {
        return None;
    }

    let mut local_norm = Vec3::ZERO;
    local_norm[norm_ax] = if l_n[norm_ax] >= 0.0 { 1.0 } else { -1.0 };

    let mut scale = diff;
    scale[norm_ax] = 0.01;
    let mut local_pos = (l_p1 + l_p2) * 0.5;
    if diff[norm_ax] < 0.015 {
        local_pos[norm_ax] += local_norm[norm_ax] * 0.005;
    }

    let (clean_pos, clean_scale) = if is_id {
        snap_bounds_to_grid_3d(local_pos, scale, 0.01)
    } else {
        let cs = snap_vec3(scale, 0.01).max(Vec3::splat(0.01));
        (basis_rot * local_pos, cs)
    };
    if !box_fits_in_sphere(clean_scale, MAX_OBJECT_SPHERE_DIAMETER) {
        return None;
    }
    let world_norm = if is_id {
        local_norm
    } else {
        (basis_rot * local_norm).normalize_or_zero()
    };
    let local_up = if norm_ax == 1 {
        Vec3::NEG_Z
    } else {
        Vec3::Y
    };
    let world_up = if is_id {
        local_up
    } else {
        (basis_rot * local_up).normalize_or_zero()
    };

    let src_sub = scene.active_subspace.min(9);
    let dst_sub = if target_subspace.min(9) == src_sub {
        (src_sub + 1) % 10
    } else {
        target_subspace.min(9)
    };

    let mut portal_a = Entity::new(Vec3::ZERO, clean_scale);
    portal_a.pos = clean_pos;
    portal_a.scale = clean_scale;
    if !is_id {
        portal_a.set_rot_quat(basis_rot);
    }
    portal_a.subspace = src_sub;
    portal_a.is_portal = true;
    portal_a.portal_target_subspace = dst_sub;
    portal_a.density = 0.0;
    portal_a.faces_colors = [[0.15, 0.75, 1.0, 0.45, 0.0, 0.0]; 6];
    portal_a.portal_normal = world_norm.to_array();
    portal_a.portal_up = world_up.to_array();
    portal_a.portal_bidirectional = false;
    portal_a.portal_is_primary = true;

    let mut portal_b = portal_a.clone();
    portal_b.uid = Uuid::new_v4().simple().to_string();
    portal_b.subspace = dst_sub;
    portal_b.portal_target_subspace = src_sub;
    portal_b.portal_normal = (-world_norm).to_array();
    portal_b.portal_is_primary = false;

    portal_a.portal_target_uid = Some(portal_b.uid.clone());
    portal_b.portal_target_uid = Some(portal_a.uid.clone());

    scene.entities.push(portal_a.clone());
    scene.entities.push(portal_b.clone());
    scene.push_transaction(&[portal_a.clone(), portal_b.clone()], &[], &[]);
    scene.rebuild_spatial_grid();

    Some((portal_a, portal_b))
}

/// Возвращает индексы пары `(primary_idx, secondary_idx)` для 4D-портала по UID любого из экземпляров.
pub fn resolve_portal_pair_indices(entities: &[Entity], any_uid: &str) -> Option<(usize, usize)> {
    let idx_a = entities.iter().position(|e| e.is_portal && e.uid == any_uid)?;
    let target_uid = entities[idx_a].portal_target_uid.as_deref()?;
    let idx_b = entities.iter().position(|e| e.is_portal && e.uid == target_uid)?;
    if entities[idx_a].portal_is_primary && !entities[idx_b].portal_is_primary {
        Some((idx_a, idx_b))
    } else if !entities[idx_a].portal_is_primary && entities[idx_b].portal_is_primary {
        Some((idx_b, idx_a))
    } else {
        Some((idx_a, idx_b))
    }
}

/// Гарантирует, что у портала (например, из старого сохранения) есть парный экземпляр в соседнем измерении.
pub fn ensure_portal_pair_linked(scene: &mut Scene, uid: &str) -> Option<(Entity, Entity)> {
    if let Some((ia, ib)) = resolve_portal_pair_indices(&scene.entities, uid) {
        return Some((scene.entities[ia].clone(), scene.entities[ib].clone()));
    }
    let src_idx = scene.entities.iter().position(|e| e.is_portal && e.uid == uid)?;
    let src_sub = scene.entities[src_idx].subspace.min(9);
    let mut dst_sub = scene.entities[src_idx].portal_target_subspace.min(9);
    if dst_sub == src_sub {
        dst_sub = (src_sub + 1) % 10;
    }
    create_linked_partner_portal(scene, uid, dst_sub)
}

/// Гарантирует, что любой непарный портал получит парный экземпляр
/// (в том же подпространстве в 1 м сбоку, если `portal_target_subspace == subspace`, либо в `portal_target_subspace`).
pub fn ensure_unlinked_portal_has_partner(scene: &mut Scene, uid: &str) -> Option<(Entity, Entity)> {
    if resolve_portal_pair_indices(&scene.entities, uid).is_some() {
        return None;
    }
    let src_idx = scene.entities.iter().position(|e| e.is_portal && e.uid == uid)?;
    let dst_sub = scene.entities[src_idx].portal_target_subspace.min(9);
    create_linked_partner_portal(scene, uid, dst_sub)
}

/// Восстанавливает вырезанную половину локального портала из буфера обмена и связывает её с оставшимся партнёром.
pub fn restore_cut_portal_partner(
    scene: &mut Scene,
    cut_snapshot: &EntitySnapshot,
    remaining_partner_uid: &str,
) -> Option<(Entity, Entity)> {
    let rem_idx = scene
        .entities
        .iter()
        .position(|e| e.is_portal && e.uid == remaining_partner_uid)?;
    if let Some(ref cur_t) = scene.entities[rem_idx].portal_target_uid {
        if scene.entities.iter().any(|e| e.is_portal && &e.uid == cur_t) {
            return None;
        }
    }

    let before_rem = scene.entities[rem_idx].to_snapshot();
    let rem_sub = scene.entities[rem_idx].subspace.min(9);
    let (rem_right, _, _) = portal_axes(&scene.entities[rem_idx]);
    let (rem_hw, _, _) = portal_half_extents(&scene.entities[rem_idx]);
    let rem_pos = scene.entities[rem_idx].pos;
    let rem_is_primary = scene.entities[rem_idx].portal_is_primary;

    let mut restored = Entity::from_snapshot(cut_snapshot);
    if scene.entities.iter().any(|e| e.uid == restored.uid) {
        restored.uid = Uuid::new_v4().simple().to_string();
    }
    restored.is_portal = true;
    restored.subspace = rem_sub;
    restored.portal_target_subspace = rem_sub;
    restored.portal_target_uid = Some(remaining_partner_uid.to_string());
    restored.portal_is_primary = !rem_is_primary;
    if (restored.pos - rem_pos).length() < 0.20 {
        restored.pos = rem_pos + rem_right * (rem_hw * 2.0 + 1.0);
    }

    scene.entities[rem_idx].portal_target_uid = Some(restored.uid.clone());
    scene.entities[rem_idx].portal_target_subspace = rem_sub;
    let after_rem = scene.entities[rem_idx].to_snapshot();
    let rem_updated = scene.entities[rem_idx].clone();

    scene.entities.push(restored.clone());
    scene.push_transaction(
        &[restored.clone()],
        &[],
        &[(remaining_partner_uid.to_string(), before_rem, after_rem)],
    );
    scene.rebuild_spatial_grid();
    Some((rem_updated, restored))
}

/// Переводит связанный портал в режим локального телепорта внутри одного подпространства `same_sub`,
/// сдвигая вторую (оранжевую) часть на 1 метр вбок вдоль плоскости портала.
pub fn convert_portal_to_same_subspace(scene: &mut Scene, any_uid: &str, same_sub: u8) -> bool {
    let Some((pri_idx, sec_idx)) = resolve_portal_pair_indices(&scene.entities, any_uid) else {
        return false;
    };
    let target_sub = same_sub.min(9);
    let was_same = scene.entities[pri_idx].subspace.min(9) == scene.entities[sec_idx].subspace.min(9);
    if was_same {
        return set_portal_subspace_both(scene, any_uid, target_sub);
    }

    let before_pri = scene.entities[pri_idx].to_snapshot();
    let before_sec = scene.entities[sec_idx].to_snapshot();
    let pri_uid = scene.entities[pri_idx].uid.clone();
    let sec_uid = scene.entities[sec_idx].uid.clone();

    let (right, _, _) = portal_axes(&scene.entities[pri_idx]);
    let pri_pos = scene.entities[pri_idx].pos;
    let sec_scale = scene.entities[sec_idx].scale;
    let sec_is_id = scene.entities[sec_idx].is_identity_rot();
    let sec_rot = scene.entities[sec_idx].rot_quat();
    let offset_pos = pri_pos + right * 1.0;
    let (clean_sec_pos, clean_sec_scale) = if sec_is_id {
        snap_bounds_to_grid_3d(offset_pos, sec_scale, 0.01)
    } else {
        (
            snap_entity_nearest_vertex_to_grid(offset_pos, sec_scale, sec_rot, 0.01),
            snap_vec3(sec_scale, 0.01).max(Vec3::splat(0.01)),
        )
    };

    scene.entities[pri_idx].portal_is_primary = true;
    scene.entities[sec_idx].portal_is_primary = false;
    scene.entities[pri_idx].subspace = target_sub;
    scene.entities[pri_idx].portal_target_subspace = target_sub;
    scene.entities[sec_idx].subspace = target_sub;
    scene.entities[sec_idx].portal_target_subspace = target_sub;
    scene.entities[sec_idx].pos = clean_sec_pos;
    scene.entities[sec_idx].scale = clean_sec_scale;

    let after_pri = scene.entities[pri_idx].to_snapshot();
    let after_sec = scene.entities[sec_idx].to_snapshot();
    scene.push_transaction(
        &[],
        &[],
        &[(pri_uid, before_pri, after_pri), (sec_uid, before_sec, after_sec)],
    );
    scene.rebuild_spatial_grid();
    true
}

/// Меняет подпространство обеих частей локального (одномирного) портала на `new_sub`.
pub fn set_portal_subspace_both(scene: &mut Scene, any_uid: &str, new_sub: u8) -> bool {
    let Some((pri_idx, sec_idx)) = resolve_portal_pair_indices(&scene.entities, any_uid) else {
        return false;
    };
    let target_sub = new_sub.min(9);
    let before_pri = scene.entities[pri_idx].to_snapshot();
    let before_sec = scene.entities[sec_idx].to_snapshot();
    let pri_uid = scene.entities[pri_idx].uid.clone();
    let sec_uid = scene.entities[sec_idx].uid.clone();

    scene.entities[pri_idx].subspace = target_sub;
    scene.entities[pri_idx].portal_target_subspace = target_sub;
    scene.entities[sec_idx].subspace = target_sub;
    scene.entities[sec_idx].portal_target_subspace = target_sub;

    let after_pri = scene.entities[pri_idx].to_snapshot();
    let after_sec = scene.entities[sec_idx].to_snapshot();
    scene.push_transaction(
        &[],
        &[],
        &[(pri_uid, before_pri, after_pri), (sec_uid, before_sec, after_sec)],
    );
    scene.rebuild_spatial_grid();
    true
}

/// Превращает локальный портал (из двух частей в одном подпространстве) обратно в два независимых
/// межпространственных портала: для каждой части создаётся парный портал в соседнем подпространстве на тех же координатах.
pub fn split_same_subspace_portal_to_interdimensional(scene: &mut Scene, any_uid: &str) -> bool {
    let Some((pri_idx, sec_idx)) = resolve_portal_pair_indices(&scene.entities, any_uid) else {
        return false;
    };
    let src_sub = scene.entities[pri_idx].subspace.min(9);
    if scene.entities[sec_idx].subspace.min(9) != src_sub {
        return false;
    }

    let dst_sub = (src_sub + 1) % 10;
    let before_pri = scene.entities[pri_idx].to_snapshot();
    let before_sec = scene.entities[sec_idx].to_snapshot();
    let pri_uid = scene.entities[pri_idx].uid.clone();
    let sec_uid = scene.entities[sec_idx].uid.clone();

    let mut pri_partner = scene.entities[pri_idx].clone();
    pri_partner.uid = Uuid::new_v4().simple().to_string();
    pri_partner.subspace = dst_sub;
    pri_partner.portal_target_subspace = src_sub;
    pri_partner.portal_target_uid = Some(pri_uid.clone());
    pri_partner.portal_normal = (-scene.entities[pri_idx].portal_normal_vec3()).to_array();
    pri_partner.portal_is_primary = false;

    let mut sec_partner = scene.entities[sec_idx].clone();
    sec_partner.uid = Uuid::new_v4().simple().to_string();
    sec_partner.subspace = dst_sub;
    sec_partner.portal_target_subspace = src_sub;
    sec_partner.portal_target_uid = Some(sec_uid.clone());
    sec_partner.portal_normal = (-scene.entities[sec_idx].portal_normal_vec3()).to_array();
    sec_partner.portal_is_primary = false;

    scene.entities[pri_idx].portal_is_primary = true;
    scene.entities[pri_idx].portal_target_subspace = dst_sub;
    scene.entities[pri_idx].portal_target_uid = Some(pri_partner.uid.clone());

    scene.entities[sec_idx].portal_is_primary = true;
    scene.entities[sec_idx].portal_target_subspace = dst_sub;
    scene.entities[sec_idx].portal_target_uid = Some(sec_partner.uid.clone());

    let after_pri = scene.entities[pri_idx].to_snapshot();
    let after_sec = scene.entities[sec_idx].to_snapshot();

    scene.entities.push(pri_partner.clone());
    scene.entities.push(sec_partner.clone());
    scene.push_transaction(
        &[pri_partner, sec_partner],
        &[],
        &[(pri_uid, before_pri, after_pri), (sec_uid, before_sec, after_sec)],
    );
    scene.rebuild_spatial_grid();
    true
}

/// Устанавливает подпространство для "Откуда" (`is_from == true`) или "Куда" (`is_from == false`).
/// Если выбранное измерение совпадает с противоположным концом портала, переводит портал в одноподпространственный режим.
pub fn set_portal_endpoint(scene: &mut Scene, any_uid: &str, is_from: bool, new_sub: u8) -> bool {
    let Some((pri_idx, sec_idx)) = resolve_portal_pair_indices(&scene.entities, any_uid) else {
        return false;
    };
    let target_sub = new_sub.min(9);
    let cur_from = scene.entities[pri_idx].subspace.min(9);
    let cur_to = scene.entities[sec_idx].subspace.min(9);

    if cur_from == cur_to {
        return set_portal_subspace_both(scene, any_uid, target_sub);
    }
    if (is_from && target_sub == cur_from) || (!is_from && target_sub == cur_to) {
        return true;
    }
    if (is_from && target_sub == cur_to) || (!is_from && target_sub == cur_from) {
        return convert_portal_to_same_subspace(scene, any_uid, target_sub);
    }

    let before_pri = scene.entities[pri_idx].to_snapshot();
    let before_sec = scene.entities[sec_idx].to_snapshot();
    let pri_uid = scene.entities[pri_idx].uid.clone();
    let sec_uid = scene.entities[sec_idx].uid.clone();

    scene.entities[pri_idx].portal_is_primary = true;
    scene.entities[sec_idx].portal_is_primary = false;

    if is_from {
        scene.entities[pri_idx].subspace = target_sub;
        scene.entities[sec_idx].portal_target_subspace = target_sub;
    } else {
        scene.entities[sec_idx].subspace = target_sub;
        scene.entities[pri_idx].portal_target_subspace = target_sub;
    }

    let after_pri = scene.entities[pri_idx].to_snapshot();
    let after_sec = scene.entities[sec_idx].to_snapshot();
    scene.push_transaction(
        &[],
        &[],
        &[(pri_uid, before_pri, after_pri), (sec_uid, before_sec, after_sec)],
    );
    scene.rebuild_spatial_grid();
    true
}

/// Атомарно устанавливает оба подпространства ("Откуда" и "Куда") межпространственного портала.
/// Если `new_from == new_to`, переводит портал в одноподпространственный режим.
pub fn set_portal_endpoints(scene: &mut Scene, any_uid: &str, new_from: u8, new_to: u8) -> bool {
    let target_from = new_from.min(9);
    let target_to = new_to.min(9);
    if target_from == target_to {
        return convert_portal_to_same_subspace(scene, any_uid, target_from);
    }
    let Some((pri_idx, sec_idx)) = resolve_portal_pair_indices(&scene.entities, any_uid) else {
        return false;
    };
    let cur_from = scene.entities[pri_idx].subspace.min(9);
    let cur_to = scene.entities[sec_idx].subspace.min(9);
    if cur_from == cur_to {
        return set_portal_subspace_both(scene, any_uid, target_from);
    }
    if cur_from == target_from && cur_to == target_to {
        return true;
    }

    let before_pri = scene.entities[pri_idx].to_snapshot();
    let before_sec = scene.entities[sec_idx].to_snapshot();
    let pri_uid = scene.entities[pri_idx].uid.clone();
    let sec_uid = scene.entities[sec_idx].uid.clone();

    scene.entities[pri_idx].portal_is_primary = true;
    scene.entities[sec_idx].portal_is_primary = false;
    scene.entities[pri_idx].subspace = target_from;
    scene.entities[pri_idx].portal_target_subspace = target_to;
    scene.entities[sec_idx].subspace = target_to;
    scene.entities[sec_idx].portal_target_subspace = target_from;

    let after_pri = scene.entities[pri_idx].to_snapshot();
    let after_sec = scene.entities[sec_idx].to_snapshot();
    scene.push_transaction(
        &[],
        &[],
        &[(pri_uid, before_pri, after_pri), (sec_uid, before_sec, after_sec)],
    );
    scene.rebuild_spatial_grid();
    true
}

/// Меняет местами стороны "Откуда" (Синяя) и "Куда" (Оранжевая).
pub fn swap_portal_sides(scene: &mut Scene, any_uid: &str) -> bool {
    let Some((pri_idx, sec_idx)) = resolve_portal_pair_indices(&scene.entities, any_uid) else {
        return false;
    };

    let before_pri = scene.entities[pri_idx].to_snapshot();
    let before_sec = scene.entities[sec_idx].to_snapshot();
    let pri_uid = scene.entities[pri_idx].uid.clone();
    let sec_uid = scene.entities[sec_idx].uid.clone();

    let sub_pri = scene.entities[pri_idx].subspace.min(9);
    let sub_sec = scene.entities[sec_idx].subspace.min(9);

    if sub_pri == sub_sec {
        scene.entities[pri_idx].portal_is_primary = false;
        scene.entities[sec_idx].portal_is_primary = true;
    } else {
        scene.entities[pri_idx].portal_is_primary = true;
        scene.entities[sec_idx].portal_is_primary = false;
        scene.entities[pri_idx].subspace = sub_sec;
        scene.entities[pri_idx].portal_target_subspace = sub_pri;
        scene.entities[sec_idx].subspace = sub_pri;
        scene.entities[sec_idx].portal_target_subspace = sub_sec;
    }

    let after_pri = scene.entities[pri_idx].to_snapshot();
    let after_sec = scene.entities[sec_idx].to_snapshot();
    scene.push_transaction(
        &[],
        &[],
        &[(pri_uid, before_pri, after_pri), (sec_uid, before_sec, after_sec)],
    );
    scene.rebuild_spatial_grid();
    true
}

/// Переключает двухсторонний режим 4D-портала у обоих экземпляров пары.
pub fn toggle_portal_bidirectional(scene: &mut Scene, any_uid: &str) -> Option<bool> {
    let (pri_idx, sec_idx) = resolve_portal_pair_indices(&scene.entities, any_uid)?;
    let before_pri = scene.entities[pri_idx].to_snapshot();
    let before_sec = scene.entities[sec_idx].to_snapshot();
    let pri_uid = scene.entities[pri_idx].uid.clone();
    let sec_uid = scene.entities[sec_idx].uid.clone();

    let next_val = !scene.entities[pri_idx].portal_bidirectional;
    scene.entities[pri_idx].portal_bidirectional = next_val;
    scene.entities[sec_idx].portal_bidirectional = next_val;

    let after_pri = scene.entities[pri_idx].to_snapshot();
    let after_sec = scene.entities[sec_idx].to_snapshot();
    scene.push_transaction(
        &[],
        &[],
        &[(pri_uid, before_pri, after_pri), (sec_uid, before_sec, after_sec)],
    );
    Some(next_val)
}

/// Синхронизирует ширину, высоту и толщину парного экземпляра портала в его локальном базисе
/// (не изменяя позицию/ориентацию для локальных порталов в одном подпространстве).
pub fn sync_portal_partner_dimensions(
    scene: &mut Scene,
    src_uid: &str,
) -> Option<(Entity, EntitySnapshot, EntitySnapshot)> {
    let src = scene.entities.iter().find(|e| e.is_portal && e.uid == src_uid)?.clone();
    let partner_uid = src.portal_target_uid.as_deref()?;
    let p_idx = scene.entities.iter().position(|e| e.is_portal && e.uid == partner_uid)?;

    let before = scene.entities[p_idx].to_snapshot();
    let (hw, hh, hd) = portal_half_extents(&src);
    let partner = &mut scene.entities[p_idx];
    let (r_p, u_p, n_p) = portal_axes(partner);
    let (lr, lu, ln) = if partner.is_identity_rot() {
        (r_p, u_p, n_p)
    } else {
        let inv_q = partner.rot_quat().inverse();
        (inv_q * r_p, inv_q * u_p, inv_q * n_p)
    };
    let raw_scale = lr.abs() * (2.0 * hw) + lu.abs() * (2.0 * hh) + ln.abs() * (2.0 * hd);
    if partner.is_identity_rot() {
        let (clean_pos, clean_scale) = snap_bounds_to_grid_3d(partner.pos, raw_scale, 0.01);
        partner.pos = clean_pos;
        partner.scale = clean_scale;
    } else {
        partner.scale = snap_vec3(raw_scale, 0.01).max(Vec3::splat(0.01));
    }
    partner.portal_bidirectional = src.portal_bidirectional;
    let after = partner.to_snapshot();
    Some((partner.clone(), before, after))
}

/// Синхронизирует 3D-координаты, размер и ориентацию парного экземпляра межпространственного 4D-портала с исходным.
/// Для локального портала в одном подпространстве синхронизируются только размеры, сохраняя позиции раздельными.
pub fn sync_portal_partner_geometry(
    scene: &mut Scene,
    src_uid: &str,
) -> Option<(Entity, EntitySnapshot, EntitySnapshot)> {
    let src = scene.entities.iter().find(|e| e.is_portal && e.uid == src_uid)?.clone();
    let partner_uid = src.portal_target_uid.as_deref()?;
    let p_idx = scene.entities.iter().position(|e| e.is_portal && e.uid == partner_uid)?;
    if scene.entities[p_idx].subspace == src.subspace {
        return sync_portal_partner_dimensions(scene, src_uid);
    }

    let before = scene.entities[p_idx].to_snapshot();
    let partner = &mut scene.entities[p_idx];
    partner.pos = src.pos;
    partner.scale = src.scale;
    partner.rot = src.rot;
    partner.portal_up = src.portal_up;
    partner.portal_bidirectional = src.portal_bidirectional;
    let n = src.portal_normal_vec3();
    partner.portal_normal = (-n).to_array();
    let after = partner.to_snapshot();
    Some((partner.clone(), before, after))
}

/// Создаёт парный портал в `target_subspace` для исходного `src_uid` и связывает оба портала в единой транзакции Undo.
pub fn create_linked_partner_portal(
    scene: &mut Scene,
    src_uid: &str,
    target_subspace: u8,
) -> Option<(Entity, Entity)> {
    let src_idx = scene.entities.iter().position(|e| e.uid == src_uid && e.is_portal)?;
    let src_before = scene.entities[src_idx].to_snapshot();
    let target_sub = target_subspace.min(9);

    let mut modified_triplets = Vec::new();
    if let Some(old_partner_uid) = scene.entities[src_idx].portal_target_uid.clone() {
        if let Some(old_idx) = scene.entities.iter().position(|e| e.uid == old_partner_uid) {
            let old_b = scene.entities[old_idx].to_snapshot();
            scene.entities[old_idx].portal_target_uid = None;
            let old_a = scene.entities[old_idx].to_snapshot();
            modified_triplets.push((old_partner_uid, old_b, old_a));
        }
    }

    let mut partner = scene.entities[src_idx].clone();
    partner.uid = Uuid::new_v4().simple().to_string();
    partner.subspace = target_sub;
    partner.portal_target_subspace = scene.entities[src_idx].subspace;
    partner.portal_target_uid = Some(src_uid.to_string());
    let n = scene.entities[src_idx].portal_normal_vec3();
    partner.portal_normal = (-n).to_array();
    partner.portal_up = scene.entities[src_idx].portal_up;
    partner.portal_is_primary = !scene.entities[src_idx].portal_is_primary;
    partner.portal_bidirectional = scene.entities[src_idx].portal_bidirectional;

    if partner.subspace == scene.entities[src_idx].subspace {
        let (right, _, _) = portal_axes(&scene.entities[src_idx]);
        let (hw, _, _) = portal_half_extents(&scene.entities[src_idx]);
        let shift = right * (hw * 2.0 + 1.0);
        partner.pos += shift;
    }

    scene.entities[src_idx].portal_target_subspace = target_sub;
    scene.entities[src_idx].portal_target_uid = Some(partner.uid.clone());
    let src_after = scene.entities[src_idx].to_snapshot();
    let updated_src = scene.entities[src_idx].clone();
    modified_triplets.push((src_uid.to_string(), src_before, src_after));

    scene.entities.push(partner.clone());
    scene.push_transaction(&[partner.clone()], &[], &modified_triplets);
    scene.rebuild_spatial_grid();

    Some((updated_src, partner))
}

/// Удаляет указанные объекты. Межпространственные порталы удаляются парой.
/// Для локального (одномирного) портала при `keep_single_local_partner == false` удаляются обе части;
/// при `keep_single_local_partner == true` (вырезание по Ctrl+X одной части) удаляется только выбранная часть,
/// а у оставшейся очищается ссылка `portal_target_uid`.
pub fn delete_entities_with_portals_ex(
    scene: &mut Scene,
    selected_uids: &[String],
    keep_single_local_partner: bool,
) -> Vec<Entity> {
    let mut to_remove_uids: std::collections::HashSet<String> = selected_uids.iter().cloned().collect();
    let mut modified_triplets = Vec::new();
    let mut unlink_partner_uids = Vec::new();

    for uid in selected_uids {
        if let Some(ent) = scene.entities.iter().find(|e| &e.uid == uid) {
            if ent.is_portal {
                if let Some(ref partner_uid) = ent.portal_target_uid {
                    let is_local_single = keep_single_local_partner
                        && !to_remove_uids.contains(partner_uid)
                        && scene
                            .entities
                            .iter()
                            .any(|p| &p.uid == partner_uid && p.subspace == ent.subspace);
                    if is_local_single {
                        unlink_partner_uids.push(partner_uid.clone());
                    } else {
                        to_remove_uids.insert(partner_uid.clone());
                    }
                }
            }
        }
    }

    if to_remove_uids.is_empty() {
        return Vec::new();
    }

    for p_uid in &unlink_partner_uids {
        if to_remove_uids.contains(p_uid) {
            continue;
        }
        if let Some(p_ent) = scene.entities.iter_mut().find(|e| &e.uid == p_uid) {
            let before = p_ent.to_snapshot();
            p_ent.portal_target_uid = None;
            let after = p_ent.to_snapshot();
            modified_triplets.push((p_uid.clone(), before, after));
        }
    }

    let mut removed = Vec::new();
    scene.entities.retain(|e| {
        if to_remove_uids.contains(&e.uid) {
            removed.push(e.clone());
            false
        } else {
            true
        }
    });

    if !removed.is_empty() || !modified_triplets.is_empty() {
        scene.push_transaction(&[], &removed, &modified_triplets);
        scene.rebuild_spatial_grid();
    }
    removed
}

pub fn delete_entities_with_portals(scene: &mut Scene, selected_uids: &[String]) -> Vec<Entity> {
    delete_entities_with_portals_ex(scene, selected_uids, false)
}