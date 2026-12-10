use anterio::camera::{CameraManager, CameraPath, FpsCamera};
use anterio::io::{ExportManager, ProjectFile, ProjectSceneData};
use anterio::math::Ray;
use anterio::physics::PlayerPhysics;
use anterio::render::{LightmapBaker, TextureManager, LIGHTMAP_ATLAS_SIZE};
use anterio::scene::{ChunkMeshBuilder, Entity, LightWorker, Scene};
use anterio::tools::{
    check_portal_crossing, compute_portal_transform, convert_portal_to_same_subspace,
    create_4d_portal_pair_oriented, create_linked_partner_portal, create_room_geometry,
    delete_entities_with_portals, find_player_portal_crossings, is_ground_level_portal,
    perform_cube_cut_ex_oriented, perform_multi_cut_ex, perform_slice_ex,
    resolve_portal_pair_indices, set_portal_endpoint,
    split_same_subspace_portal_to_interdimensional, swap_portal_sides,
    sync_portal_partner_dimensions, sync_portal_partner_geometry, toggle_portal_bidirectional,
    transform_camera_through_portal,
};
use glam::Vec3;

#[test]
fn test_subspace_and_portal_backward_compatibility_and_roundtrip() {
    let legacy_json = r#"{
      "version": "2",
      "player": {
        "pos": [0.0, 1.8, 5.0],
        "yaw": -90.0,
        "pitch": 0.0,
        "lantern_radius": 15.0,
        "creative_mode": true,
        "fly_speed": 5.0
      },
      "environment": { "sun_time": 90.0, "sun_rotation": 0.0, "sun_speed": 0.25 },
      "entities": [
        { "uid": "old-wall", "position": [0.0, 1.5, 0.0], "scale": [4.0, 3.0, 0.2] }
      ],
      "settings": { "default_thickness": 0.1, "fog_distance": 100.0, "limit_fps": true }
    }"#;

    let parsed: ProjectSceneData = serde_json::from_str(legacy_json).expect("Legacy JSON must deserialize");
    assert_eq!(parsed.player.active_subspace, 0);
    assert_eq!(parsed.entities[0].subspace, 0);
    assert!(!parsed.entities[0].is_portal);

    let mut scene = Scene::new();
    scene.active_subspace = 2;
    let mut portal_a = Entity::new(Vec3::new(0.0, 1.2, 0.0), Vec3::new(1.5, 2.4, 0.1));
    portal_a.subspace = 2;
    portal_a.is_portal = true;
    portal_a.portal_target_subspace = 5;
    portal_a.portal_normal = [0.0, 0.0, 1.0];
    let uid_a = portal_a.uid.clone();
    scene.add_entity(portal_a, false);

    let (_, portal_b) = create_linked_partner_portal(&mut scene, &uid_a, 5).expect("Partner must be created");
    let uid_b = portal_b.uid.clone();

    let tmp = std::env::temp_dir().join("test_stage11_portals_roundtrip.ant");
    let path_str = tmp.to_string_lossy().to_string();
    let mut tex_mgr = TextureManager::new();
    let cine = CameraManager::new();

    let envs = [anterio::config::SubspaceEnv {
        sun_time: 90.0,
        sun_tilt: 20.0,
        sun_rotation: 0.0,
        sun_speed: 0.25,
    }; 10];
    ProjectFile::save_project_with_subspaces_ex(
        &path_str,
        &mut scene,
        Vec3::new(0.0, 1.8, 3.0),
        -90.0,
        0.0,
        false,
        5.0,
        15.0,
        envs,
        [false; 10],
        0.1,
        100.0,
        true,
        &cine,
        &[],
        &tex_mgr,
        None,
        None,
    )
    .expect("Save failed");

    let mut loaded_scene = Scene::new();
    let mut loaded_cine = CameraManager::new();
    let data = ProjectFile::load_project(&path_str, &mut loaded_scene, &mut tex_mgr, &mut loaded_cine)
        .expect("Load failed");

    assert_eq!(data.player.active_subspace, 2);
    assert_eq!(loaded_scene.active_subspace, 2);
    let la = loaded_scene.get_entity_by_uid(&uid_a).unwrap();
    let lb = loaded_scene.get_entity_by_uid(&uid_b).unwrap();
    assert!(la.is_portal && lb.is_portal);
    assert_eq!(la.subspace, 2);
    assert_eq!(la.portal_target_subspace, 5);
    assert_eq!(la.portal_target_uid.as_deref(), Some(uid_b.as_str()));
    assert_eq!(lb.subspace, 5);
    assert_eq!(lb.portal_target_subspace, 2);
    assert_eq!(lb.portal_target_uid.as_deref(), Some(uid_a.as_str()));
    assert_eq!(lb.portal_normal, [0.0, 0.0, -1.0]);

    let _ = std::fs::remove_file(tmp);
}

#[test]
fn test_subspace_spatial_raycast_chunk_and_edit_isolation() {
    let mut scene = Scene::new();

    let mut wall_sub0 = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    wall_sub0.subspace = 0;
    let uid0 = wall_sub0.uid.clone();

    let mut wall_sub3 = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    wall_sub3.subspace = 3;
    let uid3 = wall_sub3.uid.clone();

    scene.add_entity(wall_sub0, false);
    scene.add_entity(wall_sub3.clone(), false);

    let ray = Ray::new(Vec3::new(0.0, 1.5, 5.0), Vec3::NEG_Z);

    scene.active_subspace = 0;
    let hit0 = scene.raycast_fast(&ray, true, 100.0).unwrap();
    assert_eq!(scene.entities[hit0.0].uid, uid0);

    scene.active_subspace = 3;
    let hit3 = scene.raycast_fast(&ray, true, 100.0).unwrap();
    assert_eq!(scene.entities[hit3.0].uid, uid3);

    scene.active_subspace = 7;
    assert!(scene.raycast_fast(&ray, true, 100.0).is_none());

    let mut tex_mgr = TextureManager::new();
    let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &scene.entities,
        &scene.entities,
        &mut tex_mgr,
        &anterio::render::LightmapLayout::empty(),
    );
    let total_verts: usize = batches.values().map(|(v, _)| v.len()).sum();
    assert_eq!(total_verts, 72, "Walls in different subspaces clipped each other!");

    scene.active_subspace = 3;
    let (sl_added_ex, sl_removed) = perform_slice_ex(&mut scene, Vec3::ZERO, Vec3::X, &[wall_sub3]);
    let sl_added: Vec<Entity> = sl_added_ex.into_iter().map(|(e, _)| e).collect();
    assert_eq!(sl_removed.len(), 1);
    assert_eq!(sl_added.len(), 2);
    assert!(sl_added.iter().all(|e| e.subspace == 3));
    assert!(scene.get_entity_by_uid(&uid0).is_some(), "Subspace 0 wall was altered!");

    let (cut_added, _) = perform_multi_cut_ex(
        &mut scene,
        Vec3::new(-1.0, 0.5, 0.1),
        Vec3::new(-0.2, 2.0, 0.1),
        Vec3::Z,
        &sl_added,
    );
    assert!(cut_added.iter().all(|(e, _)| e.subspace == 3));

    let (cube_added, _) = perform_cube_cut_ex_oriented(
        &mut scene,
        Vec3::new(1.0, 1.5, 0.0),
        Vec3::splat(0.6),
        glam::Quat::IDENTITY,
        None,
    );
    assert!(cube_added.iter().all(|(e, _)| e.subspace == 3));
    assert!(scene.get_entity_by_uid(&uid0).is_some());
}

