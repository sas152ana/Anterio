use glam::{Quat, Vec3};

use crate::config::MAX_OBJECT_SPHERE_DIAMETER;
use crate::math::{
    box_fits_in_sphere, points_fit_in_sphere, quat_is_identity, snap_bounds_to_grid_3d, snap_vec3,
};
use crate::scene::{Entity, Scene};

#[inline]
pub fn compute_wall_size_and_center(
    local_start: Vec3,
    local_end: Vec3,
    default_thickness: f32,
    local_normal: Option<Vec3>,
) -> (Vec3, Vec3) {
    let p_min = local_start.min(local_end);
    let p_max = local_start.max(local_end);
    let mut size = p_max - p_min;
    for i in 0..3 {
        if size[i] < 0.001 {
            size[i] = default_thickness;
        }
    }
    let mut local_center = p_min + size * 0.5;
    if let Some(norm) = local_normal {
        for i in 0..3 {
            if (size[i] - default_thickness).abs() < 0.001 && norm[i] < -0.5 {
                local_center[i] -= size[i];
            }
        }
    }
    (local_center, size)
}

pub fn wall_fits_max_sphere(
    basis_origin: Vec3,
    basis_rot: Quat,
    local_start: Vec3,
    local_end: Vec3,
    default_thickness: f32,
    local_normal: Option<Vec3>,
) -> bool {
    let (local_center, size) =
        compute_wall_size_and_center(local_start, local_end, default_thickness, local_normal);
    if quat_is_identity(basis_rot) {
        let (_, clean_scale) = snap_bounds_to_grid_3d(basis_origin + local_center, size, 0.01);
        box_fits_in_sphere(clean_scale, MAX_OBJECT_SPHERE_DIAMETER)
    } else {
        let clean_scale = snap_vec3(size, 0.01).max(Vec3::splat(0.01));
        box_fits_in_sphere(clean_scale, MAX_OBJECT_SPHERE_DIAMETER)
    }
}

pub fn box_fits_max_sphere(world_center: Vec3, local_size: Vec3, rot: Quat) -> bool {
    if quat_is_identity(rot) {
        let (_, clean_scale) = snap_bounds_to_grid_3d(world_center, local_size, 0.01);
        box_fits_in_sphere(clean_scale, MAX_OBJECT_SPHERE_DIAMETER)
    } else {
        let clean_scale = snap_vec3(local_size, 0.01).max(Vec3::splat(0.01));
        box_fits_in_sphere(clean_scale, MAX_OBJECT_SPHERE_DIAMETER)
    }
}

pub fn room_fits_max_sphere(
    world_center: Vec3,
    local_size: Vec3,
    rot: Quat,
    thickness: f32,
) -> bool {
    let clean_size = if quat_is_identity(rot) {
        snap_bounds_to_grid_3d(world_center, local_size, 0.01).1
    } else {
        snap_vec3(local_size, 0.01).max(Vec3::splat(0.01))
    };
    if clean_size.min_element() >= thickness {
        return box_fits_in_sphere(clean_size, MAX_OBJECT_SPHERE_DIAMETER);
    }
    let y_bottom = -clean_size.y * 0.5;
    let y_top = clean_size.y * 0.5;
    let parts = [
        (Vec3::new(0.0, y_bottom + thickness * 0.5, 0.0), Vec3::new(clean_size.x, thickness, clean_size.z)),
        (Vec3::new(0.0, y_top - thickness * 0.5, 0.0), Vec3::new(clean_size.x, thickness, clean_size.z)),
        (Vec3::new(0.0, 0.0, -clean_size.z * 0.5 + thickness * 0.5), Vec3::new(clean_size.x, clean_size.y, thickness)),
        (Vec3::new(0.0, 0.0, clean_size.z * 0.5 - thickness * 0.5), Vec3::new(clean_size.x, clean_size.y, thickness)),
        (Vec3::new(-clean_size.x * 0.5 + thickness * 0.5, 0.0, 0.0), Vec3::new(thickness, clean_size.y, clean_size.z)),
        (Vec3::new(clean_size.x * 0.5 - thickness * 0.5, 0.0, 0.0), Vec3::new(thickness, clean_size.y, clean_size.z)),
    ];
    let mut mn = Vec3::splat(f32::INFINITY);
    let mut mx = Vec3::splat(f32::NEG_INFINITY);
    for (lp, ls) in parts {
        let cs = snap_vec3(ls, 0.01).max(Vec3::splat(0.01));
        mn = mn.min(lp - cs * 0.5);
        mx = mx.max(lp + cs * 0.5);
    }
    let total_size = mx - mn;
    let corners = [
        Vec3::new(mn.x, mn.y, mn.z),
        Vec3::new(mx.x, mn.y, mn.z),
        Vec3::new(mn.x, mx.y, mn.z),
        Vec3::new(mx.x, mx.y, mn.z),
        Vec3::new(mn.x, mn.y, mx.z),
        Vec3::new(mx.x, mn.y, mx.z),
        Vec3::new(mn.x, mx.y, mx.z),
        Vec3::new(mx.x, mx.y, mx.z),
    ];
    let _ = points_fit_in_sphere(&corners, MAX_OBJECT_SPHERE_DIAMETER);
    box_fits_in_sphere(total_size, MAX_OBJECT_SPHERE_DIAMETER)
}

