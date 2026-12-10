use glam::{DVec3, Vec2, Vec3};
use std::collections::{HashMap, HashSet};

use crate::config::MAX_OBJECT_SPHERE_DIAMETER;
use crate::math::{points_fit_in_sphere, snap_vec3};
use crate::scene::{Entity, Scene, TextureUtils};
use crate::tools::{
    clip_polyhedron_by_plane, compute_convex_hull_2d_f32, cut_entity_by_convex_prism,
    re_center_poly_entity,
};

#[inline]
pub fn multi_cut_fits_max_sphere(p1: Vec3, p2: Vec3, normal: Vec3) -> bool {
    if !p1.x.is_finite()
        || !p1.y.is_finite()
        || !p1.z.is_finite()
        || !p2.x.is_finite()
        || !p2.y.is_finite()
        || !p2.z.is_finite()
    {
        return false;
    }
    let d = p2 - p1;
    let d_plane = if normal.length_squared() > 0.25 {
        let n = normal.normalize();
        d - n * d.dot(n)
    } else {
        d
    };
    (d_plane.length() as f64) <= (MAX_OBJECT_SPHERE_DIAMETER as f64) + 1e-4
}

#[inline]
pub fn polygon_cut_fits_max_sphere(polygon_points: &[Vec3]) -> bool {
    points_fit_in_sphere(polygon_points, MAX_OBJECT_SPHERE_DIAMETER)
}

