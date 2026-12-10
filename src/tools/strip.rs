use glam::{Quat, Vec3};

use crate::config::MAX_OBJECT_SPHERE_DIAMETER;
use crate::math::{
    points_fit_in_sphere, quat_is_identity, snap_bounds_to_grid_3d, snap_vec3,
};
use crate::scene::{Entity, Scene};

pub fn strip_segments_fit_max_sphere(segments: &[(Vec3, Vec3)], is_identity: bool) -> bool {
    if segments.is_empty() {
        return true;
    }
    let mut corners = Vec::with_capacity(segments.len() * 8);
    for &(center, size) in segments {
        let (eff_c, eff_s) = if is_identity {
            snap_bounds_to_grid_3d(center, size, 0.01)
        } else {
            (center, snap_vec3(size, 0.01).max(Vec3::splat(0.01)))
        };
        let h = eff_s * 0.5;
        for sx in [-h.x, h.x] {
            for sy in [-h.y, h.y] {
                for sz in [-h.z, h.z] {
                    corners.push(eff_c + Vec3::new(sx, sy, sz));
                }
            }
        }
    }
    points_fit_in_sphere(&corners, MAX_OBJECT_SPHERE_DIAMETER)
}

pub fn strip_fits_max_sphere(
    local_points: &[Vec3],
    local_normal: Vec3,
    height: f32,
    thickness: f32,
    is_identity: bool,
) -> bool {
    if local_points.len() < 2 {
        return true;
    }
    let segments = build_strip_segments(local_points, local_normal, height, thickness);
    strip_segments_fit_max_sphere(&segments, is_identity)
}

/// Вычисляет точные координаты центров и размеров прямоугольных сегментов стены для инструмента ПОЛОСА.
/// Стыки на углах формируются чисто (L-стык): сегменты смыкаются грань к грани без перехлестов и щелей.
pub fn build_strip_segments(
    points: &[Vec3],
    strip_normal: Vec3,
    height: f32,
    thickness: f32,
) -> Vec<(Vec3, Vec3)> {
    if points.len() < 2 {
        return Vec::new();
    }

    let axis = if strip_normal.x.abs() > strip_normal.y.abs() && strip_normal.x.abs() > strip_normal.z.abs() {
        0
    } else if strip_normal.y.abs() > strip_normal.x.abs() && strip_normal.y.abs() > strip_normal.z.abs() {
        1
    } else {
        2
    };

    let is_closed = (points.last().unwrap() - points[0]).length() < 0.001;
    let num_segments = points.len() - 1;
    let mut raw_segments = Vec::new();

    for i in 0..num_segments {
        let p_start = points[i];
        let p_end = points[i + 1];
        let vec = p_end - p_start;
        let length = vec.length();
        if length < 0.001 {
            continue;
        }

        let seg_axis = if vec.x.abs() > vec.y.abs() && vec.x.abs() > vec.z.abs() {
            0
        } else if vec.y.abs() > vec.x.abs() && vec.y.abs() > vec.z.abs() {
            1
        } else {
            2
        };

        let direction = vec / length;
        raw_segments.push((p_start, p_end, direction, length, seg_axis));
    }

    if raw_segments.is_empty() {
        return Vec::new();
    }

    let count = raw_segments.len();
    let mut segments = Vec::with_capacity(count);
    let half_thick = thickness * 0.5;

    for i in 0..count {
        let (p_start, p_end, direction, _len, seg_axis) = raw_segments[i];

        // Проверяем сопряжение с предыдущим и следующим сегментом
        let prev_idx = if i > 0 { Some(i - 1) } else if is_closed { Some(count - 1) } else { None };
        let next_idx = if i + 1 < count { Some(i + 1) } else if is_closed { Some(0) } else { None };

        let mut p_start_ext = p_start;
        let mut p_end_ext = p_end;

        if let Some(pi) = prev_idx {
            let (_, _, _prev_dir, _, prev_axis) = raw_segments[pi];
            if prev_axis == seg_axis {
                // Коллинеарные сегменты: ровная стыковка торец в торец
            } else {
                // Перпендикулярные сегменты на углу:
                // Текущий сегмент начинает тело со сдвигом внутрь, чтобы не накладываться на предыдущий
                p_start_ext += direction * half_thick;
            }
        } else {
            // Свободный открытый старт ломаной: закрываем торец стены
            p_start_ext -= direction * half_thick;
        }

        if let Some(ni) = next_idx {
            let (_, _, _, _, next_axis) = raw_segments[ni];
            if next_axis == seg_axis {
                // Коллинеарные сегменты: ровная стыковка
            } else {
                // Перпендикулярный угол: текущий сегмент продолжается вперед на толщину угла,
                // образуя внешний монолитный угол, в который упирается следующий сегмент
                p_end_ext += direction * half_thick;
            }
        } else {
            // Свободный открытый финиш ломаной: закрываем торец стены
            p_end_ext += direction * half_thick;
        }

        let new_length = (p_end_ext - p_start_ext).length();
        let mut center = (p_start_ext + p_end_ext) * 0.5;
        center[axis] += height * 0.5;

        let mut size = Vec3::splat(thickness);
        size[axis] = height.abs().max(0.01);
        size[seg_axis] = new_length;

        segments.push((center, size));
    }

    segments
}

