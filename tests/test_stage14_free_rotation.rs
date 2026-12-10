use anterio::app::{
    apply_entity_resize, compute_resize_axis_oriented, copy_or_cut_selection,
    exact_surface_hit_point, paste_clipboard_entries,
};
use anterio::camera::FpsCamera;
use anterio::controls::{ActionId, ControlsConfig, KeyBind};
use anterio::math::{
    canonical_quat, quat_is_identity, quat_to_euler_deg, snap_entity_nearest_vertex_to_grid,
    snap_quat_orthogonal, Ray,
};
use anterio::net::crypto::derive_server_password_verifier;
use anterio::net::{
    ClientMsg, MultiplayerSession, NetClientEvent, SceneToolCommand, ServerHostConfig,
    ServerHostHandle, ServerMsg, ServerPlayersDatabase,
};
use anterio::physics::PlayerPhysics;
use anterio::render::{PlayerAppearance, PlayerProfile, TextureManager};
use anterio::scene::{ChunkMeshBuilder, DoorType, Entity, Scene, TextureUtils};
use anterio::tools::{
    create_4d_portal_pair_oriented, create_box_oriented, create_room_oriented, create_wall_oriented,
    ensure_unlinked_portal_has_partner, finalize_strip_oriented, perform_cube_cut_ex_oriented,
    perform_multi_cut_ex, perform_slice_ex, restore_cut_portal_partner,
    transform_camera_through_portal, DoorManager,
};
use glam::{Mat3, Quat, Vec3};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use winit::keyboard::KeyCode;

fn assert_has_vertex_on_cm_grid(ent: &Entity) {
    let corners = ent.get_obb_corners();
    let min_err = corners
        .iter()
        .map(|c| {
            let ex = (c.x * 100.0 - (c.x * 100.0).round()).abs();
            let ey = (c.y * 100.0 - (c.y * 100.0).round()).abs();
            let ez = (c.z * 100.0 - (c.z * 100.0).round()).abs();
            ex.max(ey).max(ez)
        })
        .fold(f32::INFINITY, f32::min);
    assert!(
        min_err < 1e-3,
        "Entity at {:?} scale {:?} rot {:?} has no vertex on 0.01m grid (min_err={})",
        ent.pos,
        ent.scale,
        ent.rot,
        min_err
    );
}

