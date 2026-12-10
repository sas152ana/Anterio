use glam::{Quat, Vec3};
use std::collections::HashSet;

use crate::config::MAX_OBJECT_SPHERE_DIAMETER;
use crate::math::{box_fits_in_sphere, quat_is_identity, snap_vec3};
use crate::scene::{Entity, Scene, TextureUtils};
use crate::tools::cut_entity_by_convex_prism;

#[inline]
pub fn cube_cut_fits_max_sphere(size: Vec3) -> bool {
    box_fits_in_sphere(size, MAX_OBJECT_SPHERE_DIAMETER)
}

pub fn perform_cube_cut_ex_oriented(
    scene: &mut Scene,
    center: Vec3,
    size: Vec3,
    cut_rot: Quat,
    selected_uids: Option<&HashSet<String>>,
) -> (Vec<(Entity, String)>, Vec<Entity>) {
    if !cube_cut_fits_max_sphere(size) {
        return (Vec::new(), Vec::new());
    }
    let cut_obb = crate::math::Obb::from_pos_scale_rot(center, size, cut_rot);
    let (cut_wmin, cut_wmax) = cut_obb.world_aabb();

    let mut targets = Vec::new();
    for ent in &scene.entities {
        if ent.subspace != scene.active_subspace || ent.is_hole || ent.is_portal {
            continue;
        }
        if let Some(uids) = selected_uids {
            if !uids.is_empty() && !uids.contains(&ent.uid) {
                continue;
            }
        }
        let (e_min, e_max) = ent.get_aabb();
        if cut_wmin.x < e_max.x
            && cut_wmax.x > e_min.x
            && cut_wmin.y < e_max.y
            && cut_wmax.y > e_min.y
            && cut_wmin.z < e_max.z
            && cut_wmax.z > e_min.z
        {
            targets.push(ent.clone());
        }
    }

    if targets.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut added_ex = Vec::new();
    let mut removed = Vec::new();
    let eps = 1e-4f32;

    for ent in &targets {
        let ent_q = ent.rot_quat();
        let rel_q = ent_q.inverse() * cut_rot;
        if ent.is_poly() || !crate::math::quat_is_axis_aligned(rel_q) {
            let half_s = size * 0.5;
            let local_faces = [
                (Vec3::new(half_s.x, 0.0, 0.0), Vec3::X),
                (Vec3::new(-half_s.x, 0.0, 0.0), Vec3::NEG_X),
                (Vec3::new(0.0, half_s.y, 0.0), Vec3::Y),
                (Vec3::new(0.0, -half_s.y, 0.0), Vec3::NEG_Y),
                (Vec3::new(0.0, 0.0, half_s.z), Vec3::Z),
                (Vec3::new(0.0, 0.0, -half_s.z), Vec3::NEG_Z),
            ];
            let cube_planes: Vec<(Vec3, Vec3)> = local_faces
                .iter()
                .map(|&(lp, ln)| (center + cut_rot * lp, (cut_rot * ln).normalize_or_zero()))
                .collect();
            if let Some(frags) = cut_entity_by_convex_prism(ent, &cube_planes) {
                removed.push(ent.clone());
                for frag in frags {
                    added_ex.push((frag, ent.uid.clone()));
                }
            }
            continue;
        }

        let local_cut_center = ent_q.inverse() * (center - ent.pos);
        let rel_m = glam::Mat3::from_quat(rel_q);
        let local_cut_size = Vec3::new(
            (rel_m.x_axis.x * size.x).abs()
                + (rel_m.y_axis.x * size.y).abs()
                + (rel_m.z_axis.x * size.z).abs(),
            (rel_m.x_axis.y * size.x).abs()
                + (rel_m.y_axis.y * size.y).abs()
                + (rel_m.z_axis.y * size.z).abs(),
            (rel_m.x_axis.z * size.x).abs()
                + (rel_m.y_axis.z * size.y).abs()
                + (rel_m.z_axis.z * size.z).abs(),
        );
        let local_cut_half = local_cut_size * 0.5;
        let c_min = local_cut_center - local_cut_half;
        let c_max = local_cut_center + local_cut_half;

        let e_half = ent.scale * 0.5;
        let e_min = -e_half;
        let e_max = e_half;

        let i_min = e_min.max(c_min);
        let i_max = e_max.min(c_max);

        if i_min.x >= i_max.x - eps || i_min.y >= i_max.y - eps || i_min.z >= i_max.z - eps {
            continue;
        }

        removed.push(ent.clone());
        let is_id_rot = ent.is_identity_rot();

        let mut safe_add = |p_min: Vec3, p_max: Vec3| {
            let dims = p_max - p_min;
            if dims.x > eps && dims.y > eps && dims.z > eps {
                let local_c = (p_min + p_max) * 0.5;
                let mut fragment = if is_id_rot {
                    Entity::new(ent.pos + local_c, dims.max(Vec3::splat(0.001)))
                } else {
                    let clean_dims = snap_vec3(dims, 0.01).max(Vec3::splat(0.01));
                    let mut f = Entity::new(Vec3::ZERO, clean_dims);
                    f.pos = ent.pos + ent_q * local_c;
                    f.scale = clean_dims;
                    f.rot = ent.rot;
                    f
                };
                fragment.subspace = ent.subspace;
                fragment.group_id = ent.group_id.clone();
                fragment.group_history = ent.group_history.clone();
                fragment.faces_colors = ent.faces_colors;
                fragment.faces_textures = ent.faces_textures.clone();
                fragment.faces_tiling = ent.faces_tiling;
                fragment.faces_uv_data = ent.faces_uv_data.clone();
                fragment.faces_reflectivity = ent.faces_reflectivity;
                fragment.density = ent.density;
                TextureUtils::preserve_texture_pos(ent, &mut fragment);
                added_ex.push((fragment, ent.uid.clone()));
            }
        };

        // Top fragment (+Y)
        if e_max.y > i_max.y {
            safe_add(Vec3::new(e_min.x, i_max.y, e_min.z), Vec3::new(e_max.x, e_max.y, e_max.z));
        }
        // Bottom fragment (-Y)
        if e_min.y < i_min.y {
            safe_add(Vec3::new(e_min.x, e_min.y, e_min.z), Vec3::new(e_max.x, i_min.y, e_max.z));
        }
        let y0 = i_min.y;
        let y1 = i_max.y;
        // Left fragment (-X)
        if e_min.x < i_min.x {
            safe_add(Vec3::new(e_min.x, y0, e_min.z), Vec3::new(i_min.x, y1, e_max.z));
        }
        // Right fragment (+X)
        if e_max.x > i_max.x {
            safe_add(Vec3::new(i_max.x, y0, e_min.z), Vec3::new(e_max.x, y1, e_max.z));
        }
        let x0 = i_min.x;
        let x1 = i_max.x;
        // Back fragment (-Z)
        if e_min.z < i_min.z {
            safe_add(Vec3::new(x0, y0, e_min.z), Vec3::new(x1, y1, i_min.z));
        }
        // Front fragment (+Z)
        if e_max.z > i_max.z {
            safe_add(Vec3::new(x0, y0, i_max.z), Vec3::new(x1, y1, e_max.z));
        }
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

    if !added_ents.is_empty() || !removed.is_empty() {
        scene.push_transaction(&added_ents, &removed, &[]);
        scene.rebuild_spatial_grid();
    }

    let _ = quat_is_identity(cut_rot);
    (added_ex, removed)
}