pub fn perform_multi_cut_ex(
    scene: &mut Scene,
    p1: Vec3,
    p2: Vec3,
    normal: Vec3,
    targets: &[Entity],
) -> (Vec<(Entity, String)>, Vec<Entity>) {
    if targets.is_empty() || !multi_cut_fits_max_sphere(p1, p2, normal) {
        return (Vec::new(), Vec::new());
    }

    let mut added_ex = Vec::new();
    let mut removed = Vec::new();

    for ent in targets {
        if ent.is_hole || ent.is_portal {
            continue;
        }

        let is_id_rot = ent.is_identity_rot();
        let ent_q = ent.rot_quat();
        let inv_q = ent_q.inverse();
        let local_n = if is_id_rot {
            normal.normalize_or_zero()
        } else {
            (inv_q * normal).normalize_or_zero()
        };

        let max_comp = local_n.x.abs().max(local_n.y.abs()).max(local_n.z.abs());
        if ent.is_poly() || max_comp < 0.998 {
            let n_dir = normal.normalize_or_zero();
            if n_dir.length_squared() < 0.5 {
                continue;
            }
            let up_ref = if n_dir.y.abs() < 0.9 { Vec3::Y } else { Vec3::NEG_Z };
            let u_dir = up_ref.cross(n_dir).normalize_or_zero();
            let v_dir = n_dir.cross(u_dir).normalize_or_zero();
            let u1 = p1.dot(u_dir);
            let u2 = p2.dot(u_dir);
            let v1 = p1.dot(v_dir);
            let v2 = p2.dot(v_dir);
            let (u_min, u_max) = (u1.min(u2), u1.max(u2));
            let (v_min, v_max) = (v1.min(v2), v1.max(v2));
            if u_max - u_min < 0.009 || v_max - v_min < 0.009 {
                continue;
            }
            let base_n = p1.dot(n_dir);
            let planes = [
                (u_dir * u_min + v_dir * v_min + n_dir * base_n, -u_dir),
                (u_dir * u_max + v_dir * v_min + n_dir * base_n, u_dir),
                (u_dir * u_min + v_dir * v_min + n_dir * base_n, -v_dir),
                (u_dir * u_min + v_dir * v_max + n_dir * base_n, v_dir),
            ];
            if let Some(frags) = cut_entity_by_convex_prism(ent, &planes) {
                removed.push(ent.clone());
                for frag in frags {
                    added_ex.push((frag, ent.uid.clone()));
                }
            }
            continue;
        }

        let axis = if local_n.x.abs() >= local_n.y.abs() && local_n.x.abs() >= local_n.z.abs() {
            0
        } else if local_n.y.abs() >= local_n.x.abs() && local_n.y.abs() >= local_n.z.abs() {
            1
        } else {
            2
        };

        let u_axis = (axis + 1) % 3;
        let v_axis = (axis + 2) % 3;

        let lp1 = if is_id_rot { p1 } else { inv_q * (p1 - ent.pos) };
        let lp2 = if is_id_rot { p2 } else { inv_q * (p2 - ent.pos) };

        let cut_u_min = lp1[u_axis].min(lp2[u_axis]);
        let cut_u_max = lp1[u_axis].max(lp2[u_axis]);
        let cut_v_min = lp1[v_axis].min(lp2[v_axis]);
        let cut_v_max = lp1[v_axis].max(lp2[v_axis]);

        let half = ent.scale * 0.5;
        let base_c = if is_id_rot { ent.pos } else { Vec3::ZERO };
        let ent_u_min = base_c[u_axis] - half[u_axis];
        let ent_u_max = base_c[u_axis] + half[u_axis];
        let ent_v_min = base_c[v_axis] - half[v_axis];
        let ent_v_max = base_c[v_axis] + half[v_axis];

        if cut_u_max <= ent_u_min || cut_u_min >= ent_u_max || cut_v_max <= ent_v_min || cut_v_min >= ent_v_max {
            continue;
        }

        let hole_u_min = cut_u_min.max(ent_u_min);
        let hole_u_max = cut_u_max.min(ent_u_max);
        let hole_v_min = cut_v_min.max(ent_v_min);
        let hole_v_max = cut_v_max.min(ent_v_max);

        if (hole_u_max - hole_u_min < 0.009) || (hole_v_max - hole_v_min < 0.009) {
            continue;
        }

        let mut add_block = |u_start: f32, u_end: f32, v_start: f32, v_end: f32| {
            let w = u_end - u_start;
            let h = v_end - v_start;
            if w < 0.001 || h < 0.001 {
                return;
            }
            let mut new_pos = Vec3::ZERO;
            new_pos[axis] = base_c[axis];
            new_pos[u_axis] = u_start + w * 0.5;
            new_pos[v_axis] = v_start + h * 0.5;

            let mut new_scale = Vec3::ZERO;
            new_scale[axis] = ent.scale[axis];
            new_scale[u_axis] = w;
            new_scale[v_axis] = h;

            let mut fragment = if is_id_rot {
                Entity::new(new_pos, new_scale)
            } else {
                let cs = snap_vec3(new_scale, 0.01).max(Vec3::splat(0.01));
                let mut f = Entity::new(Vec3::ZERO, cs);
                f.pos = ent.pos + ent_q * new_pos;
                f.scale = cs;
                f.rot = ent.rot;
                f
            };
            fragment.subspace = ent.subspace;
            fragment.group_id = ent.group_id.clone();
            fragment.group_history = ent.group_history.clone();
            fragment.faces_colors = ent.faces_colors;
            fragment.faces_textures = ent.faces_textures.clone();
            fragment.faces_uv_data = ent.faces_uv_data.clone();
            fragment.faces_tiling = ent.faces_tiling;
            fragment.density = ent.density;
            fragment.faces_reflectivity = ent.faces_reflectivity;
            TextureUtils::preserve_texture_pos(ent, &mut fragment);
            added_ex.push((fragment, ent.uid.clone()));
        };

        add_block(ent_u_min, hole_u_min, ent_v_min, ent_v_max);
        add_block(hole_u_max, ent_u_max, ent_v_min, ent_v_max);
        add_block(hole_u_min, hole_u_max, ent_v_min, hole_v_min);
        add_block(hole_u_min, hole_u_max, hole_v_max, ent_v_max);

        removed.push(ent.clone());
    }

    let added_ents: Vec<Entity> = added_ex.iter().map(|(e, _)| e.clone()).collect();
    for e in &removed {
        if let Some(pos) = scene.entities.iter().position(|x| x.uid == e.uid) {
            scene.entities.remove(pos);
        }
    }
    for e in &added_ents {
        scene.entities.push(e.clone());
    }

    if !removed.is_empty() {
        scene.push_transaction(&added_ents, &removed, &[]);
        scene.rebuild_spatial_grid();
    }

    (added_ex, removed)
}