#[test]
fn test_free_rotate_nearest_vertex_snapping_and_90_deg_normalization() {
    let mut ent = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 1.0, 0.5));
    // Задаём разные цвета по граням, чтобы проверить перестановку при возврате к 90°
    ent.faces_colors[0] = [1.0, 0.1, 0.1, 1.0, 0.0, 0.0]; // +X: красный
    ent.faces_colors[4] = [0.1, 1.0, 0.1, 1.0, 0.0, 0.0]; // +Z: зелёный
    ent.faces_colors[2] = [0.1, 0.1, 1.0, 1.0, 0.0, 0.0]; // +Y: синий

    // Поворачиваем шагами по 5° (итого 35° вокруг Y, затем 25° вокруг X)
    for _ in 0..7 {
        let dq = Quat::from_rotation_y(5.0f32.to_radians());
        let new_q = snap_quat_orthogonal(dq * ent.rot_quat());
        ent.pos = snap_entity_nearest_vertex_to_grid(ent.pos, ent.scale, new_q, 0.01);
        ent.set_rot_quat(new_q);
        assert_has_vertex_on_cm_grid(&ent);
    }
    for _ in 0..5 {
        let dq = Quat::from_rotation_x(5.0f32.to_radians());
        let new_q = snap_quat_orthogonal(dq * ent.rot_quat());
        ent.pos = snap_entity_nearest_vertex_to_grid(ent.pos, ent.scale, new_q, 0.01);
        ent.set_rot_quat(new_q);
        assert_has_vertex_on_cm_grid(&ent);
    }
    assert!(!ent.is_identity_rot());
    assert!(!ent.is_axis_aligned());
    assert!((ent.scale - Vec3::new(2.0, 1.0, 0.5)).length() < 1e-5);

    // Доворачиваем X обратно до 0° и Y до 90° -> объект должен стать axis-aligned и "запечься" в IDENTITY
    for _ in 0..5 {
        let dq = Quat::from_rotation_x((-5.0f32).to_radians());
        let new_q = snap_quat_orthogonal(dq * ent.rot_quat());
        ent.pos = snap_entity_nearest_vertex_to_grid(ent.pos, ent.scale, new_q, 0.01);
        ent.set_rot_quat(new_q);
    }
    for _ in 0..11 {
        let dq = Quat::from_rotation_y(5.0f32.to_radians());
        let new_q = snap_quat_orthogonal(dq * ent.rot_quat());
        ent.pos = snap_entity_nearest_vertex_to_grid(ent.pos, ent.scale, new_q, 0.01);
        ent.set_rot_quat(new_q);
    }

    assert!(ent.is_axis_aligned());
    let perm = ent
        .bake_orthogonal_rot_to_identity()
        .expect("Orthogonal 90-deg rotation must bake cleanly back to identity");
    assert_eq!(perm.len(), 6);
    assert!(ent.is_identity_rot());
    assert_eq!(quat_to_euler_deg(ent.rot_quat()), [0.0, 0.0, 0.0]);
    // Размер (2.0 по X, 0.5 по Z) после +90° вокруг Y стал (0.5 по X, 2.0 по Z)
    assert!((ent.scale - Vec3::new(0.5, 1.0, 2.0)).length() < 1e-4);
    // Бывшая грань +Z (зелёная) перешла на +X (индекс 0) при +90° вокруг Y
    assert!((ent.faces_colors[0][1] - 1.0).abs() < 1e-4);
    // Все 8 вершин теперь строго на сантиметровой сетке
    for c in ent.get_obb_corners() {
        let err = (c * 100.0 - (c * 100.0).round()).abs().max_element();
        assert!(err < 1e-4, "Corner {:?} not on 0.01m grid after 90-deg snap", c);
    }
}