pub fn create_wall(
    scene: &mut Scene,
    start: Vec3,
    end: Vec3,
    default_thickness: f32,
    build_normal: Option<Vec3>,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Entity {
    let p_min = start.min(end);
    let p_max = start.max(end);
    let mut size = p_max - p_min;

    for i in 0..3 {
        if size[i] < 0.001 {
            size[i] = default_thickness;
        }
    }

    let mut center = p_min + size * 0.5;
    if let Some(norm) = build_normal {
        for i in 0..3 {
            if (size[i] - default_thickness).abs() < 0.001 && norm[i] < -0.5 {
                center[i] -= size[i];
            }
        }
    }

    let mut w = Entity::new(center, size);
    w.subspace = scene.active_subspace;
    w.faces_colors = [color; 6];
    w.faces_tiling = [is_tiling; 6];
    w.density = density;
    w.faces_reflectivity = [reflectivity; 6];
    w.faces_textures = [
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path,
    ];

    scene.add_entity(w.clone(), true);
    w
}

pub fn create_box_by_2_points(
    scene: &mut Scene,
    p1: Vec3,
    p2: Vec3,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Entity {
    let p_min = p1.min(p2);
    let p_max = p1.max(p2);
    let size = p_max - p_min;
    let center = (p_min + p_max) * 0.5;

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
        texture_path,
    ];

    scene.add_entity(ent.clone(), true);
    ent
}

pub fn create_room_geometry(
    scene: &mut Scene,
    center: Vec3,
    size: Vec3,
    thickness: f32,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Vec<Entity> {
    let (clean_center, clean_size) = snap_bounds_to_grid_3d(center, size, 0.01);
    let y_bottom = clean_center.y - clean_size.y * 0.5;
    let y_top = clean_center.y + clean_size.y * 0.5;

    let floor = Entity::new(
        Vec3::new(clean_center.x, y_bottom + thickness * 0.5, clean_center.z),
        Vec3::new(clean_size.x, thickness, clean_size.z),
    );
    let ceil = Entity::new(
        Vec3::new(clean_center.x, y_top - thickness * 0.5, clean_center.z),
        Vec3::new(clean_size.x, thickness, clean_size.z),
    );

    let h_wall = clean_size.y;
    let y_wall = clean_center.y;

    let w1 = Entity::new(
        Vec3::new(clean_center.x, y_wall, clean_center.z - clean_size.z * 0.5 + thickness * 0.5),
        Vec3::new(clean_size.x, h_wall, thickness),
    );
    let w2 = Entity::new(
        Vec3::new(clean_center.x, y_wall, clean_center.z + clean_size.z * 0.5 - thickness * 0.5),
        Vec3::new(clean_size.x, h_wall, thickness),
    );
    let w3 = Entity::new(
        Vec3::new(clean_center.x - clean_size.x * 0.5 + thickness * 0.5, y_wall, clean_center.z),
        Vec3::new(thickness, h_wall, clean_size.z),
    );
    let w4 = Entity::new(
        Vec3::new(clean_center.x + clean_size.x * 0.5 - thickness * 0.5, y_wall, clean_center.z),
        Vec3::new(thickness, h_wall, clean_size.z),
    );

    let mut new_entities = vec![floor, ceil, w1, w2, w3, w4];
    for e in &mut new_entities {
        e.subspace = scene.active_subspace;
        e.faces_colors = [color; 6];
        e.faces_tiling = [is_tiling; 6];
        e.density = density;
        e.faces_reflectivity = [reflectivity; 6];
        e.faces_textures = [
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
        ];
        scene.entities.push(e.clone());
    }

    scene.push_transaction(&new_entities, &[], &[]);
    scene.rebuild_spatial_grid();
    new_entities
}

#[allow(clippy::too_many_arguments)]
pub fn create_wall_oriented(
    scene: &mut Scene,
    basis_origin: Vec3,
    basis_rot: Quat,
    local_start: Vec3,
    local_end: Vec3,
    default_thickness: f32,
    local_normal: Option<Vec3>,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Entity {
    if quat_is_identity(basis_rot) {
        return create_wall(
            scene,
            basis_origin + local_start,
            basis_origin + local_end,
            default_thickness,
            local_normal,
            color,
            texture_path,
            is_tiling,
            density,
            reflectivity,
        );
    }

    let p_min = local_start.min(local_end);
    let p_max = local_start.max(local_end);
    let mut size = p_max - p_min;
    for i in 0..3 {
        if size[i] < 0.001 {
            size[i] = default_thickness;
        }
    }
    let mut local_center = p_min + size * 0.5;
    if let Some(norm) = local_normal {
        for i in 0..3 {
            if (size[i] - default_thickness).abs() < 0.001 && norm[i] < -0.5 {
                local_center[i] -= size[i];
            }
        }
    }

    let world_center = basis_origin + basis_rot * local_center;
    let clean_size = snap_vec3(size, 0.01).max(Vec3::splat(0.01));
    let mut w = Entity::new(Vec3::ZERO, clean_size);
    w.pos = world_center;
    w.scale = clean_size;
    w.set_rot_quat(basis_rot);
    w.subspace = scene.active_subspace;
    w.faces_colors = [color; 6];
    w.faces_tiling = [is_tiling; 6];
    w.density = density;
    w.faces_reflectivity = [reflectivity; 6];
    w.faces_textures = [
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path,
    ];

    scene.add_entity(w.clone(), true);
    w
}

#[allow(clippy::too_many_arguments)]
pub fn create_box_oriented(
    scene: &mut Scene,
    world_center: Vec3,
    local_size: Vec3,
    rot: Quat,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Entity {
    if quat_is_identity(rot) {
        let half = local_size * 0.5;
        return create_box_by_2_points(
            scene,
            world_center - half,
            world_center + half,
            color,
            texture_path,
            is_tiling,
            density,
            reflectivity,
        );
    }

    let clean_size = snap_vec3(local_size, 0.01).max(Vec3::splat(0.01));
    let mut ent = Entity::new(Vec3::ZERO, clean_size);
    ent.pos = world_center;
    ent.scale = clean_size;
    ent.set_rot_quat(rot);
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
        texture_path,
    ];

    scene.add_entity(ent.clone(), true);
    ent
}

#[allow(clippy::too_many_arguments)]
pub fn create_room_oriented(
    scene: &mut Scene,
    world_center: Vec3,
    local_size: Vec3,
    rot: Quat,
    thickness: f32,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Vec<Entity> {
    if quat_is_identity(rot) {
        return create_room_geometry(
            scene,
            world_center,
            local_size,
            thickness,
            color,
            texture_path,
            is_tiling,
            density,
            reflectivity,
        );
    }

    let clean_size = snap_vec3(local_size, 0.01).max(Vec3::splat(0.01));
    let y_bottom = -clean_size.y * 0.5;
    let y_top = clean_size.y * 0.5;
    let parts = [
        (Vec3::new(0.0, y_bottom + thickness * 0.5, 0.0), Vec3::new(clean_size.x, thickness, clean_size.z)),
        (Vec3::new(0.0, y_top - thickness * 0.5, 0.0), Vec3::new(clean_size.x, thickness, clean_size.z)),
        (Vec3::new(0.0, 0.0, -clean_size.z * 0.5 + thickness * 0.5), Vec3::new(clean_size.x, clean_size.y, thickness)),
        (Vec3::new(0.0, 0.0, clean_size.z * 0.5 - thickness * 0.5), Vec3::new(clean_size.x, clean_size.y, thickness)),
        (Vec3::new(-clean_size.x * 0.5 + thickness * 0.5, 0.0, 0.0), Vec3::new(thickness, clean_size.y, clean_size.z)),
        (Vec3::new(clean_size.x * 0.5 - thickness * 0.5, 0.0, 0.0), Vec3::new(thickness, clean_size.y, clean_size.z)),
    ];

    let mut new_entities = Vec::with_capacity(6);
    for (lp, ls) in parts {
        let cs = snap_vec3(ls, 0.01).max(Vec3::splat(0.01));
        let mut e = Entity::new(Vec3::ZERO, cs);
        e.pos = world_center + rot * lp;
        e.scale = cs;
        e.set_rot_quat(rot);
        e.subspace = scene.active_subspace;
        e.faces_colors = [color; 6];
        e.faces_tiling = [is_tiling; 6];
        e.density = density;
        e.faces_reflectivity = [reflectivity; 6];
        e.faces_textures = [
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
            texture_path.clone(),
        ];
        scene.entities.push(e.clone());
        new_entities.push(e);
    }

    scene.push_transaction(&new_entities, &[], &[]);
    scene.rebuild_spatial_grid();
    new_entities
}