#[test]
fn test_portal_transform_math_straight_90_180_and_floor_wall() {
    let mut pa = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(2.0, 3.0, 0.1));
    pa.portal_normal = [0.0, 0.0, 1.0];
    let mut pb = Entity::new(Vec3::new(50.0, 1.5, -20.0), Vec3::new(2.0, 3.0, 0.1));
    pb.portal_normal = [0.0, 0.0, -1.0];

    let (np1, nf1, _, yaw1, pitch1) =
        transform_camera_through_portal(&pa, &pb, Vec3::new(0.3, 1.8, -0.1), Vec3::NEG_Z, Vec3::Y);
    assert!((np1 - Vec3::new(50.3, 1.8, -20.1)).length() < 1e-4);
    assert!((nf1 - Vec3::NEG_Z).length() < 1e-4);
    assert!((yaw1 - -90.0).abs() < 1e-3);
    assert!(pitch1.abs() < 1e-3);

    let mut pb_90 = Entity::new(Vec3::new(10.0, 1.5, 10.0), Vec3::new(0.1, 3.0, 2.0));
    pb_90.portal_normal = [1.0, 0.0, 0.0];
    let (np2, nf2, _, yaw2, _) =
        transform_camera_through_portal(&pa, &pb_90, Vec3::new(0.0, 1.8, -0.2), Vec3::NEG_Z, Vec3::Y);
    assert!((np2 - Vec3::new(10.2, 1.8, 10.0)).length() < 1e-4);
    assert!((nf2 - Vec3::X).length() < 1e-4);
    assert!(yaw2.abs() < 1e-3);

    let mut pb_180 = Entity::new(Vec3::new(0.0, 1.5, 20.0), Vec3::new(2.0, 3.0, 0.1));
    pb_180.portal_normal = [0.0, 0.0, 1.0];
    let (np3, nf3, _, yaw3, _) =
        transform_camera_through_portal(&pa, &pb_180, Vec3::new(0.4, 1.8, -0.2), Vec3::NEG_Z, Vec3::Y);
    assert!((np3 - Vec3::new(-0.4, 1.8, 20.2)).length() < 1e-4);
    assert!((nf3 - Vec3::Z).length() < 1e-4);
    assert!((yaw3 - 90.0).abs() < 1e-3);

    let mut p_floor = Entity::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 0.05, 2.0));
    p_floor.portal_normal = [0.0, 1.0, 0.0];
    p_floor.portal_up = [0.0, 0.0, -1.0];
    let mut p_wall = Entity::new(Vec3::new(0.0, 3.0, 0.0), Vec3::new(0.1, 2.0, 2.0));
    p_wall.portal_normal = [1.0, 0.0, 0.0];
    p_wall.portal_up = [0.0, 1.0, 0.0];

    let m_fw = compute_portal_transform(&p_floor, &p_wall);
    let fall_vel = Vec3::new(0.0, -10.0, 0.0);
    let out_vel = m_fw.transform_vector3(fall_vel);
    assert!((out_vel - Vec3::new(10.0, 0.0, 0.0)).length() < 1e-4);
}

#[test]
fn test_adventure_physics_tardis_booth_walk_through_and_return() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    let wall_back_booth = Entity::new(Vec3::new(0.0, 1.5, -0.8), Vec3::new(2.4, 3.0, 0.2));
    let wall_front_booth = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(2.4, 3.0, 0.1));
    scene.add_entity(wall_back_booth, false);
    scene.add_entity(wall_front_booth.clone(), false);

    let _ = perform_multi_cut_ex(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.05),
        Vec3::new(0.8, 2.4, 0.05),
        Vec3::Z,
        &[wall_front_booth],
    );
    let (_portal_a, portal_b) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.05),
        Vec3::new(0.8, 2.4, 0.05),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .expect("Portal creation must succeed");

    let uid_b = portal_b.uid.clone();
    if let Some(pb) = scene.get_entity_by_uid_mut(&uid_b) {
        pb.pos = Vec3::new(100.0, 1.2, 0.0);
        pb.portal_normal = [0.0, 0.0, -1.0];
    }
    let mut hall_floor = Entity::new(Vec3::new(100.0, -0.1, -15.0), Vec3::new(40.0, 0.2, 40.0));
    hall_floor.subspace = 1;
    scene.add_entity(hall_floor, false);
    scene.rebuild_spatial_grid();

    let mut physics = PlayerPhysics::new();
    let mut camera = FpsCamera::new(Vec3::new(0.0, 1.8, 1.2));
    camera.yaw = -90.0;

    let mut transitioned_to_1 = false;
    for _ in 0..40 {
        let (_, tr) = physics.update_with_portals(
            &mut camera,
            &mut scene,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            0.03,
        );
        if let Some(t) = tr {
            assert_eq!(t.src_subspace, 0);
            assert_eq!(t.dst_subspace, 1);
            transitioned_to_1 = true;
        }
    }

    assert!(transitioned_to_1, "Player must smoothly walk into portal A and enter Subspace 1");
    assert_eq!(scene.active_subspace, 1);
    assert!((camera.pos.x - 100.0).abs() < 0.2);
    assert!(camera.pos.z < -0.3);

    camera.yaw = 90.0;
    camera.update_vectors();
    let mut returned_to_0 = false;
    for _ in 0..50 {
        let (_, tr) = physics.update_with_portals(
            &mut camera,
            &mut scene,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            0.03,
        );
        if let Some(t) = tr {
            assert_eq!(t.src_subspace, 1);
            assert_eq!(t.dst_subspace, 0);
            returned_to_0 = true;
        }
    }
    assert!(returned_to_0, "Player must return back to Subspace 0 through Portal B");
    assert_eq!(scene.active_subspace, 0);
    assert!(camera.pos.x.abs() < 0.5 && camera.pos.z > 0.0);
}

#[test]
fn test_portal_crossing_side_rejection_and_cascade_delete_undo() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    let wall = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.1));
    scene.add_entity(wall.clone(), false);

    let _ = perform_multi_cut_ex(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.05),
        Vec3::new(0.8, 2.2, 0.05),
        Vec3::Z,
        &[wall],
    );
    let (portal_a, portal_b) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.05),
        Vec3::new(0.8, 2.2, 0.05),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();

    assert!(check_portal_crossing(
        Vec3::new(1.5, 1.5, 0.2),
        Vec3::new(1.5, 1.5, -0.2),
        0,
        &scene.entities
    )
    .is_none());
    assert!(check_portal_crossing(
        Vec3::new(0.0, 1.5, -0.2),
        Vec3::new(0.0, 1.5, 0.2),
        0,
        &scene.entities
    )
    .is_none());

    let removed = delete_entities_with_portals(&mut scene, &[portal_a.uid.clone()]);
    assert_eq!(removed.len(), 2, "Cascade delete must remove both paired portals");
    assert!(scene.get_entity_by_uid(&portal_a.uid).is_none());
    assert!(scene.get_entity_by_uid(&portal_b.uid).is_none());

    scene.undo();
    assert!(scene.get_entity_by_uid(&portal_a.uid).is_some());
    assert!(scene.get_entity_by_uid(&portal_b.uid).is_some());
}

#[test]
fn test_lightmap_and_light_worker_isolation_between_subspaces() {
    let mut scene = Scene::new();

    let _room0 = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(6.0, 3.0, 6.0),
        0.1,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let mut red_lamp = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::splat(0.4));
    red_lamp.subspace = 0;
    red_lamp.faces_colors = [[1.0, 0.05, 0.05, 1.0, 1.0, 0.0]; 6];
    scene.add_entity(red_lamp, false);

    let mut floor1 = Entity::new(Vec3::new(0.0, 0.05, 0.0), Vec3::new(4.0, 0.1, 4.0));
    floor1.subspace = 1;
    let floor1_uid = floor1.uid.clone();
    scene.add_entity(floor1, false);

    let lw = LightWorker::new();
    lw.sync_now(&scene.entities, Vec3::new(0.0, 1.8, 0.0), &[]);
    {
        let st = lw.state.read();
        assert_eq!(st.for_subspace(0).visible_lights.len(), 1);
        assert!(st.for_subspace(1).visible_lights.is_empty());
        assert!(!st.for_subspace(0).occluders.is_empty());
    }

    let payload = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &std::collections::HashMap::new(),
        &anterio::render::BakeSettings::default(),
    );
    let aw = LIGHTMAP_ATLAS_SIZE as usize;
    let rect1 = payload.layout.face_rects.get(&(floor1_uid, 2)).expect("Subspace 1 floor face missing");
    let cx = (rect1.ax + 1 + rect1.inner_w / 2) as usize;
    let cy = (rect1.ay + 1 + rect1.inner_h / 2) as usize;
    let idx = rect1.layer as usize * aw * aw * 4 + (cy * aw + cx) * 4;

    assert!(
        payload.direct_rgba[idx] < 1e-4,
        "Red light from Subspace 0 leaked into Subspace 1! val={}",
        payload.direct_rgba[idx]
    );
    assert_eq!(
        payload.sky_rgba[idx + 3],
        255,
        "Roof of Subspace 0 occluded sky in Subspace 1!"
    );
    assert!(payload.layout.floor_rects_by_subspace[1].contains_key(&(0, 0)));
}