#[test]
fn test_oriented_local_resize_and_mirror_preserve_rectangular_obb() {
    let mut ent = Entity::new(Vec3::new(1.0, 0.5, 1.0), Vec3::new(2.0, 1.0, 0.4));
    ent.faces_colors[0] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]; // +X красный
    ent.faces_colors[1] = [0.0, 0.0, 1.0, 1.0, 0.0, 0.0]; // -X синий
    let rot = Quat::from_rotation_y(37.0f32.to_radians());
    ent.set_rot_quat(rot);
    ent.pos = snap_entity_nearest_vertex_to_grid(ent.pos, ent.scale, rot, 0.01);

    // Кликаем по широкой локальной грани +Z (мировая нормаль = rot * Vec3::Z)
    let world_norm = rot * Vec3::Z;
    let cam_front = -world_norm;
    let cam_right = rot * Vec3::X;
    let ax_horiz = compute_resize_axis_oriented(
        true,
        false,
        false,
        1,
        world_norm,
        cam_front,
        cam_right,
        ent.rot_quat(),
        KeyCode::ArrowRight,
    );
    let ax_vert = compute_resize_axis_oriented(
        true,
        false,
        false,
        1,
        world_norm,
        cam_front,
        cam_right,
        ent.rot_quat(),
        KeyCode::ArrowUp,
    );
    assert_eq!(ax_horiz, 0); // локальная ширина X
    assert_eq!(ax_vert, 1);  // локальная высота Y

    let old_ent = ent.clone();
    apply_entity_resize(&mut ent, ax_horiz, 0.5, false);
    TextureUtils::preserve_texture_pos(&old_ent, &mut ent);

    // Размер изменился строго по локальной оси X (2.0 -> 2.5), угол сохранён, вершина на сетке
    assert!((ent.scale - Vec3::new(2.5, 1.0, 0.4)).length() < 1e-4);
    assert!(quat_is_identity(ent.rot_quat().inverse() * rot));
    assert_has_vertex_on_cm_grid(&ent);

    // Проверяем, что все рёбра OBB остались строго перпендикулярными (прямоугольность)
    let axes = ent.get_obb().axes();
    assert!(axes[0].dot(axes[1]).abs() < 1e-5);
    assert!(axes[1].dot(axes[2]).abs() < 1e-5);
    assert!(axes[0].dot(axes[2]).abs() < 1e-5);

    // Зеркальное отражение повёрнутого (+30° вокруг Z) блока по мировой оси X даёт -30° вокруг Z
    let mut tilted = Entity::new(Vec3::new(2.0, 1.0, 0.0), Vec3::new(1.0, 0.5, 0.5));
    let q30 = Quat::from_rotation_z(30.0f32.to_radians());
    tilted.set_rot_quat(q30);
    tilted.faces_colors[0] = [1.0, 0.2, 0.2, 1.0, 0.0, 0.0];
    tilted.faces_colors[1] = [0.2, 0.2, 1.0, 1.0, 0.0, 0.0];

    let m = Mat3::from_quat(tilted.rot_quat());
    let mut cols = [m.x_axis, m.y_axis, m.z_axis];
    let mut max_c = -1.0f32;
    let mut flip_ax = 0usize;
    for (i, col) in cols.iter_mut().enumerate() {
        if col.x.abs() > max_c {
            max_c = col.x.abs();
            flip_ax = i;
        }
        col.x = -col.x;
    }
    cols[flip_ax] = -cols[flip_ax];
    let new_m = Mat3::from_cols(cols[0], cols[1], cols[2]);
    let new_q = snap_quat_orthogonal(Quat::from_mat3(&new_m));
    tilted.set_rot_quat(new_q);
    TextureUtils::mirror_entity_data(&mut tilted, flip_ax);

    let expected_axis = tilted.rot_quat() * Vec3::X;
    let expected_q = Quat::from_rotation_z((-30.0f32).to_radians());
    assert!(
        (expected_axis - (expected_q * Vec3::X)).length() < 1e-4
            || (expected_axis + (expected_q * Vec3::X)).length() < 1e-4
    );
}