pub fn perform_polygon_cut_ex(
    scene: &mut Scene,
    polygon_points: &[Vec3],
    normal: Vec3,
    targets: &[Entity],
) -> (Vec<(Entity, String)>, Vec<Entity>) {
    if targets.is_empty()
        || polygon_points.len() < 3
        || !polygon_cut_fits_max_sphere(polygon_points)
    {
        return (Vec::new(), Vec::new());
    }

    let n = DVec3::new(normal.x as f64, normal.y as f64, normal.z as f64).normalize_or_zero();
    if n.length_squared() < 0.5 {
        return (Vec::new(), Vec::new());
    }

    let pts_d: Vec<DVec3> = polygon_points
        .iter()
        .map(|p| DVec3::new(p.x as f64, p.y as f64, p.z as f64))
        .collect();
    let centroid = pts_d.iter().copied().sum::<DVec3>() / (pts_d.len() as f64);

    let mut planes: Vec<(Vec3, Vec3)> = Vec::with_capacity(pts_d.len());
    let k = pts_d.len();
    for i in 0..k {
        let a = pts_d[i];
        let b = pts_d[(i + 1) % k];
        let edge = b - a;
        if edge.length_squared() < 1e-8 {
            continue;
        }
        let mut out_n = edge.cross(n).normalize_or_zero();
        if out_n.length_squared() < 0.5 {
            continue;
        }
        if (centroid - a).dot(out_n) > 0.0 {
            out_n = -out_n;
        }
        planes.push((
            Vec3::new(a.x as f32, a.y as f32, a.z as f32),
            Vec3::new(out_n.x as f32, out_n.y as f32, out_n.z as f32),
        ));
    }

    if planes.len() < 3 {
        return (Vec::new(), Vec::new());
    }

    let mut added_ex = Vec::new();
    let mut removed = Vec::new();

    for ent in targets {
        if ent.is_hole || ent.is_portal {
            continue;
        }
        if let Some(frags) = cut_entity_by_convex_prism(ent, &planes) {
            removed.push(ent.clone());
            for frag in frags {
                added_ex.push((frag, ent.uid.clone()));
            }
        }
    }

    let added_ents: Vec<Entity> = added_ex.iter().map(|(e, _)| e.clone()).collect();
    if !removed.is_empty() {
        for e in &removed {
            if let Some(pos) = scene.entities.iter().position(|x| x.uid == e.uid) {
                scene.entities.remove(pos);
            }
        }
        for e in &added_ents {
            scene.entities.push(e.clone());
        }
        scene.push_transaction(&added_ents, &removed, &[]);
        scene.rebuild_spatial_grid();
    }

    (added_ex, removed)
}