#[test]
fn test_cine_camera_cross_portal_interpolation_and_export_isolation() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    let mut w0 = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.1));
    w0.subspace = 0;
    scene.add_entity(w0.clone(), false);

    let _ = perform_multi_cut_ex(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.05),
        Vec3::new(0.8, 2.2, 0.05),
        Vec3::Z,
        &[w0],
    );
    let (pa, pb) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.05),
        Vec3::new(0.8, 2.2, 0.05),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    if let Some(pb_mut) = scene.get_entity_by_uid_mut(&pb.uid) {
        pb_mut.pos = Vec3::new(50.0, 1.1, 0.0);
        pb_mut.portal_normal = [0.0, 0.0, -1.0];
    }

    let mut w1 = Entity::new(Vec3::new(50.0, 1.5, -5.0), Vec3::new(4.0, 3.0, 0.2));
    w1.subspace = 1;
    scene.add_entity(w1, false);

    let mut path = CameraPath::new();
    path.add_keyframe_in_subspace(Vec3::new(0.0, 1.5, 2.0), -90.0, 0.0, 0.0, 0);
    path.add_keyframe_in_subspace(Vec3::new(50.0, 1.5, -2.0), -90.0, 0.0, 4.0, 1);

    let (p_start, _, _, s_start) = path.get_interpolated_state_with_portals(0.2, &scene.entities);
    assert_eq!(s_start, 0);
    assert!(p_start.x.abs() < 0.2 && p_start.z > 0.0);

    let (p_end, _, _, s_end) = path.get_interpolated_state_with_portals(3.8, &scene.entities);
    assert_eq!(s_end, 1);
    assert!((p_end.x - 50.0).abs() < 0.2 && p_end.z < 0.0);

    // Визуализация пути раскладывает сегменты по подпространствам (в #0 до портала, в #1 от выходного портала)
    path.bake_visualization_with_portals(&scene.entities);
    assert!(path.baked_lines_subspace.iter().any(|l| l.3 == 0));
    assert!(path.baked_lines_subspace.iter().any(|l| l.3 == 1));
    assert!(!path.baked_lines_subspace.iter().any(|(a, b, _, _)| (b - a).length() > 10.0));

    // Обе ключевые точки в #0, линия проходит сквозь портал (0 -> 1): камера должна телепортироваться в #1!
    let mut same_sub_path = CameraPath::new();
    same_sub_path.add_keyframe_in_subspace(Vec3::new(0.0, 1.1, 2.0), -90.0, 0.0, 0.0, 0);
    same_sub_path.add_keyframe_in_subspace(Vec3::new(0.0, 1.1, -2.0), -90.0, 0.0, 4.0, 0);
    let (mid_p, _, _, mid_sub) = same_sub_path.get_interpolated_state_with_portals(3.0, &scene.entities);
    assert_eq!(mid_sub, 1, "Camera path crossing portal in its own subspace must teleport to dst subspace 1");
    assert!((mid_p.x - 50.0).abs() < 0.5 && mid_p.z < 0.0);

    // Портал в ЧУЖОМ подпространстве (#4) на тех же координатах не должен взаимодействовать с камерой в #3
    scene.active_subspace = 4;
    let (_p4_a, p4_b) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.05),
        Vec3::new(0.8, 2.2, 0.05),
        Vec3::Z,
        glam::Quat::IDENTITY,
        5,
    )
    .unwrap();
    if let Some(p4b_mut) = scene.get_entity_by_uid_mut(&p4_b.uid) {
        p4b_mut.pos = Vec3::new(200.0, 1.1, 0.0);
    }

    let mut other_sub_path = CameraPath::new();
    other_sub_path.add_keyframe_in_subspace(Vec3::new(0.0, 1.1, 2.0), -90.0, 0.0, 0.0, 3);
    other_sub_path.add_keyframe_in_subspace(Vec3::new(0.0, 1.1, -2.0), -90.0, 0.0, 4.0, 3);
    other_sub_path.bake_visualization_with_portals(&scene.entities);
    let (stay_p, _, _, stay_sub) = other_sub_path.get_interpolated_state_with_portals(3.0, &scene.entities);
    assert_eq!(stay_sub, 3, "Camera in subspace 3 must NOT interact with portal in subspace 4");
    assert!(stay_p.x.abs() < 0.1 && stay_p.z < 0.0);
    assert!(other_sub_path.baked_lines_subspace.iter().all(|l| l.3 == 3));

    scene.active_subspace = 1;
    let obj_tmp = std::env::temp_dir().join("test_stage11_subspace1.obj");
    ExportManager::export_obj_subspace(&obj_tmp.to_string_lossy(), &scene, scene.active_subspace)
        .unwrap();
    let obj_txt = std::fs::read_to_string(&obj_tmp).unwrap();
    assert!(obj_txt.contains("52 ") || obj_txt.contains("48 "), "Subspace 1 wall missing from OBJ");
    assert!(!obj_txt.contains("v -2 "), "Subspace 0 geometry leaked into Subspace 1 OBJ export!");
    let _ = std::fs::remove_file(obj_tmp);
    let _ = pa;
}