#[test]
fn test_oriented_tools_wall_box_room_strip_cube_cut_slice_portal() {
    let mut scene = Scene::new();
    let basis_q = Quat::from_rotation_y(30.0f32.to_radians());
    let origin = Vec3::new(2.0, 0.0, -1.0);

    // 1. Ориентированная стена в локальном базисе basis_q
    let wall = create_wall_oriented(
        &mut scene,
        origin,
        basis_q,
        Vec3::ZERO,
        Vec3::new(4.0, 3.0, 0.0),
        0.2,
        Some(Vec3::Z),
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    assert!(quat_is_identity(wall.rot_quat().inverse() * basis_q));
    assert!((wall.scale - Vec3::new(4.0, 3.0, 0.2)).length() < 1e-4);

    // 2. Разрез (Slice) повёрнутой стены её локальной плоскостью X
    let slice_n = (basis_q * Vec3::X).normalize();
    let (s_added, s_removed) = perform_slice_ex(&mut scene, wall.pos, slice_n, &[wall.clone()]);
    assert_eq!(s_removed.len(), 1);
    assert_eq!(s_added.len(), 2);
    for (frag, _) in &s_added {
        assert!(quat_is_identity(frag.rot_quat().inverse() * basis_q));
        assert!((frag.scale.x - 2.0).abs() < 1e-4);
    }

    // 3. Ориентированный вырез (MultiCut) в повёрнутой коробке
    let box_ent = create_box_oriented(
        &mut scene,
        Vec3::new(-4.0, 1.5, 0.0),
        Vec3::new(4.0, 3.0, 0.2),
        basis_q,
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    let cut_p1 = box_ent.local_to_world_point(Vec3::new(-0.5, -0.5, 0.1));
    let cut_p2 = box_ent.local_to_world_point(Vec3::new(0.5, 0.5, 0.1));
    let (mc_added, mc_removed) = perform_multi_cut_ex(
        &mut scene,
        cut_p1,
        cut_p2,
        basis_q * Vec3::Z,
        &[box_ent],
    );
    assert_eq!(mc_removed.len(), 1);
    assert_eq!(mc_added.len(), 4);
    for (frag, _) in &mc_added {
        assert!(quat_is_identity(frag.rot_quat().inverse() * basis_q));
    }

    // 4. Ориентированный вырез кубом (CubeCut)
    let big_box = create_box_oriented(
        &mut scene,
        Vec3::new(0.0, 1.0, 8.0),
        Vec3::splat(2.0),
        basis_q,
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    let mut filter = std::collections::HashSet::new();
    filter.insert(big_box.uid.clone());
    let (cc_added, cc_removed) = perform_cube_cut_ex_oriented(
        &mut scene,
        big_box.pos,
        Vec3::splat(1.0),
        basis_q,
        Some(&filter),
    );
    assert_eq!(cc_removed.len(), 1);
    let vol_sum: f32 = cc_added
        .iter()
        .map(|(f, _)| f.scale.x * f.scale.y * f.scale.z)
        .sum();
    assert!((vol_sum - 7.0).abs() < 1e-3);

    // 5. Ориентированная комната и полоса
    let room = create_room_oriented(
        &mut scene,
        Vec3::new(12.0, 1.5, 0.0),
        Vec3::new(4.0, 3.0, 4.0),
        basis_q,
        0.1,
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    assert_eq!(room.len(), 6);
    assert!(room.iter().all(|e| quat_is_identity(e.rot_quat().inverse() * basis_q)));

    let strip = finalize_strip_oriented(
        &mut scene,
        Vec3::new(-10.0, 0.0, 10.0),
        basis_q,
        &[Vec3::ZERO, Vec3::new(3.0, 0.0, 0.0), Vec3::new(3.0, 0.0, 2.0)],
        Vec3::Y,
        2.5,
        0.1,
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    assert_eq!(strip.len(), 2);
    assert!(strip.iter().all(|e| quat_is_identity(e.rot_quat().inverse() * basis_q)));

    // 6. Ориентированный 4D-портал (наклонён на 30° по Y и 20° по X)
    let p_rot = basis_q * Quat::from_rotation_x(20.0f32.to_radians());
    let p1 = origin + p_rot * Vec3::new(-0.5, 0.0, 0.0);
    let p2 = origin + p_rot * Vec3::new(0.5, 2.0, 0.0);
    let (pa, pb) = create_4d_portal_pair_oriented(&mut scene, p1, p2, p_rot * Vec3::Z, p_rot, 1)
        .expect("Oriented 4D portal pair creation failed");
    assert!(quat_is_identity(pa.rot_quat().inverse() * p_rot));
    let (_np, nf, nu, _, _) = transform_camera_through_portal(
        &pa,
        &pb,
        pa.pos + p_rot * Vec3::Z,
        -(p_rot * Vec3::Z),
        p_rot * Vec3::Y,
    );
    assert!((nf.length() - 1.0).abs() < 1e-4 && (nu.length() - 1.0).abs() < 1e-4);
    assert!(nf.dot(nu).abs() < 1e-4);
}

#[test]
fn test_obb_raycast_slope_physics_and_tilted_door() {
    let mut scene = Scene::new();

    // Рампа длиной 6м, толщиной 0.2м, шириной 2м, наклонена на +25° вокруг X (подъём от +Z к -Z)
    let mut ramp = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(2.0, 0.2, 6.0));
    let q_ramp = Quat::from_rotation_x(25.0f32.to_radians());
    ramp.set_rot_quat(q_ramp);
    ramp.pos = snap_entity_nearest_vertex_to_grid(ramp.pos, ramp.scale, q_ramp, 0.01);
    let ramp_uid = ramp.uid.clone();
    scene.add_entity(ramp.clone(), false);

    // 1. Луч через пустой угол раздутого AABB (над опущенным +Z-краем) не должен задевать OBB
    let (_aabb_min, aabb_max) = ramp.get_aabb();
    let miss_ray = Ray::new(Vec3::new(-3.0, aabb_max.y - 0.05, aabb_max.z - 0.05), Vec3::X);
    assert!(
        scene.raycast(&miss_ray, false, None).is_none(),
        "Ray hit AABB corner outside actual tilted OBB!"
    );

    // Рейкаст прямо в центр рампы попадает в наклонную верхнюю грань
    let hit_ray = Ray::new(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y);
    let (idx, dist, norm) = scene.raycast(&hit_ray, false, None).expect("Ray must hit tilted ramp");
    assert_eq!(scene.entities[idx].uid, ramp_uid);
    let hit_pt = exact_surface_hit_point(&scene.entities[idx], &hit_ray, dist, norm);
    let expected_top = q_ramp * Vec3::Y;
    assert!((norm - expected_top).length() < 1e-3);
    assert!(((hit_pt - ramp.pos).dot(expected_top) - 0.1).abs() < 1e-3);

    // 2. Мешер чанков строит нормали строго по кватерниону
    let mut tex_mgr = TextureManager::new();
    let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &scene.entities,
        &scene.entities,
        &mut tex_mgr,
        &anterio::render::LightmapLayout::empty(),
    );
    let has_tilted_normal = batches
        .values()
        .flat_map(|(v, _)| v.iter())
        .any(|v| (Vec3::from_array(v.normal) - expected_top).length() < 1e-3);
    assert!(has_tilted_normal, "ChunkMeshBuilder did not emit rotated OBB normals");

    // 3. Физика: игрок начинает стоять на нижней половине рампы (z=2.0) и бежит вперёд (-Z) вверх по склону (0.75 с -> z ~ -1.75)
    let mut cam = FpsCamera::new(Vec3::new(0.0, 2.55, 2.0));
    let mut phys = PlayerPhysics::new();
    for _ in 0..45 {
        phys.update_with_portals(&mut cam, &mut scene, true, false, false, false, false, false, false, 1.0 / 60.0);
    }
    assert!(cam.pos.z < -1.0, "Player did not move forward up the ramp: pos={:?}", cam.pos);
    assert!(cam.pos.y > 4.0, "Player did not climb up tilted ramp: pos={:?}", cam.pos);
    assert!(phys.is_grounded, "Player should remain grounded at top of ramp");

    // Спуск назад (+Z) по той же наклонной рампе без проваливания и без отрыва от склона
    let peak_y = cam.pos.y;
    for _ in 0..30 {
        phys.update_with_portals(&mut cam, &mut scene, false, true, false, false, false, false, false, 1.0 / 60.0);
    }
    assert!(cam.pos.z > -0.2 && cam.pos.y < peak_y - 0.5, "Player did not walk down ramp: pos={:?}", cam.pos);
    assert!(phys.is_grounded, "Player lost ground contact walking down slope");

    // 4. Предварительно повёрнутая под 35° дверь корректно открывается и закрывается
    let mut door_scene = Scene::new();
    let mut door = Entity::new(Vec3::new(0.0, 1.05, 0.0), Vec3::new(1.0, 2.1, 0.1));
    let dq = Quat::from_rotation_y(35.0f32.to_radians());
    door.set_rot_quat(dq);
    door.is_door = true;
    door.door_type = DoorType::Swing;
    door.hinge_edge = 3; // левая вертикальная петля
    let d_uid = door.uid.clone();
    door_scene.add_entity(door, false);

    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut door_scene, &d_uid, 0.0);
    assert_eq!(dm.door_animations.len(), 1);
    for _ in 0..10 {
        dm.update(&mut door_scene, 0.05);
    }
    let opened = door_scene.get_entity_by_uid(&d_uid).unwrap();
    assert!(opened.door_open);
    assert_has_vertex_on_cm_grid(opened);
    let ang_diff = opened.rot_quat().angle_between(Quat::from_rotation_y((35.0f32 + 90.0).to_radians()));
    assert!(ang_diff < 0.02, "Tilted swinging door angle wrong: {}", ang_diff.to_degrees());
}

#[test]
fn test_single_portal_protection_and_clipboard_restore() {
    let mut scene = Scene::new();
    let (pa, pb) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.0, 2.0, 0.0),
        Vec3::Z,
        Quat::IDENTITY,
        1,
    )
    .unwrap();
    let pa_uid = pa.uid.clone();
    let _pb_uid = pb.uid.clone();

    // Переводим в одномирный локальный портал в подпространстве #0
    assert!(anterio::tools::convert_portal_to_same_subspace(&mut scene, &pa_uid, 0));
    assert_eq!(scene.entities.len(), 2);

    // Вырезаем вторую часть (B) в буфер обмена -> в сцене временно остаётся только (A) без пары
    let part_b = scene
        .entities
        .iter()
        .find(|e| e.uid != pa_uid)
        .unwrap()
        .clone();
    let (mut clip, removed) = copy_or_cut_selection(&mut scene, &[part_b], true);
    assert_eq!(removed.len(), 1);
    assert_eq!(scene.entities.len(), 1);
    assert!(clip[0].cut_local_partner_uid.as_deref() == Some(pa_uid.as_str()));
    assert!(scene.get_entity_by_uid(&pa_uid).unwrap().portal_target_uid.is_none());

    // 1. Восстановление из буфера (имитация отмены переноса / сохранения / переключения режима)
    let partner_uid = clip[0].cut_local_partner_uid.take().unwrap();
    let restored = restore_cut_portal_partner(&mut scene, &clip[0].snapshot, &partner_uid)
        .expect("Must restore cut portal partner");
    assert_eq!(scene.entities.len(), 2);
    assert_eq!(restored.0.portal_target_uid.as_deref(), Some(restored.1.uid.as_str()));
    assert_eq!(restored.1.portal_target_uid.as_deref(), Some(restored.0.uid.as_str()));
    assert_eq!(restored.0.subspace, restored.1.subspace);

    // 2. Обычная вставка (Ctrl+V) после повторного вырезания тоже корректно связывает
    let part_b2 = scene
        .entities
        .iter()
        .find(|e| e.uid != pa_uid)
        .unwrap()
        .clone();
    let (mut clip2, _) = copy_or_cut_selection(&mut scene, &[part_b2], true);
    let pasted = paste_clipboard_entries(
        &mut scene,
        &mut clip2,
        0,
        Some((Vec3::new(5.0, 0.0, 2.0), Vec3::Y)),
        Vec3::ZERO,
        0.1,
    );
    assert_eq!(pasted.len(), 1);
    assert_eq!(scene.entities.len(), 2);
    assert!(scene.get_entity_by_uid(&pa_uid).unwrap().portal_target_uid.is_some());

    // 3. Если остался одиночный портал без буфера обмена — ensure_unlinked_portal_has_partner создаёт парный в том же мире
    let p_orphan = scene
        .entities
        .iter()
        .find(|e| e.uid != pa_uid)
        .unwrap()
        .clone();
    let _ = copy_or_cut_selection(&mut scene, &[p_orphan], true);
    assert_eq!(scene.entities.len(), 1);
    let (src_u, new_partner) = ensure_unlinked_portal_has_partner(&mut scene, &pa_uid)
        .expect("Orphan portal must automatically get a partner");
    assert_eq!(scene.entities.len(), 2);
    assert_eq!(src_u.subspace, new_partner.subspace);
    assert!((src_u.pos - new_partner.pos).length() >= 0.9);
}