pub fn perform_slice_ex(
    scene: &mut Scene,
    slice_point: Vec3,
    slice_normal: Vec3,
    targets: &[Entity],
) -> (Vec<(Entity, String)>, Vec<Entity>) {
    let mut added_ex = Vec::new();
    let mut removed = Vec::new();

    for target_ent in targets {
        if target_ent.is_portal {
            continue;
        }
        let is_id_rot = target_ent.is_identity_rot();
        let ent_q = target_ent.rot_quat();
        let inv_q = ent_q.inverse();

        let local_n = if is_id_rot {
            slice_normal.normalize_or_zero()
        } else {
            (inv_q * slice_normal).normalize_or_zero()
        };
        let max_comp = local_n.x.abs().max(local_n.y.abs()).max(local_n.z.abs());
        if target_ent.is_poly() || max_comp < 0.998 {
            let local_p = if is_id_rot {
                slice_point - target_ent.pos
            } else {
                inv_q * (slice_point - target_ent.pos)
            };
            let (neg_opt, pos_opt) = clip_polyhedron_by_plane(&target_ent.to_polyhedron(), local_p, local_n);
            if let (Some(neg_poly), Some(pos_poly)) = (neg_opt, pos_opt) {
                if let (Some(ent1), Some(ent2)) = (
                    re_center_poly_entity(target_ent, neg_poly),
                    re_center_poly_entity(target_ent, pos_poly),
                ) {
                    removed.push(target_ent.clone());
                    added_ex.push((ent1, target_ent.uid.clone()));
                    added_ex.push((ent2, target_ent.uid.clone()));
                }
            }
            continue;
        }
        let axis = if local_n.x.abs() >= local_n.y.abs() && local_n.x.abs() >= local_n.z.abs() {
            0
        } else if local_n.y.abs() >= local_n.x.abs() && local_n.y.abs() >= local_n.z.abs() {
            1
        } else {
            2
        };

        let local_p = if is_id_rot {
            slice_point
        } else {
            inv_q * (slice_point - target_ent.pos)
        };
        let cut_pos = local_p[axis];
        let base_c = if is_id_rot { target_ent.pos } else { Vec3::ZERO };
        let half = target_ent.scale[axis] * 0.5;
        let min_v = base_c[axis] - half;
        let max_v = base_c[axis] + half;

        if cut_pos <= min_v + 0.001 || cut_pos >= max_v - 0.001 {
            continue;
        }

        let size_1 = cut_pos - min_v;
        let size_2 = max_v - cut_pos;

        let mut scale1 = target_ent.scale;
        scale1[axis] = size_1;
        let mut pos1 = base_c;
        pos1[axis] = min_v + size_1 * 0.5;

        let mut scale2 = target_ent.scale;
        scale2[axis] = size_2;
        let mut pos2 = base_c;
        pos2[axis] = cut_pos + size_2 * 0.5;

        let mut ent1 = if is_id_rot {
            Entity::new(pos1, scale1)
        } else {
            let cs = snap_vec3(scale1, 0.01).max(Vec3::splat(0.01));
            let mut f = Entity::new(Vec3::ZERO, cs);
            f.pos = target_ent.pos + ent_q * pos1;
            f.scale = cs;
            f.rot = target_ent.rot;
            f
        };
        ent1.subspace = target_ent.subspace;
        ent1.group_id = target_ent.group_id.clone();
        ent1.group_history = target_ent.group_history.clone();
        ent1.faces_colors = target_ent.faces_colors;
        ent1.faces_tiling = target_ent.faces_tiling;
        ent1.faces_textures = target_ent.faces_textures.clone();
        ent1.faces_uv_data = target_ent.faces_uv_data.clone();
        ent1.density = target_ent.density;
        ent1.faces_reflectivity = target_ent.faces_reflectivity;
        ent1.is_hole = target_ent.is_hole;

        let mut ent2 = if is_id_rot {
            Entity::new(pos2, scale2)
        } else {
            let cs = snap_vec3(scale2, 0.01).max(Vec3::splat(0.01));
            let mut f = Entity::new(Vec3::ZERO, cs);
            f.pos = target_ent.pos + ent_q * pos2;
            f.scale = cs;
            f.rot = target_ent.rot;
            f
        };
        ent2.subspace = target_ent.subspace;
        ent2.group_id = target_ent.group_id.clone();
        ent2.group_history = target_ent.group_history.clone();
        ent2.faces_colors = target_ent.faces_colors;
        ent2.faces_tiling = target_ent.faces_tiling;
        ent2.faces_textures = target_ent.faces_textures.clone();
        ent2.faces_uv_data = target_ent.faces_uv_data.clone();
        ent2.density = target_ent.density;
        ent2.faces_reflectivity = target_ent.faces_reflectivity;
        ent2.is_hole = target_ent.is_hole;

        TextureUtils::preserve_texture_pos(target_ent, &mut ent1);
        TextureUtils::preserve_texture_pos(target_ent, &mut ent2);

        removed.push(target_ent.clone());
        added_ex.push((ent1, target_ent.uid.clone()));
        added_ex.push((ent2, target_ent.uid.clone()));
    }

    let added_ents: Vec<Entity> = added_ex.iter().map(|(e, _)| e.clone()).collect();
    if !removed.is_empty() {
        for rem in &removed {
            if let Some(pos) = scene.entities.iter().position(|e| e.uid == rem.uid) {
                scene.entities.remove(pos);
            }
        }
        for add in &added_ents {
            scene.entities.push(add.clone());
        }

        scene.push_transaction(&added_ents, &removed, &[]);
        scene.rebuild_spatial_grid();
    }

    (added_ex, removed)
}