#[test]
fn test_ground_portal_fall_through_and_create_without_cut() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // 1. Готовый дверной проем в мире #0: левый косяк, правый косяк и верхняя перемычка
    let jamb_l = Entity::new(Vec3::new(-1.5, 1.5, 0.0), Vec3::new(1.4, 3.0, 0.2));
    let jamb_r = Entity::new(Vec3::new(1.5, 1.5, 0.0), Vec3::new(1.4, 3.0, 0.2));
    let lintel = Entity::new(Vec3::new(0.0, 2.6, 0.0), Vec3::new(1.6, 0.8, 0.2));
    let jl_uid = jamb_l.uid.clone();
    let jr_uid = jamb_r.uid.clone();
    let ln_uid = lintel.uid.clone();
    scene.add_entity(jamb_l, false);
    scene.add_entity(jamb_r, false);
    scene.add_entity(lintel, false);

    // Создаем портал в готовом проеме БЕЗ вырезания стен
    let (door_portal, _) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.1),
        Vec3::new(0.8, 2.2, 0.1),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .expect("Create portal without cut must succeed");

    // Косяки и перемычка остались нетронутыми!
    assert!(scene.get_entity_by_uid(&jl_uid).is_some());
    assert!(scene.get_entity_by_uid(&jr_uid).is_some());
    assert!(scene.get_entity_by_uid(&ln_uid).is_some());
    assert!((door_portal.scale.x - 1.6).abs() < 1e-4 && (door_portal.scale.y - 2.2).abs() < 1e-4);

    // 2. Горизонтальный портал прямо на земле y = 0.0 в мире #0, связанный с подвалом в мире #1
    let (ground_portal, partner_sub1) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(9.0, 0.0, -1.0),
        Vec3::new(11.0, 0.0, 1.0),
        Vec3::Y,
        glam::Quat::IDENTITY,
        1,
    )
    .expect("Ground portal creation must succeed");
    assert!(is_ground_level_portal(&ground_portal));
    assert_eq!(partner_sub1.portal_normal, [0.0, -1.0, 0.0]);

    // Подвал в мире #1 (пол на y = -4.0)
    let mut sub1_floor = Entity::new(Vec3::new(10.0, -4.1, 0.0), Vec3::new(10.0, 0.2, 10.0));
    sub1_floor.subspace = 1;
    scene.add_entity(sub1_floor, false);
    scene.rebuild_spatial_grid();

    // Игрок идет по земле мира #0 к (10.0, 0.0) в режиме Приключения
    let mut physics = PlayerPhysics::new();
    let mut camera = FpsCamera::new(Vec3::new(10.0, 1.8, 2.0));
    camera.yaw = -90.0; // идет на -Z к центру портала (10.0, 0.0, 0.0)

    let mut fell_through_ground_portal = false;
    for _ in 0..80 {
        let (_, tr) = physics.update_with_portals(
            &mut camera,
            &mut scene,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            0.03,
        );
        if let Some(t) = tr {
            assert_eq!(t.src_subspace, 0);
            assert_eq!(t.dst_subspace, 1);
            fell_through_ground_portal = true;
            break;
        }
    }

    assert!(
        fell_through_ground_portal,
        "Player walked over ground portal instead of falling through into Subspace 1! pos={:?}, sub={}",
        camera.pos,
        scene.active_subspace
    );
    assert_eq!(scene.active_subspace, 1);
    assert!(camera.pos.y < 0.05, "Player must appear below ceiling portal in Subspace 1, got y={}", camera.pos.y);

    // Продолжаем падение в мире #1 до приземления на пол подвала y = -4.0 (глаза на -2.2)
    for _ in 0..60 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            0.03,
        );
    }
    assert!(
        (camera.pos.y - -2.2).abs() < 0.05 && physics.is_grounded,
        "Player should land on Subspace 1 basement floor at y=-2.2, got y={}, grounded={}",
        camera.pos.y,
        physics.is_grounded
    );

    // 3. Спринт через узкий (1.0 x 1.0) напольный портал #0 -> настенный портал у пола в #2
    let mut sprint_scene = Scene::new();
    sprint_scene.active_subspace = 0;
    let (gp_narrow, wall_dst) = create_4d_portal_pair_oriented(
        &mut sprint_scene,
        Vec3::new(-0.5, 0.0, -0.5),
        Vec3::new(0.5, 0.0, 0.5),
        Vec3::Y,
        glam::Quat::IDENTITY,
        2,
    )
    .unwrap();
    if let Some(g_mut) = sprint_scene.get_entity_by_uid_mut(&gp_narrow.uid) {
        g_mut.portal_normal = [0.0, 1.0, 0.0];
    }
    if let Some(d_mut) = sprint_scene.get_entity_by_uid_mut(&wall_dst.uid) {
        d_mut.pos = Vec3::new(50.0, 1.1, 0.0);
        d_mut.scale = Vec3::new(1.6, 2.2, 0.04);
        d_mut.portal_normal = [0.0, 0.0, 1.0];
        d_mut.portal_up = [0.0, 1.0, 0.0];
    }
    sprint_scene.rebuild_spatial_grid();

    let mut sp_phys = PlayerPhysics::new();
    let mut sp_cam = FpsCamera::new(Vec3::new(0.0, 1.8, 1.5));
    sp_cam.yaw = -90.0;
    let mut entered_sub2 = false;
    for _ in 0..80 {
        let (_, tr) = sp_phys.update_with_portals(
            &mut sp_cam,
            &mut sprint_scene,
            true,
            false,
            false,
            false,
            false,
            false,
            true, // sprint!
            0.03,
        );
        if let Some(t) = tr {
            assert_eq!(t.dst_subspace, 2);
            entered_sub2 = true;
            break;
        }
    }
    assert!(entered_sub2, "Sprinting player must still fall through 1m narrow ground portal!");
    assert_eq!(sprint_scene.active_subspace, 2);
    assert!(sp_cam.pos.y >= 1.75, "Player feet must not sink below Subspace 2 ground floor: cam_y={}", sp_cam.pos.y);
}

#[test]
fn test_4d_portal_pair_thickness_1cm_endpoints_swap_sync_and_bidirectional() {
    let mut scene = Scene::new();
    scene.active_subspace = 7;

    // 1. Создание портала без вырезания: в 7-м мире по умолчанию связывается с 8-м (7 -> 8),
    // толщина ровно 1 см (0.01 м), оба экземпляра в одних 3D-координатах!
    let wall = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.1));
    let wall_uid = wall.uid.clone();
    scene.add_entity(wall, false);

    let (pa, pb) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.0),
        Vec3::new(0.8, 2.2, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        (7 + 1) % 10,
    )
    .expect("4D portal pair creation must succeed");

    // Стена не вырезалась, оба портала имеют толщину 0.01 м
    assert!(scene.get_entity_by_uid(&wall_uid).is_some(), "Portal tool must not cut existing geometry");
    assert!((pa.scale.z - 0.01).abs() < 1e-4 && (pb.scale.z - 0.01).abs() < 1e-4);
    assert_eq!(pa.pos, pb.pos);
    assert_eq!(pa.scale, pb.scale);
    assert_eq!(pa.subspace, 7);
    assert_eq!(pb.subspace, 8);
    assert!(pa.portal_is_primary && !pb.portal_is_primary);
    assert_eq!(pa.portal_target_uid.as_deref(), Some(pb.uid.as_str()));
    assert_eq!(pb.portal_target_uid.as_deref(), Some(pa.uid.as_str()));

    // 2. Смена подпространств ("Откуда" = 1, "Куда" = 7)
    assert!(set_portal_endpoint(&mut scene, &pa.uid, true, 1));
    assert_eq!(scene.get_entity_by_uid(&pa.uid).unwrap().subspace, 1);
    assert_eq!(scene.get_entity_by_uid(&pb.uid).unwrap().portal_target_subspace, 1);
    assert!(set_portal_endpoint(&mut scene, &pa.uid, false, 7));
    assert_eq!(scene.get_entity_by_uid(&pb.uid).unwrap().subspace, 7);
    assert_eq!(scene.get_entity_by_uid(&pa.uid).unwrap().portal_target_subspace, 7);

    // Проверка перевода в одномирный режим через set_portal_endpoint при выборе совпадающего подпространства
    let mut same_sub_scene = Scene::new();
    same_sub_scene.active_subspace = 1;
    let (sa, sb) = create_4d_portal_pair_oriented(
        &mut same_sub_scene,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.2, 2.0, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        7,
    )
    .unwrap();
    assert!(set_portal_endpoint(&mut same_sub_scene, &sa.uid, false, 1));
    assert_eq!(same_sub_scene.get_entity_by_uid(&sa.uid).unwrap().subspace, 1);
    assert_eq!(same_sub_scene.get_entity_by_uid(&sb.uid).unwrap().subspace, 1);

    // 3. Кнопка "Поменять местами" (Swap): из (1 -> 7) получаем (7 -> 1)
    assert!(swap_portal_sides(&mut scene, &pa.uid));
    assert_eq!(scene.get_entity_by_uid(&pa.uid).unwrap().subspace, 7);
    assert_eq!(scene.get_entity_by_uid(&pb.uid).unwrap().subspace, 1);

    // 4. Синхронизация трансформаций обоих экземпляров при перемещении/масштабировании
    if let Some(a_mut) = scene.get_entity_by_uid_mut(&pa.uid) {
        a_mut.pos = Vec3::new(3.0, 1.2, -2.0);
        a_mut.scale = Vec3::new(2.0, 2.4, 0.01);
    }
    let sync_res = sync_portal_partner_geometry(&mut scene, &pa.uid);
    assert!(sync_res.is_some());
    let b_now = scene.get_entity_by_uid(&pb.uid).unwrap();
    assert_eq!(b_now.pos, Vec3::new(3.0, 1.2, -2.0));
    assert_eq!(b_now.scale, Vec3::new(2.0, 2.4, 0.01));

    // 5. Односторонний vs Двухсторонний режим в физике игрока и в CineCam
    let mut one_way_scene = Scene::new();
    one_way_scene.active_subspace = 7;
    let (p7, p8) = create_4d_portal_pair_oriented(
        &mut one_way_scene,
        Vec3::new(-1.0, 0.0, 0.0),
        Vec3::new(1.0, 2.4, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        8,
    )
    .unwrap();
    assert!(!p7.portal_bidirectional);

    // В одностороннем режиме с обратной стороны (-Z -> +Z) в мире 7 прохода нет
    assert!(check_portal_crossing(
        Vec3::new(0.0, 1.5, -0.2),
        Vec3::new(0.0, 1.5, 0.2),
        7,
        &one_way_scene.entities
    )
    .is_none());

    // Включаем двухсторонний режим!
    assert_eq!(toggle_portal_bidirectional(&mut one_way_scene, &p7.uid), Some(true));
    assert!(one_way_scene.get_entity_by_uid(&p7.uid).unwrap().portal_bidirectional);
    assert!(one_way_scene.get_entity_by_uid(&p8.uid).unwrap().portal_bidirectional);

    // Теперь игрок в мире 7 может зайти с обратной стороны (-Z -> +Z) и выйти в мире 8 со стороны +Z!
    let mut phys = PlayerPhysics::new();
    let mut cam = FpsCamera::new(Vec3::new(0.0, 1.8, -0.6));
    cam.yaw = 90.0; // идем в +Z
    let mut crossed_from_back = false;
    for _ in 0..20 {
        let (_, tr) = phys.update_with_portals(
            &mut cam,
            &mut one_way_scene,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            0.03,
        );
        if let Some(t) = tr {
            assert_eq!(t.src_subspace, 7);
            assert_eq!(t.dst_subspace, 8);
            crossed_from_back = true;
            break;
        }
    }
    assert!(crossed_from_back, "Bidirectional portal must allow entry from rear side (-Z -> +Z)");
    assert_eq!(one_way_scene.active_subspace, 8);
    assert!(cam.pos.z > 0.0, "Player entering -Z -> +Z must exit onto +Z side in Subspace 8, got {:?}", cam.pos);

    // И возвращаемся обратно в мир 7 через тот же двухсторонний портал (идя в -Z)
    cam.yaw = -90.0;
    let mut returned_to_7 = false;
    for _ in 0..25 {
        let (_, tr) = phys.update_with_portals(
            &mut cam,
            &mut one_way_scene,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            0.03,
        );
        if let Some(t) = tr {
            assert_eq!(t.src_subspace, 8);
            assert_eq!(t.dst_subspace, 7);
            returned_to_7 = true;
            break;
        }
    }
    assert!(returned_to_7, "Bidirectional portal must allow return from +Z -> -Z in Subspace 8");
    assert_eq!(one_way_scene.active_subspace, 7);

    // Проверка CineCam через двухсторонний портал с обратной стороны
    let mut cine_p = CameraPath::new();
    cine_p.add_keyframe_in_subspace(Vec3::new(0.0, 1.5, -2.0), 90.0, 0.0, 0.0, 7);
    cine_p.add_keyframe_in_subspace(Vec3::new(0.0, 1.5, 2.0), 90.0, 0.0, 4.0, 8);
    let (cp_end, _, _, c_sub) = cine_p.get_interpolated_state_with_portals(3.5, &one_way_scene.entities);
    assert_eq!(c_sub, 8);
    assert!(cp_end.z > 0.5);

    // 6. Удаление одного экземпляра удаляет оба (и Undo возвращает оба)
    let rem = delete_entities_with_portals(&mut one_way_scene, &[p7.uid.clone()]);
    assert_eq!(rem.len(), 2);
    assert!(one_way_scene.entities.is_empty());
    one_way_scene.undo();
    assert_eq!(one_way_scene.entities.len(), 2);
}