#[test]
fn test_controls_free_rotate_and_door_flip_no_conflicts() {
    let cfg = ControlsConfig::default();
    let empty_keys = std::collections::HashSet::new();
    assert_eq!(
        cfg.find_conflicting_active_actions(
            KeyCode::KeyT,
            ActionId::ToggleFreeRotate.context_mask(),
            &empty_keys,
            true,
            false,
            false,
        ),
        vec![ActionId::ToggleFreeRotate]
    );
    assert_eq!(
        cfg.find_conflicting_active_actions(
            KeyCode::KeyT,
            ActionId::DoorFlipState.context_mask(),
            &empty_keys,
            false,
            false,
            true,
        ),
        vec![ActionId::DoorFlipState]
    );
    assert_eq!(
        cfg.get(ActionId::ToggleFreeRotate),
        Some(KeyBind::chord(KeyCode::KeyT, true, false, false))
    );
    assert_eq!(
        cfg.get(ActionId::DoorFlipState),
        Some(KeyBind::chord(KeyCode::KeyT, false, false, true))
    );
    assert_eq!(
        cfg.get(ActionId::SelectSwitchAxis),
        Some(KeyBind::solo(KeyCode::KeyQ))
    );

    let keys_empty = std::collections::HashSet::new();
    assert!(cfg.matches_discrete_press(
        ActionId::SelectResetRotation,
        KeyCode::KeyR,
        anterio::controls::CTX_TOOL_SELECT,
        &keys_empty,
        true,
        false,
        false,
    ));
    assert!(cfg.matches_discrete_press(
        ActionId::SelectResetRotation,
        KeyCode::KeyR,
        anterio::controls::CTX_TOOL_SELECT,
        &keys_empty,
        true,
        true,
        false,
    ));
}

