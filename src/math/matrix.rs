use glam::{Mat4, Vec3, Vec4};

pub fn perspective(fov_y_deg: f32, aspect: f32, z_near: f32, z_far: f32) -> Mat4 {
    Mat4::perspective_rh_gl(fov_y_deg.to_radians(), aspect, z_near, z_far)
}

pub fn ortho_2d(left: f32, right: f32, bottom: f32, top: f32) -> Mat4 {
    Mat4::orthographic_rh_gl(left, right, bottom, top, -1.0, 1.0)
}

pub fn look_at(eye: Vec3, target: Vec3, up: Vec3) -> Mat4 {
    Mat4::look_at_rh(eye, target, up)
}

pub fn unproject(
    win_x: f32,
    win_y: f32,
    win_z: f32,
    view: Mat4,
    proj: Mat4,
    viewport: (f32, f32, f32, f32),
) -> Option<Vec3> {
    let x = (win_x - viewport.0) / viewport.2 * 2.0 - 1.0;
    let y = (win_y - viewport.1) / viewport.3 * 2.0 - 1.0;
    let z = 2.0 * win_z - 1.0;
    let clip_pos = Vec4::new(x, y, z, 1.0);

    let inv_pv = (proj * view).inverse();
    let world_pos = inv_pv * clip_pos;
    if world_pos.w == 0.0 {
        return None;
    }
    Some(world_pos.truncate() / world_pos.w)
}

pub fn project(
    world_pos: Vec3,
    view: Mat4,
    proj: Mat4,
    viewport: (f32, f32, f32, f32),
) -> Option<(f32, f32, f32)> {
    let clip = proj * view * Vec4::new(world_pos.x, world_pos.y, world_pos.z, 1.0);
    if clip.w == 0.0 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    let win_x = viewport.0 + (ndc.x + 1.0) * 0.5 * viewport.2;
    let win_y = viewport.1 + (ndc.y + 1.0) * 0.5 * viewport.3;
    let win_z = (ndc.z + 1.0) * 0.5;
    Some((win_x, win_y, win_z))
}