pub fn finalize_strip(
    scene: &mut Scene,
    points: &[Vec3],
    strip_normal: Vec3,
    height: f32,
    thickness: f32,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Vec<Entity> {
    let segments = build_strip_segments(points, strip_normal, height, thickness);
    if segments.is_empty() || !strip_segments_fit_max_sphere(&segments, true) {
        return Vec::new();
    }

    let mut created_entities = Vec::with_capacity(segments.len());

    for (center, size) in segments {
        let mut ent = Entity::new(center, size);
        ent.subspace = scene.active_subspace;
        ent.faces_colors = [color; 6];
        ent.faces_tiling = [is_tiling; 6];
        ent.density = density;
        ent.faces_reflectivity = [reflectivity; 6];
        ent.faces_textures = [
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
        ];

        scene.entities.push(ent.clone());
        created_entities.push(ent);
    }

    let is_closed = (points.last().unwrap() - points[0]).length() < 0.001;
    if created_entities.len() >= 2 && is_closed {
        let first_ent = created_entities[0].clone();
        let last_ent = created_entities.last().unwrap().clone();
        let vec_centers = last_ent.pos - first_ent.pos;
        let dist_centers = vec_centers.length();

        if dist_centers > 0.001 {
            let dir_centers = vec_centers / dist_centers;
            let mut is_axis_aligned = false;
            let mut aligned_axis = 0;

            for k in 0..3 {
                if (dir_centers[k].abs() - 1.0).abs() < 0.001 {
                    is_axis_aligned = true;
                    aligned_axis = k;
                    break;
                }
            }

            if is_axis_aligned {
                let (min_f, max_f) = first_ent.get_aabb();
                let (min_l, max_l) = last_ent.get_aabb();
                let union_min = min_f.min(min_l);
                let union_max = max_f.max(max_l);
                let union_size = union_max - union_min;

                let mut matches_other_axes = true;
                for k in 0..3 {
                    if k != aligned_axis && (union_size[k] - first_ent.scale[k]).abs() > 0.001 {
                        matches_other_axes = false;
                        break;
                    }
                }

                if matches_other_axes {
                    scene.entities.retain(|e| e.uid != first_ent.uid && e.uid != last_ent.uid);
                    created_entities.retain(|e| e.uid != first_ent.uid && e.uid != last_ent.uid);

                    let new_center = (union_min + union_max) * 0.5;
                    let new_size = union_max - union_min;
                    let mut new_ent = Entity::new(new_center, new_size);
                    new_ent.subspace = first_ent.subspace;
                    new_ent.faces_colors = first_ent.faces_colors;
                    new_ent.faces_tiling = [is_tiling; 6];
                    new_ent.density = density;
                    new_ent.faces_reflectivity = [reflectivity; 6];
                    new_ent.faces_textures = [
                        texture_path.clone(),
                        texture_path.clone(),
                        texture_path.clone(),
                        texture_path.clone(),
                        texture_path.clone(),
                        texture_path,
                    ];

                    scene.entities.push(new_ent.clone());
                    created_entities.push(new_ent);
                }
            }
        }
    }

    if !created_entities.is_empty() {
        scene.push_transaction(&created_entities, &[], &[]);
        scene.rebuild_spatial_grid();
    }

    created_entities
}

#[allow(clippy::too_many_arguments)]
pub fn finalize_strip_oriented(
    scene: &mut Scene,
    basis_origin: Vec3,
    basis_rot: Quat,
    local_points: &[Vec3],
    local_normal: Vec3,
    height: f32,
    thickness: f32,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Vec<Entity> {
    if quat_is_identity(basis_rot) {
        let world_pts: Vec<Vec3> = local_points.iter().map(|&p| basis_origin + p).collect();
        return finalize_strip(
            scene,
            &world_pts,
            local_normal,
            height,
            thickness,
            color,
            texture_path,
            is_tiling,
            density,
            reflectivity,
        );
    }

    let segments = build_strip_segments(local_points, local_normal, height, thickness);
    if segments.is_empty() || !strip_segments_fit_max_sphere(&segments, false) {
        return Vec::new();
    }

    let mut local_entries: Vec<(Vec3, Vec3)> = segments.clone();
    let is_closed = (local_points.last().unwrap() - local_points[0]).length() < 0.001;
    if local_entries.len() >= 2 && is_closed {
        let (fc, fs) = local_entries[0];
        let (lc, ls) = *local_entries.last().unwrap();
        let vec_centers = lc - fc;
        let dist_centers = vec_centers.length();
        if dist_centers > 0.001 {
            let dir_centers = vec_centers / dist_centers;
            let mut aligned_axis = None;
            for k in 0..3 {
                if (dir_centers[k].abs() - 1.0).abs() < 0.001 {
                    aligned_axis = Some(k);
                    break;
                }
            }
            if let Some(ax) = aligned_axis {
                let min_f = fc - fs * 0.5;
                let max_f = fc + fs * 0.5;
                let min_l = lc - ls * 0.5;
                let max_l = lc + ls * 0.5;
                let u_min = min_f.min(min_l);
                let u_max = max_f.max(max_l);
                let u_size = u_max - u_min;
                if (0..3).all(|k| k == ax || (u_size[k] - fs[k]).abs() <= 0.001) {
                    local_entries.pop();
                    local_entries.remove(0);
                    local_entries.push(((u_min + u_max) * 0.5, u_size));
                }
            }
        }
    }

    let mut created_entities = Vec::with_capacity(local_entries.len());
    for (local_center, size) in local_entries {
        let cs = snap_vec3(size, 0.01).max(Vec3::splat(0.01));
        let mut ent = Entity::new(Vec3::ZERO, cs);
        ent.pos = basis_origin + basis_rot * local_center;
        ent.scale = cs;
        ent.set_rot_quat(basis_rot);
        ent.subspace = scene.active_subspace;
        ent.faces_colors = [color; 6];
        ent.faces_tiling = [is_tiling; 6];
        ent.density = density;
        ent.faces_reflectivity = [reflectivity; 6];
        ent.faces_textures = [
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
        ];
        scene.entities.push(ent.clone());
        created_entities.push(ent);
    }

    if !created_entities.is_empty() {
        scene.push_transaction(&created_entities, &[], &[]);
        scene.rebuild_spatial_grid();
    }
    created_entities
}