#[test]
fn test_multiplayer_free_rotate_and_oriented_tools_sync() {
    let prof_host = PlayerProfile {
        nickname: "RotHost".to_string(),
        password: "hp".to_string(),
        appearance: PlayerAppearance::default(),
    };
    let prof_cli = PlayerProfile {
        nickname: "RotClient".to_string(),
        password: "cp".to_string(),
        appearance: PlayerAppearance::default(),
    };

    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        eos_options: None,
        server_name: "OBB Sync World".to_string(),
        password_plain: "pw".to_string(),
        max_players: 8,
        world_archive_path: None,
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: prof_host.nickname.clone(),
        owner_verifier: prof_host.current_verifier(),
        owner_appearance: prof_host.appearance.clone(),
        owner_pos: [0.0, 1.8, 5.0],
        owner_yaw: -90.0,
        owner_pitch: 0.0,
        owner_subspace: 0,
        sun_angle_time: 90.0,
        sun_angle_tilt: 20.0,
        sun_rotation_y: 0.0,
        sun_speed: 0.25,
        creative_mode: true,
        fog_distance: 100.0,
        default_thickness: 0.1,
    };

    let host =
        ServerHostHandle::start_with_media(cfg, Vec::new(), HashMap::new(), HashMap::new())
            .unwrap();
    let addr = host.bind_addr.to_string();
    let mut host_sess = MultiplayerSession::from_host(host);
    let mut cli_sess = MultiplayerSession::connect_remote(
        addr,
        derive_server_password_verifier("pw"),
        prof_cli,
        Vec::new(),
    );

    let wait_conn = |s: &mut MultiplayerSession| {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(3) {
            for ev in s.poll_events() {
                if let NetClientEvent::Connected { .. } = ev {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        panic!("Timeout connecting");
    };
    wait_conn(&mut host_sess);
    wait_conn(&mut cli_sess);

    // Клиент создаёт повёрнутый на 25° куб
    let q25 = canonical_quat(Quat::from_rotation_y(25.0f32.to_radians()));
    cli_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateCube {
        subspace: 0,
        center: [0.0, 1.0, 0.0],
        size: [2.0, 1.0, 0.5],
        rot: q25.to_array(),
        color: [1.0; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
        inherit_from_uid: None,
    }));

    let wait_delta = |s: &mut MultiplayerSession| -> Option<(Vec<_>, Vec<_>)> {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(3) {
            for ev in s.poll_events() {
                if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { added, modified, .. }) = ev {
                    return Some((added, modified));
                }
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        None
    };

    let (added, _) = wait_delta(&mut host_sess).expect("Host did not receive tilted cube");
    assert_eq!(added.len(), 1);
    let cube_uid = added[0].uid.clone();
    assert!(!added[0].to_entity().is_identity_rot());

    // Клиент докручивает куб на +65° вокруг Y (25° + 65° = ровно 90°)
    cli_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::FreeRotateSelection {
        subspace: 0,
        uids: vec![cube_uid.clone()],
        axis: 1,
        delta_deg: 65.0,
    }));

    let (_, modified) = wait_delta(&mut host_sess).expect("Host did not receive FreeRotate delta");
    assert_eq!(modified.len(), 1);
    let baked_ent = modified[0].to_entity();
    assert!(
        baked_ent.is_identity_rot(),
        "90-deg server rotation must bake to identity! got rot={:?}",
        baked_ent.rot
    );
    assert!((baked_ent.scale - Vec3::new(0.5, 1.0, 2.0)).length() < 1e-4);

    cli_sess.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_group_rotation_around_common_center() {
    let mut b1 = Entity::new(Vec3::new(-2.0, 1.0, 0.0), Vec3::splat(1.0));
    let mut b2 = Entity::new(Vec3::new(2.0, 1.0, 0.0), Vec3::splat(1.0));
    let (mn1, mx1) = b1.get_aabb();
    let (mn2, mx2) = b2.get_aabb();
    let pivot = (mn1.min(mn2) + mx1.max(mx2)) * 0.5;
    assert!((pivot - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5);

    let dq = Quat::from_rotation_y(30.0f32.to_radians());
    for ent in [&mut b1, &mut b2] {
        let new_q = snap_quat_orthogonal(dq * ent.rot_quat());
        let raw_pos = pivot + dq * (ent.pos - pivot);
        ent.pos = snap_entity_nearest_vertex_to_grid(raw_pos, ent.scale, new_q, 0.01);
        ent.set_rot_quat(new_q);
        assert_has_vertex_on_cm_grid(ent);
    }

    let dist_after = (b1.pos - b2.pos).length();
    assert!((dist_after - 4.0).abs() < 0.02, "Group distance drifted: {}", dist_after);
    assert!((b1.pos.z - -b2.pos.z).abs() < 0.02);
}

#[test]
fn test_select_reset_rotation_action_restores_canonical_grid() {
    let mut ent = Entity::new(Vec3::new(3.0, 1.0, 3.0), Vec3::new(2.0, 1.0, 0.6));
    let dq = Quat::from_rotation_y(22.5f32.to_radians()) * Quat::from_rotation_x(17.0f32.to_radians());
    ent.set_rot_quat(dq);
    ent.pos = snap_entity_nearest_vertex_to_grid(ent.pos, ent.scale, ent.rot_quat(), 0.01);
    assert!(!ent.is_identity_rot());

    // 1. Притяжение к ближайшим 90°
    let near_90_q = anterio::math::snap_quat_to_nearest_orthogonal(ent.rot_quat());
    ent.set_rot_quat(near_90_q);
    assert!(ent.is_axis_aligned());
    ent.bake_orthogonal_rot_to_identity();
    assert!(ent.is_identity_rot());
    assert_has_vertex_on_cm_grid(&ent);

    // 2. Сброс произвольного поворота строго в 0°/0°/0°
    ent.set_rot_quat(Quat::from_rotation_z(41.0f32.to_radians()));
    assert!(!ent.is_identity_rot());
    ent.set_rot_quat(Quat::IDENTITY);
    let (clean_p, clean_s) = anterio::math::snap_bounds_to_grid_3d(ent.pos, ent.scale, 0.01);
    ent.pos = clean_p;
    ent.scale = clean_s;
    assert!(ent.is_identity_rot());
    assert_has_vertex_on_cm_grid(&ent);
}