/// Прорезает по выделенным вырезам пола (`is_hole`) все не-дыры и не-порталы в их подпространстве,
/// пересекающие контур дыры в XZ и диапазон высот `Y ∈ [-0.2, +0.2]` (многослойный пол / потолок подвала),
/// не затрагивая глубокие этажи ниже `-0.2`. Записывает единую транзакцию в `UndoStack`.
pub fn punch_layers_by_ground_holes(
    scene: &mut Scene,
    hole_uids: &[String],
) -> (Vec<(Entity, String)>, Vec<Entity>) {
    let hole_set: HashSet<&str> = hole_uids.iter().map(|s| s.as_str()).collect();
    let holes: Vec<Entity> = scene
        .entities
        .iter()
        .filter(|e| e.is_hole && hole_set.contains(e.uid.as_str()))
        .cloned()
        .collect();
    if holes.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut hole_prisms: Vec<(u8, f32, f32, f32, f32, Vec<(Vec3, Vec3)>)> = Vec::new();
    for h in &holes {
        let pts_2d: Vec<Vec2> = h
            .get_world_vertices()
            .into_iter()
            .map(|v| Vec2::new(v.x, v.z))
            .collect();
        let hull = compute_convex_hull_2d_f32(&pts_2d);
        if hull.len() < 3 {
            continue;
        }
        let centroid = hull.iter().copied().sum::<Vec2>() / (hull.len() as f32);
        let mut hmin_x = f32::INFINITY;
        let mut hmax_x = f32::NEG_INFINITY;
        let mut hmin_z = f32::INFINITY;
        let mut hmax_z = f32::NEG_INFINITY;
        let mut planes = Vec::with_capacity(hull.len());

        for i in 0..hull.len() {
            let a = hull[i];
            let b = hull[(i + 1) % hull.len()];
            hmin_x = hmin_x.min(a.x);
            hmax_x = hmax_x.max(a.x);
            hmin_z = hmin_z.min(a.y);
            hmax_z = hmax_z.max(a.y);

            let e = b - a;
            if e.length_squared() < 1e-8 {
                continue;
            }
            let mut out_n = Vec3::new(-e.y, 0.0, e.x).normalize_or_zero();
            let mid = (a + b) * 0.5;
            if out_n.x * (mid.x - centroid.x) + out_n.z * (mid.y - centroid.y) < 0.0 {
                out_n = -out_n;
            }
            planes.push((Vec3::new(a.x, 0.0, a.y), out_n));
        }
        if planes.len() >= 3 {
            hole_prisms.push((h.subspace, hmin_x, hmax_x, hmin_z, hmax_z, planes));
        }
    }

    if hole_prisms.is_empty() {
        return (Vec::new(), Vec::new());
    }

    const Y_RANGE_MIN: f32 = -0.2005;
    const Y_RANGE_MAX: f32 = 0.2005;

    let mut working_ents: Vec<(Entity, String)> = Vec::new();
    let mut orig_by_uid: HashMap<String, Entity> = HashMap::new();

    for ent in &scene.entities {
        if ent.is_hole || ent.is_portal || ent.is_animating {
            continue;
        }
        let (emn, emx) = ent.get_aabb();
        if emx.y <= Y_RANGE_MIN || emn.y >= Y_RANGE_MAX {
            continue;
        }
        let overlaps_any = hole_prisms.iter().any(|(sub, hx0, hx1, hz0, hz1, _)| {
            *sub == ent.subspace
                && emx.x > *hx0 + 1e-4
                && emn.x < *hx1 - 1e-4
                && emx.z > *hz0 + 1e-4
                && emn.z < *hz1 - 1e-4
        });
        if overlaps_any {
            orig_by_uid.insert(ent.uid.clone(), ent.clone());
            working_ents.push((ent.clone(), ent.uid.clone()));
        }
    }

    let mut cut_orig_uids: HashSet<String> = HashSet::new();
    for (sub, hx0, hx1, hz0, hz1, planes) in &hole_prisms {
        let mut next_working: Vec<(Entity, String)> = Vec::with_capacity(working_ents.len());
        for (cur_ent, root_uid) in working_ents {
            if cur_ent.subspace != *sub {
                next_working.push((cur_ent, root_uid));
                continue;
            }
            let (emn, emx) = cur_ent.get_aabb();
            if emx.x <= *hx0 + 1e-4
                || emn.x >= *hx1 - 1e-4
                || emx.z <= *hz0 + 1e-4
                || emn.z >= *hz1 - 1e-4
            {
                next_working.push((cur_ent, root_uid));
                continue;
            }
            if let Some(frags) = cut_entity_by_convex_prism(&cur_ent, planes) {
                cut_orig_uids.insert(root_uid.clone());
                for frag in frags {
                    next_working.push((frag, root_uid.clone()));
                }
            } else {
                next_working.push((cur_ent, root_uid));
            }
        }
        working_ents = next_working;
    }

    if cut_orig_uids.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut added_ex: Vec<(Entity, String)> = Vec::new();
    let mut removed: Vec<Entity> = Vec::new();
    for (uid, orig_ent) in &orig_by_uid {
        if cut_orig_uids.contains(uid) {
            removed.push(orig_ent.clone());
        }
    }
    for (ent, root_uid) in working_ents {
        if cut_orig_uids.contains(&root_uid) {
            added_ex.push((ent, root_uid));
        }
    }

    let added_ents: Vec<Entity> = added_ex.iter().map(|(e, _)| e.clone()).collect();
    scene.entities.retain(|e| !cut_orig_uids.contains(&e.uid));
    for add in &added_ents {
        scene.entities.push(add.clone());
    }

    scene.push_transaction(&added_ents, &removed, &[]);
    scene.rebuild_spatial_grid();
    (added_ex, removed)
}