#[test]
fn test_portal_thickness_resize_lock_and_high_fps_bidirectional_walk() {
    use anterio::app::apply_entity_resize;

    // 1. Блокировка масштабирования порталов по толщине (вдоль portal_normal)
    let mut scene = Scene::new();
    scene.active_subspace = 0;
    let (mut wall_portal, _) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.0),
        Vec3::new(0.8, 2.2, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    let orig_z_scale = wall_portal.scale.z;
    assert!((orig_z_scale - 0.01).abs() < 1e-4);

    // Попытка растянуть по Z (оси толщины) игнорируется, по X/Y работает
    apply_entity_resize(&mut wall_portal, 2, 0.5, false);
    assert!((wall_portal.scale.z - orig_z_scale).abs() < 1e-5, "Portal thickness along Z must be locked!");
    apply_entity_resize(&mut wall_portal, 0, 0.5, false);
    assert!((wall_portal.scale.x - 2.1).abs() < 1e-4);
    apply_entity_resize(&mut wall_portal, 0, 0.2, true); // Alt-ресайз тоже сохраняет толщину 0.01
    assert!((wall_portal.scale.z - orig_z_scale).abs() < 1e-5, "Alt-resize must not alter portal thickness!");

    // То же самое для горизонтального напольного портала (толщина по Y)
    let (mut floor_portal, _) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(5.0, 0.0, -1.0),
        Vec3::new(7.0, 0.0, 1.0),
        Vec3::Y,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    let orig_y_scale = floor_portal.scale.y;
    apply_entity_resize(&mut floor_portal, 1, 0.4, false);
    assert!((floor_portal.scale.y - orig_y_scale).abs() < 1e-5, "Floor portal thickness along Y must be locked!");
    apply_entity_resize(&mut floor_portal, 0, 0.4, true);
    assert!((floor_portal.scale.y - orig_y_scale).abs() < 1e-5);

    // 2. Проход через двухсторонний портал на высоком FPS (240 Hz, шаг ~0.02м и 0.008м)
    // Не должно быть двойной телепортации обратно!
    let mut bi_scene = Scene::new();
    bi_scene.active_subspace = 0;
    let (p0, _) = create_4d_portal_pair_oriented(
        &mut bi_scene,
        Vec3::new(-1.0, 0.0, 0.0),
        Vec3::new(1.0, 2.4, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    toggle_portal_bidirectional(&mut bi_scene, &p0.uid);

    let mut phys = PlayerPhysics::new();
    let mut cam = FpsCamera::new(Vec3::new(0.0, 1.8, 0.5));
    cam.yaw = -90.0; // Вперёд по -Z

    let mut transitions = 0usize;
    for _ in 0..120 {
        let (_, tr) = phys.update_with_portals(
            &mut cam,
            &mut bi_scene,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            1.0 / 240.0,
        );
        if tr.is_some() {
            transitions += 1;
        }
    }
    assert_eq!(transitions, 1, "Walking forward through bidirectional portal at 240 FPS must transition exactly once!");
    assert_eq!(bi_scene.active_subspace, 1);
    assert!(cam.pos.z < -0.5);

    // Разворачиваемся назад и проходим обратно в #0 — тоже ровно 1 переход
    cam.yaw = 90.0;
    let mut back_transitions = 0usize;
    for _ in 0..120 {
        let (_, tr) = phys.update_with_portals(
            &mut cam,
            &mut bi_scene,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            1.0 / 240.0,
        );
        if tr.is_some() {
            back_transitions += 1;
        }
    }
    assert_eq!(back_transitions, 1, "Returning through bidirectional portal at 240 FPS must transition exactly once!");
    assert_eq!(bi_scene.active_subspace, 0);

    // 3. Локальные (одномирные) порталы: конвертация, автосмещение на 1.0 м, разделение обратно
    let mut loc_scene = Scene::new();
    loc_scene.active_subspace = 2;
    let (p_a, p_b) = create_4d_portal_pair_oriented(
        &mut loc_scene,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.2, 2.0, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        3,
    )
    .unwrap();
    assert_eq!(p_a.subspace, 2);
    assert_eq!(p_b.subspace, 3);

    // Переводим портал в один мир #2 -> оранжевая часть смещается ровно на 1 метр вбок
    assert!(convert_portal_to_same_subspace(&mut loc_scene, &p_a.uid, 2));
    let (ia, ib) = resolve_portal_pair_indices(&loc_scene.entities, &p_a.uid).unwrap();
    let cur_a = loc_scene.entities[ia].clone();
    let cur_b = loc_scene.entities[ib].clone();
    assert_eq!(cur_a.subspace, 2);
    assert_eq!(cur_b.subspace, 2);
    assert_eq!(cur_a.portal_target_subspace, 2);
    assert_eq!(cur_b.portal_target_subspace, 2);
    let sep = (cur_b.pos - cur_a.pos).length();
    assert!((sep - 1.0).abs() < 0.02, "Secondary portal must be offset by ~1.0m, got sep={}", sep);

    // В одном мире они могут двигаться раздельно, но синхронно масштабируются
    let mut edited_b = cur_b.clone();
    edited_b.pos += Vec3::new(5.0, 0.0, 3.0);
    apply_entity_resize(&mut edited_b, 0, 0.4, false); // ширина выросла на 0.4
    if let Some(sb) = loc_scene.get_entity_by_uid_mut(&edited_b.uid) {
        sb.pos = edited_b.pos;
        sb.scale = edited_b.scale;
    }
    let (synced_a, _, _) = sync_portal_partner_dimensions(&mut loc_scene, &edited_b.uid).unwrap();
    assert!((synced_a.scale.x - edited_b.scale.x).abs() < 1e-4, "Dimensions must synchronize!");
    assert_eq!(synced_a.pos, cur_a.pos, "Position of primary must remain independent in local mode!");

    // Разделение по мирам: из 2 локальных частей получается 4 межпространственных портала
    assert!(split_same_subspace_portal_to_interdimensional(&mut loc_scene, &p_a.uid));
    assert_eq!(loc_scene.entities.len(), 4);
    for e in &loc_scene.entities {
        assert!(e.is_portal);
        assert_ne!(e.subspace, e.portal_target_subspace);
    }

    // 4. Буфер обмена: копирование одной локальной части и вставка порождает вторую часть на 1.0 м
    let mut clip_scene = Scene::new();
    clip_scene.active_subspace = 0;
    let (lp_a, lp_b) = create_4d_portal_pair_oriented(
        &mut clip_scene,
        Vec3::new(10.0, 0.0, 0.0),
        Vec3::new(11.4, 2.2, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        0,
    )
    .unwrap();
    assert!(convert_portal_to_same_subspace(&mut clip_scene, &lp_a.uid, 0));
    let cur_lp_a = clip_scene.get_entity_by_uid(&lp_a.uid).cloned().unwrap();
    let (mut clip, _) = anterio::app::copy_or_cut_selection(&mut clip_scene, &[cur_lp_a.clone()], false);
    assert_eq!(clip.len(), 1);

    let pasted = anterio::app::paste_clipboard_entries(
        &mut clip_scene,
        &mut clip,
        0,
        None,
        Vec3::new(20.0, 1.1, 0.0),
        0.1,
    );
    assert_eq!(pasted.len(), 2, "Pasting single local portal part must create linked pair with offset!");
    let p_dist = (pasted[0].pos - pasted[1].pos).length();
    assert!((p_dist - 1.0).abs() < 0.02);

    // 5. Вырезание одной локальной части (Ctrl+X) и вставка (Ctrl+V) переносят её и восстанавливают связь с оставшейся
    let (mut cut_clip, cut_removed) =
        anterio::app::copy_or_cut_selection(&mut clip_scene, &[cur_lp_a], true);
    assert_eq!(cut_clip.len(), 1);
    assert_eq!(cut_removed.len(), 1);
    let remaining_b = clip_scene.get_entity_by_uid(&lp_b.uid).unwrap();
    assert!(remaining_b.portal_target_uid.is_none(), "Remaining local partner must unlink while cut!");

    let moved_pasted = anterio::app::paste_clipboard_entries(
        &mut clip_scene,
        &mut cut_clip,
        0,
        None,
        Vec3::new(30.0, 1.1, 0.0),
        0.1,
    );
    assert_eq!(moved_pasted.len(), 1, "Pasting cut local portal part must reuse existing remaining partner!");
    assert_eq!(moved_pasted[0].portal_target_uid.as_deref(), Some(lp_b.uid.as_str()));
    let relinked_b = clip_scene.get_entity_by_uid(&lp_b.uid).unwrap();
    assert_eq!(relinked_b.portal_target_uid.as_deref(), Some(moved_pasted[0].uid.as_str()));

    // 6. Вставка скопированного межпространственного портала #0 <-> #1 в мир #1 не схлопывает его в один мир
    let mut inter_scene = Scene::new();
    inter_scene.active_subspace = 0;
    let (ia, _ib) = create_4d_portal_pair_oriented(
        &mut inter_scene,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(1.4, 2.2, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    let (mut inter_clip, _) = anterio::app::copy_or_cut_selection(&mut inter_scene, &[ia], false);
    assert_eq!(inter_clip.len(), 2);

    let pasted_inter = anterio::app::paste_clipboard_entries(
        &mut inter_scene,
        &mut inter_clip,
        1,
        None,
        Vec3::new(15.0, 1.1, 0.0),
        0.1,
    );
    assert_eq!(pasted_inter.len(), 2);
    assert_ne!(
        pasted_inter[0].subspace, pasted_inter[1].subspace,
        "Interdimensional portal must stay across two distinct subspaces when pasted into partner world!"
    );
    assert_eq!(pasted_inter[0].portal_target_subspace, pasted_inter[1].subspace);
    assert_eq!(pasted_inter[1].portal_target_subspace, pasted_inter[0].subspace);
}

#[test]
fn test_portal_lighting_gi_stained_glass_and_10_hop_chain() {
    use anterio::config::{MAX_LIGHT_PORTALS, MAX_PORTAL_RENDER_DEPTH};
    use anterio::render::{build_default_frag_shader, BakeSettings};
    use std::collections::HashMap;

    // 1. Проверка констант и портальных апертур в шейдере
    assert_eq!(MAX_LIGHT_PORTALS, 8);
    assert!(MAX_PORTAL_RENDER_DEPTH >= 12);
    let frag_src = build_default_frag_shader();
    assert!(frag_src.contains("uLightPortalCenter[MAX_LIGHT_PORTALS]"));
    assert!(frag_src.contains("uLightPortalNormal[MAX_LIGHT_PORTALS]"));
    assert!(frag_src.contains("isDirBeam"));
    assert!(frag_src.contains("sameSun"));

    // 2. Запекание лайтмапа: закрытая тёмная комната #0 получает красный свет лампы, неба и 3D-проб из #1 через витраж и портал
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // Закрытая белая комната #0: x in [-3..3], y in [0..3], z in [-3..3]
    let room0 = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(6.0, 3.0, 6.0),
        0.1,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let room0_floor_uid = room0[0].uid.clone();

    // Базовый лайтмап без порталов — внутри #0 должна быть полная темнота
    let tex_empty = HashMap::new();
    let bake_cfg = BakeSettings {
        lightmap_quality: 75.0,
        gi_intensity: 75.0,
        stained_glass_quality: 85.0,
    };
    let dark_lm = LightmapBaker::bake_scene_with_settings(&scene.entities, 1, &tex_empty, &bake_cfg);
    let aw = LIGHTMAP_ATLAS_SIZE as usize;

    let sample_floor0 = |payload: &anterio::render::BakedAtlasPayload, u: f32, v: f32| -> ([f32; 3], [u8; 4]) {
        let r = payload.layout.face_rects.get(&(room0_floor_uid.clone(), 2)).unwrap();
        let ix = ((r.inner_w.saturating_sub(1)) as f32 * u).round() as usize;
        let iy = ((r.inner_h.saturating_sub(1)) as f32 * v).round() as usize;
        let idx = r.layer as usize * aw * aw * 4 + ((r.ay as usize + 1 + iy) * aw + (r.ax as usize + 1 + ix)) * 4;
        (
            [payload.direct_rgba[idx], payload.direct_rgba[idx + 1], payload.direct_rgba[idx + 2]],
            [payload.sky_rgba[idx], payload.sky_rgba[idx + 1], payload.sky_rgba[idx + 2], payload.sky_rgba[idx + 3]],
        )
    };

    let (d_before, s_before) = sample_floor0(&dark_lm, 0.5, 0.80);
    assert!(d_before[0] < 1e-4 && d_before[1] < 1e-4 && d_before[2] < 1e-4);
    assert_eq!(s_before, [0, 0, 0, 0]);

    // Ставим портал на северной стене #0 (z = -2.84, normal = +Z), связанный с открытым миром #1 (сдвинутым на +120 м по X!)
    let (pa, pb) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.9, 0.0, -2.84),
        Vec3::new(0.9, 2.2, -2.84),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    if let Some(pb_mut) = scene.get_entity_by_uid_mut(&pb.uid) {
        pb_mut.pos = Vec3::new(120.0, 1.1, -2.84);
        pb_mut.portal_normal = [0.0, 0.0, -1.0];
    }

    // В мире #1 (вокруг X = 120.0): красный витраж в z = -3.4 и яркая белая лампа в z = -4.3 + открытое небо сверху
    let mut red_glass = Entity::new(Vec3::new(120.0, 1.5, -3.4), Vec3::new(4.0, 3.0, 0.06));
    red_glass.subspace = 1;
    red_glass.faces_colors = [[1.0, 0.04, 0.04, 0.45, 0.0, 0.0]; 6];

    let mut white_lamp = Entity::new(Vec3::new(120.0, 1.5, -4.3), Vec3::new(1.5, 1.5, 0.4));
    white_lamp.subspace = 1;
    white_lamp.faces_colors = [[1.0, 1.0, 1.0, 1.0, 1.0, 0.0]; 6];

    scene.add_entity(red_glass, false);
    scene.add_entity(white_lamp, false);
    scene.rebuild_spatial_grid();

    let portal_lm = LightmapBaker::bake_scene_with_settings(&scene.entities, 2, &tex_empty, &bake_cfg);
    let (d_after, s_after) = sample_floor0(&portal_lm, 0.5, 0.80);
    assert!(
        d_after[0] > 0.025 && d_after[0] > d_after[1] * 2.0 && d_after[0] > d_after[2] * 2.0,
        "Expected red lamp light passing from Subspace #1 through stained glass and portal into #0! got {:?}",
        d_after
    );
    assert!(
        s_after[0] > 0 || s_after[3] > 0,
        "Expected sky/sun visibility passing through portal from open Subspace #1 into closed #0! got {:?}",
        s_after
    );

    // Проверяем 3D-пробы в #0 у порога портала
    let (p_dims, p_min, p_max, ref p_rgba) = portal_lm.sub_probes[0];
    let probe_pos = Vec3::new(0.0, 1.1, -2.0);
    let p_span = (p_max - p_min).max(Vec3::ONE);
    let px_i = (((probe_pos.x - p_min.x) / p_span.x) * p_dims[0] as f32).floor().clamp(0.0, (p_dims[0] - 1) as f32) as usize;
    let py_i = (((probe_pos.y - p_min.y) / p_span.y) * p_dims[1] as f32).floor().clamp(0.0, (p_dims[1] - 1) as f32) as usize;
    let pz_i = (((probe_pos.z - p_min.z) / p_span.z) * p_dims[2] as f32).floor().clamp(0.0, (p_dims[2] - 1) as f32) as usize;
    let p_idx = (pz_i * (p_dims[0] * p_dims[1]) as usize + py_i * p_dims[0] as usize + px_i) * 4;
    assert!(
        p_rgba[p_idx] > p_rgba[p_idx + 1] * 1.5,
        "3D Light Probe near portal should capture red transmitted light from #1: {:?}",
        &p_rgba[p_idx..p_idx + 4]
    );

    // 3. LightWorker: проброс источника из удалённого (+120м) мира #1 в #0 с фильтрацией красным витражом
    let lw = LightWorker::new();
    lw.set_active_subspace(0);
    lw.sync_now(&scene.entities, Vec3::new(0.0, 1.6, 0.0), &[]);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        assert!(
            !sub0.portal_apertures.is_empty(),
            "LightWorker must register portal aperture in Subspace #0"
        );
        let portal_light = sub0
            .visible_lights
            .iter()
            .find(|l| l.portal_aperture_idx.is_some())
            .expect("LightWorker must propagate light from Subspace #1 into #0");
        assert!(
            portal_light.color.x > portal_light.color.y * 1.5 && portal_light.color.x > portal_light.color.z * 1.5,
            "Propagated dynamic light in LightWorker must be tinted red by stained glass in #1! got {:?}",
            portal_light.color
        );
        assert!(
            portal_light.pos.z < pa.pos.z,
            "Virtual light position must lie behind portal A in Subspace #0 coords, got {:?}",
            portal_light.pos
        );
    }

    // 4. Цепочка из 10 последовательных порталов (0 -> 1 -> 2 -> ... -> 9 -> 0)
    let mut chain_scene = Scene::new();
    chain_scene.active_subspace = 0;

    let mut hop_entries = Vec::with_capacity(10);
    for s in 0..10u8 {
        let mut p_in = Entity::new(Vec3::new(0.0, 1.2, -3.0), Vec3::new(1.8, 2.4, 0.01));
        p_in.subspace = s;
        p_in.is_portal = true;
        p_in.portal_normal = [0.0, 0.0, 1.0];
        p_in.portal_up = [0.0, 1.0, 0.0];
        p_in.portal_target_subspace = (s + 1) % 10;

        let mut p_out = Entity::new(Vec3::new(0.0, 1.2, 3.0), Vec3::new(1.8, 2.4, 0.01));
        p_out.subspace = (s + 1) % 10;
        p_out.is_portal = true;
        p_out.portal_normal = [0.0, 0.0, -1.0];
        p_out.portal_up = [0.0, 1.0, 0.0];
        p_out.portal_target_subspace = s;
        p_out.portal_is_primary = false;

        p_in.portal_target_uid = Some(p_out.uid.clone());
        p_out.portal_target_uid = Some(p_in.uid.clone());

        hop_entries.push((p_in.clone(), p_out.clone()));
        chain_scene.add_entity(p_in, false);
        chain_scene.add_entity(p_out, false);
    }

    let mut phys = PlayerPhysics::new();
    let mut cam = FpsCamera::new(Vec3::new(0.0, 1.8, 0.0));
    cam.yaw = -90.0; // смотрим на -Z (к порталу p_in на z = -3.0)
    cam.update_vectors();

    let mut total_hops = 0usize;
    let mut visited_subs = Vec::new();
    for _ in 0..450 {
        let (_, tr) = phys.update_with_portals(
            &mut cam,
            &mut chain_scene,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            0.03,
        );
        if let Some(t) = tr {
            visited_subs.push(t.dst_subspace);
            total_hops += 1;
            if total_hops == 10 {
                break;
            }
        }
    }

    assert_eq!(total_hops, 10, "Must traverse all 10 chained portals seamlessly");
    assert_eq!(visited_subs, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 0]);
    assert_eq!(chain_scene.active_subspace, 0);
    assert!((cam.front - Vec3::NEG_Z).length() < 1e-3);

    // Проверяем, что запекание и LightWorker на 10-портальной сцене завершаются без циклов и падений
    let chain_lm = LightmapBaker::bake_scene_with_settings(&chain_scene.entities, 3, &tex_empty, &bake_cfg);
    assert!(chain_lm.layers >= 1);
    lw.sync_now(&chain_scene.entities, cam.pos, &[]);
}

#[test]
fn test_portal_inspector_draft_same_subspace_then_change_endpoint() {
    use anterio::tools::set_portal_endpoints;
    use anterio::ui::{PortalInspector, PortalInspectorAction};

    let mut scene = Scene::new();
    scene.active_subspace = 0;
    let (pa, _) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-0.8, 0.0, 0.0),
        Vec3::new(0.8, 2.2, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    let uid_a = pa.uid.clone();

    let mut pi = PortalInspector::new(1280.0, 720.0, 22.0);
    pi.open_for_portals(std::slice::from_ref(&pa), &scene.entities, 1280.0, 720.0);
    assert!(!pi.is_local_mode);
    assert_eq!(pi.from_subspace, 0);
    assert_eq!(pi.to_subspace, 1);

    // 1. В нижней строке выбираем #0 -> теперь черновик 0 -> 0 (показывает предупреждение, но не применяется).
    let to0 = pi.to_btn_rects[0];
    let act1 = pi.handle_mouse_down(to0.0 + to0.2 * 0.5, to0.1 + to0.3 * 0.5);
    assert_eq!(act1, Some(PortalInspectorAction::None));
    assert!(pi.pending_same_sub.is_some());
    assert!(!pi.is_local_mode);
    assert_eq!(pi.draft_from, 0);
    assert_eq!(pi.draft_to, 0);

    // 2. Не выходя и не применяя, меняем верхнюю строку на #1 -> нижняя должна остаться на #0,
    //    а портал остаться межмировым (1 -> 0), НЕ сваливаясь в 1 -> 1!
    let from1 = pi.from_btn_rects[1];
    let act2 = pi.handle_mouse_down(from1.0 + from1.2 * 0.5, from1.1 + from1.3 * 0.5);
    assert_eq!(act2, Some(PortalInspectorAction::SelectEndpoints(1, 0)));
    assert!(pi.pending_same_sub.is_none());
    assert_eq!(pi.draft_from, 1);
    assert_eq!(pi.draft_to, 0);

    assert!(set_portal_endpoints(&mut scene, &uid_a, 1, 0));
    let pri_now = scene.get_entity_by_uid(&uid_a).unwrap().clone();
    pi.sync_from_portal(&pri_now, &scene.entities);
    assert!(!pi.is_local_mode);
    assert_eq!(pi.from_subspace, 1);
    assert_eq!(pi.to_subspace, 0);

    // 3. Теперь ставим внизу #1 (черновик 1 -> 1) и нажимаем кнопку "Применить" -> переходит в одномирный режим,
    //    где появляется кнопка разделения по мирам.
    let to1 = pi.to_btn_rects[1];
    assert_eq!(
        pi.handle_mouse_down(to1.0 + to1.2 * 0.5, to1.1 + to1.3 * 0.5),
        Some(PortalInspectorAction::None)
    );
    assert_eq!(pi.pending_same_sub, Some((1, false)));
    let apply_r = pi.btn_apply_rect;
    assert_eq!(
        pi.handle_mouse_down(apply_r.0 + apply_r.2 * 0.5, apply_r.1 + apply_r.3 * 0.5),
        Some(PortalInspectorAction::ConfirmSameSubspace(1))
    );

    assert!(convert_portal_to_same_subspace(&mut scene, &uid_a, 1));
    let pri_local = scene.get_entity_by_uid(&uid_a).unwrap().clone();
    pi.sync_from_portal(&pri_local, &scene.entities);
    assert!(pi.is_local_mode);
    assert!(pi.btn_split_rect.2 > 0.0);

    // 4. Кнопка "Разделить по мирам" снова возвращает две строчки.
    let split_r = pi.btn_split_rect;
    assert_eq!(
        pi.handle_mouse_down(split_r.0 + split_r.2 * 0.5, split_r.1 + split_r.3 * 0.5),
        Some(PortalInspectorAction::SplitToSubspaces)
    );
    assert!(split_same_subspace_portal_to_interdimensional(&mut scene, &uid_a));
    let pri_split = scene.get_entity_by_uid(&uid_a).unwrap().clone();
    pi.sync_from_portal(&pri_split, &scene.entities);
    assert!(!pi.is_local_mode);
    assert_ne!(pi.from_subspace, pi.to_subspace);
}

#[test]
fn test_seamless_player_portal_crossing_projection_and_clip_planes() {
    use glam::Vec4;

    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // 1. Межпространственный односторонний портал #0 (0, 1.2, 0) -> #1 (30, 1.2, 0), нормали +Z -> -Z
    let (pa, pb) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-1.0, 0.0, 0.0),
        Vec3::new(1.0, 2.4, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    if let Some(pa_mut) = scene.get_entity_by_uid_mut(&pa.uid) {
        pa_mut.pos.z = 0.0;
    }
    if let Some(pb_mut) = scene.get_entity_by_uid_mut(&pb.uid) {
        pb_mut.pos = Vec3::new(30.0, 1.2, 0.0);
        pb_mut.portal_normal = [0.0, 0.0, -1.0];
    }

    // Игрок стоит далеко перед порталом (2.0м): пересечения нет
    assert!(find_player_portal_crossings(Vec3::new(0.0, 1.8, 2.0), 0.0, 0, &scene.entities).is_empty());

    // Игрок в #0 засунул лицо/грудь в портал (глаза на z = +0.15 -> корпус и руки заходят за z = 0)
    let cr_before = find_player_portal_crossings(Vec3::new(0.0, 1.8, 0.15), 0.0, 0, &scene.entities);
    assert_eq!(cr_before.len(), 1);
    assert_eq!(cr_before[0].dst_subspace, 1);
    assert!((cr_before[0].cloned_eye_pos - Vec3::new(30.0, 1.8, 0.15)).length() < 1e-4);
    // В #0 оставляется сторона z >= 0 (src_clip_plane.z > 0), в #1 — сторона z <= 0 (dst_clip_plane.z < 0)
    assert!(Vec4::new(0.0, 1.0, 0.2, 1.0).dot(cr_before[0].src_clip_plane) > 0.0);
    assert!(Vec4::new(0.0, 1.0, -0.2, 1.0).dot(cr_before[0].src_clip_plane) < 0.0);
    assert!(Vec4::new(30.0, 1.0, -0.2, 1.0).dot(cr_before[0].dst_clip_plane) > 0.0);
    assert!(Vec4::new(30.0, 1.0, 0.2, 1.0).dot(cr_before[0].dst_clip_plane) < 0.0);

    // Игрок сразу после перехода центра в #1 (z = -0.02 в #1): клон проецируется обратно в #0 перед A!
    let cr_after = find_player_portal_crossings(Vec3::new(30.0, 1.8, -0.02), 0.0, 1, &scene.entities);
    assert_eq!(cr_after.len(), 1);
    assert_eq!(cr_after[0].dst_subspace, 0);
    assert!((cr_after[0].cloned_eye_pos - Vec3::new(0.0, 1.8, -0.02)).length() < 1e-4);
    // Задняя часть тела (выступающая на z = +0.20 в #1 за плоскостью B) переходит в #0 на z = +0.20 (перед A!)
    let back_pt_in_b = Vec3::new(30.0, 1.0, 0.20);
    let back_pt_in_a = (cr_after[0].transform * back_pt_in_b.extend(1.0)).truncate();
    assert!((back_pt_in_a - Vec3::new(0.0, 1.0, 0.20)).length() < 1e-4);
    assert!(back_pt_in_a.extend(1.0).dot(cr_after[0].dst_clip_plane) > 0.0);

    // Игрок обошел односторонний портал с тыла в #0 (z = -0.5): не должен клонироваться
    assert!(find_player_portal_crossings(Vec3::new(0.0, 1.8, -0.5), 0.0, 0, &scene.entities).is_empty());

    // 2. Включение двухстороннего режима разрешает проход и с обратной стороны (-Z -> +Z)
    toggle_portal_bidirectional(&mut scene, &pa.uid);
    let cr_back = find_player_portal_crossings(Vec3::new(0.0, 1.8, -0.15), 0.0, 0, &scene.entities);
    assert_eq!(cr_back.len(), 1);
    assert!(Vec4::new(0.0, 1.0, -0.2, 1.0).dot(cr_back[0].src_clip_plane) > 0.0);
    assert!(Vec4::new(30.0, 1.0, 0.2, 1.0).dot(cr_back[0].dst_clip_plane) > 0.0);

    // 3. Напольный портал (ноги уже провалились под y=0, глаза еще выше)
    let (gp, gp_b) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(9.0, 0.0, -1.0),
        Vec3::new(11.0, 0.0, 1.0),
        Vec3::Y,
        glam::Quat::IDENTITY,
        2,
    )
    .unwrap();
    assert!(is_ground_level_portal(&gp));
    let cr_floor = find_player_portal_crossings(Vec3::new(10.0, 1.5, 0.0), -0.3, 0, &scene.entities);
    assert_eq!(cr_floor.len(), 1);
    assert_eq!(cr_floor[0].dst_subspace, 2);
    let _ = gp_b;

    // 4. Проверка инвариантов рендера игроков сквозь порталы в app.rs и shader.rs
    let app_src = include_str!("../src/app.rs");
    let vert_src = anterio::render::DEFAULT_VERT_SHADER;
    assert!(vert_src.contains("uClipPlane2") && vert_src.contains("gl_ClipDistance[1]"));
    assert!(app_src.contains("draw_players_in_subspace"));
    assert!(app_src.contains("find_player_portal_crossings"));
}