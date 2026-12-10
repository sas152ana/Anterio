use anterio::app::{
    build_poly_hole_stencil_verts, clamp_portal_lantern_hand_pos, compute_mirror_clip_plane, App,
};
use anterio::config::{GraphicsSettings, MAX_MIRRORS};
use anterio::net::crypto::derive_server_password_verifier;
use anterio::net::{
    ClientMsg, MultiplayerSession, NetClientEvent, SceneToolCommand, ServerHostConfig,
    ServerHostHandle, ServerMsg, ServerPlayersDatabase,
};
use anterio::render::{build_default_frag_shader, PlayerAppearance, PlayerProfile};
use anterio::scene::{Entity, Scene};
use anterio::tools::{
    create_4d_portal_pair_oriented, create_4d_portal_pair_with_walls_oriented,
    create_box_by_2_points, create_polyhedron_hole, create_wall, delete_entities_with_portals,
    punch_layers_by_ground_holes,
};
use glam::{Quat, Vec3, Vec4};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[test]
fn test_app_source_invariants_for_portal_seams_rotbox_cache_move_and_alt_t() {
    let app_src = include_str!("../src/app.rs");

    // 1. Безусловное удаление из large_objects_cache при инвалидации сущности и фильтр > CHUNK_SIZE при пересборке
    let inv_pos = app_src
        .find("pub fn invalidate_entities_batch")
        .expect("invalidate_entities_batch must exist");
    let inv_end = app_src[inv_pos..]
        .find("fn sync_light_worker_entities")
        .map(|i| inv_pos + i)
        .unwrap_or((inv_pos + 4000).min(app_src.len()));
    let inv_slice = &app_src[inv_pos..inv_end];
    assert!(
        inv_slice.contains("for ent in entities {\n            large_uids.insert(ent.uid.clone());")
            || inv_slice.contains("for ent in entities {\r\n            large_uids.insert(ent.uid.clone());"),
        "invalidate_entities_batch must insert every entity uid unconditionally into large_uids"
    );
    assert!(
        inv_slice.contains("ent.scale.max_element() > CHUNK_SIZE"),
        "invalidate_entities_batch must only re-compile into large_objects_cache if scale > CHUNK_SIZE"
    );

    // 2. Полиэдральные двери не попадают в прямоугольный uRotBoxInv
    let rot_pos = app_src
        .find("for anim in &self.door_manager.door_animations")
        .expect("door_animations loop in bind_scene_lighting_uniforms");
    let rot_slice = &app_src[rot_pos..(rot_pos + 600).min(app_src.len())];
    assert!(
        rot_slice.contains("if ent.is_poly()"),
        "Polyhedral doors must be skipped from uRotBoxInv"
    );

    // 3. Move не вызывает preserve_texture_pos (только Resize)
    let arrow_pos = app_src
        .find("fn apply_arrow_manipulation")
        .expect("apply_arrow_manipulation must exist");
    let arrow_end = app_src[arrow_pos..]
        .find("fn handle_game_click")
        .map(|i| arrow_pos + i)
        .unwrap_or(app_src.len());
    let arrow_slice = &app_src[arrow_pos..arrow_end];
    let resize_branch = arrow_slice
        .find("} else if resize_delta != 0.0 {")
        .expect("Resize branch must exist in apply_arrow_manipulation");
    let move_only = &arrow_slice[..resize_branch];
    assert!(
        !move_only.contains("preserve_texture_pos"),
        "Move manipulation must NOT call TextureUtils::preserve_texture_pos"
    );
    assert!(
        arrow_slice[resize_branch..].contains("preserve_texture_pos"),
        "Resize manipulation must keep calling TextureUtils::preserve_texture_pos"
    );

    // 4. Автосброс Alt+T (reset_tool_free_angle) присутствует и вызывается при завершении/смене инструментов
    assert!(app_src.contains("pub fn reset_tool_free_angle"));
    assert!(
        app_src.matches("self.reset_tool_free_angle()").count() >= 15,
        "reset_tool_free_angle must be called across tool switches and completions"
    );

    // 5. Периметр портала: dst_clip с микродопуском +0.0005 и согласованный PolygonOffset(-0.5, -1.0)
    assert!(app_src.contains("-dst_n.dot(dst.pos) + 0.0005"));
    assert_eq!(
        app_src.matches("gl::PolygonOffset(-0.5, -1.0)").count(),
        2,
        "Step 1 and Step 5 of render_portal_views_recursive must use identical PolygonOffset"
    );
}

#[test]
fn test_portal_seam_and_mirror_clip_helpers() {
    let cp = compute_mirror_clip_plane(Vec3::new(0.0, 0.0, 2.0), Vec3::NEG_Z);
    assert!(Vec4::new(1.0, 1.0, 2.0, 1.0).dot(cp) > 0.0);
    assert!(Vec4::new(1.0, 1.0, 2.01, 1.0).dot(cp) < 0.0);

    let hand = clamp_portal_lantern_hand_pos(
        Vec3::new(0.0, 1.8, 0.03),
        Vec3::new(0.14, 1.72, -0.09),
        Vec3::ZERO,
        Vec3::Z,
        false,
    )
    .unwrap();
    assert!(hand.z >= 0.019);
}

#[test]
fn test_portal_auto_clones_surrounding_wall_into_target_subspace() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // Сплошная стена в subspace 0 от x=-3..3, y=0..3, z=-0.05..0.05
    let _wall = create_wall(
        &mut scene,
        Vec3::new(-3.0, 0.0, 0.0),
        Vec3::new(3.0, 3.0, 0.0),
        0.1,
        Some(Vec3::Z),
        [0.8, 0.8, 0.8, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );

    // Ставим 4D-портал на стене в subspace 1
    let (_pa, pb, cloned_walls) = create_4d_portal_pair_with_walls_oriented(
        &mut scene,
        Vec3::new(-1.0, 0.0, 0.05),
        Vec3::new(1.0, 2.0, 0.05),
        Vec3::Z,
        Quat::IDENTITY,
        1,
        Some(Vec3::new(0.0, 1.5, 2.0)),
    )
    .expect("Portal pair with cloned walls created");

    assert!(
        cloned_walls.len() >= 3,
        "Solid wall behind portal must clone into subspace 1 with cutout opening (>=3 framing pieces), got {}",
        cloned_walls.len()
    );
    for w in &cloned_walls {
        assert_eq!(w.subspace, 1);
        assert!(w.group_id.is_none(), "Cloned wall must NOT be locked to portal group");
        // Проём [-1..1, 0..2] должен быть свободен
        let (mn, mx) = w.get_aabb();
        let covers_center = mn.x < -0.2 && mx.x > 0.2 && mn.y < 0.8 && mx.y > 1.2;
        assert!(!covers_center, "Cloned wall piece must not block portal opening");
    }

    // Удаление скопированной стены не удаляет сам портал
    let first_wall_uid = cloned_walls[0].uid.clone();
    delete_entities_with_portals(&mut scene, &[first_wall_uid]);
    assert!(
        scene.entities.iter().any(|e| e.uid == pb.uid),
        "Deleting cloned wall must NOT delete portal_b"
    );

    // Undo после создания откатывает и портал, и скопированные стены
    let _ = scene.undo(); // Undo удаление стены
    let _ = scene.undo(); // Undo создание портала + клонированных стен
    assert!(!scene.entities.iter().any(|e| e.is_portal || e.subspace == 1));
}

#[test]
fn test_selected_ground_hole_enter_punches_layers_in_y_range() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // Двухслойный потолок подвала в диапазоне Y ∈ [-0.2, +0.2]
    let layer1 = create_box_by_2_points(
        &mut scene,
        Vec3::new(-5.0, -0.08, -5.0),
        Vec3::new(5.0, 0.0, 5.0),
        [0.7, 0.7, 0.7, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let layer2 = create_box_by_2_points(
        &mut scene,
        Vec3::new(-5.0, -0.18, -5.0),
        Vec3::new(5.0, -0.10, 5.0),
        [0.5, 0.5, 0.6, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    // Глубокий пол подвала на y = -3.0..-3.1 (вне диапазона [-0.2, +0.2])
    let deep_floor = create_box_by_2_points(
        &mut scene,
        Vec3::new(-5.0, -3.1, -5.0),
        Vec3::new(5.0, -3.0, 5.0),
        [0.4, 0.4, 0.4, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );

    // Треугольный вырез в полу
    let hole = create_polyhedron_hole(
        &mut scene,
        &[
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(3.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 3.0),
        ],
    )
    .unwrap();

    let (added_ex, removed) = punch_layers_by_ground_holes(&mut scene, &[hole.uid.clone()]);
    assert_eq!(removed.len(), 2, "Only the 2 layers in Y ∈ [-0.2, +0.2] must be punched");
    assert!(!removed.iter().any(|r| r.uid == deep_floor.uid));
    assert!(!added_ex.is_empty());

    // Пол подвала остался полностью нетронутым
    assert!(scene.entities.iter().any(|e| e.uid == deep_floor.uid));
    assert!(!scene.entities.iter().any(|e| e.uid == layer1.uid));
    assert!(!scene.entities.iter().any(|e| e.uid == layer2.uid));

    // В центре треугольной дыры (0.5, -0.04, 0.5) и (0.5, -0.14, 0.5) не осталось твёрдых фрагментов:
    // луч сквозь дыру (ignore_holes=true) должен ударить прямо в пол подвала на y = -3.0
    let ray_down = anterio::math::Ray::new(Vec3::new(0.5, 1.0, 0.5), Vec3::NEG_Y);
    let (hit_idx, _, _) = scene
        .raycast(&ray_down, true, None)
        .expect("Ray down through punched triangle hole must hit deep floor");
    assert_eq!(
        scene.entities[hit_idx].uid, deep_floor.uid,
        "Ray down through punched triangle hole must hit deep basement floor at y=-3.0 directly"
    );

    // Снаружи треугольника (в углу описанного AABB x=2.5, z=2.5) перекрытие y=0..-0.08 должно остаться целым
    let ray_outside = anterio::math::Ray::new(Vec3::new(2.5, 1.0, 2.5), Vec3::NEG_Y);
    let (hit_out_idx, hit_out_dist, _) = scene
        .raycast(&ray_outside, true, None)
        .expect("Ray outside triangle must hit remaining top floor layer");
    assert_ne!(scene.entities[hit_out_idx].uid, deep_floor.uid);
    assert!((hit_out_dist - 1.0).abs() < 0.02);

    // Undo восстанавливает оба прорезанных слоя за один шаг
    scene.undo();
    assert!(scene.entities.iter().any(|e| e.uid == layer1.uid));
    assert!(scene.entities.iter().any(|e| e.uid == layer2.uid));
}

fn start_test_host(initial_entities: Vec<Entity>, owner_nick: &str) -> (ServerHostHandle, std::net::SocketAddr) {
    let mut prof = PlayerProfile::load_from_file("__stage17_nonexistent_profile__.json");
    prof.nickname = owner_nick.to_string();
    prof.password = "host_pass".to_string();
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        eos_options: None,
        server_name: "Stage17 Server".to_string(),
        password_plain: String::new(),
        max_players: 8,
        world_archive_path: None,
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: prof.nickname.clone(),
        owner_verifier: prof.current_verifier(),
        owner_appearance: PlayerAppearance::default(),
        owner_pos: [0.0, 1.8, 5.0],
        owner_yaw: -90.0,
        owner_pitch: 0.0,
        owner_subspace: 0,
        sun_angle_time: 90.0,
        sun_angle_tilt: 20.0,
        sun_rotation_y: 0.0,
        sun_speed: 0.0,
        creative_mode: true,
        fog_distance: 100.0,
        default_thickness: 0.1,
    };
    let host = ServerHostHandle::start_with_media(
        cfg,
        initial_entities,
        HashMap::new(),
        HashMap::new(),
    )
    .unwrap();
    let addr = host.bind_addr;
    (host, addr)
}

fn connect_test_client(addr: std::net::SocketAddr, nick: &str) -> MultiplayerSession {
    let mut prof = PlayerProfile::load_from_file("__stage17_nonexistent_client__.json");
    prof.nickname = nick.to_string();
    prof.password = format!("{}_pass", nick);
    let mut sess = MultiplayerSession::connect_remote(
        addr.to_string(),
        derive_server_password_verifier(""),
        prof,
        Vec::new(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        for ev in sess.poll_events() {
            if let NetClientEvent::Connected { .. } = ev {
                return sess;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("Client '{}' failed to connect within timeout", nick);
}

fn wait_server_msg<T>(
    sess: &mut MultiplayerSession,
    timeout_ms: u64,
    mut f: impl FnMut(ServerMsg) -> Option<T>,
) -> T {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        for ev in sess.poll_events() {
            if let NetClientEvent::ServerMessage(msg) = ev {
                if let Some(res) = f(msg) {
                    return res;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("Timed out waiting for expected ServerMsg");
}

#[test]
fn test_move_entities_server_and_client_keep_face_texture_while_resize_preserves_world_uv() {
    let srv_src = include_str!("../src/net/server.rs");
    let move_pos = srv_src
        .find("SceneToolCommand::MoveEntities")
        .expect("MoveEntities must exist in server.rs");
    let resize_pos = srv_src[move_pos..]
        .find("SceneToolCommand::ResizeEntities")
        .map(|o| move_pos + o)
        .expect("ResizeEntities must exist after MoveEntities");
    let move_branch = &srv_src[move_pos..resize_pos];
    assert!(
        !move_branch.contains("preserve_texture_pos"),
        "Server MoveEntities must NOT call TextureUtils::preserve_texture_pos"
    );

    let mut box_ent = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    box_ent.faces_textures[4] = Some("tex.png".to_string());
    box_ent.faces_uv_data[4].off = [0.15, 0.25];
    box_ent.faces_uv_data[4].scl = [1.0, 1.0];
    let uid = box_ent.uid.clone();

    let (host, _addr) = start_test_host(vec![box_ent], "HostMover");
    let mut host_sess = MultiplayerSession::from_host(host);
    let _ = host_sess.poll_events();

    // 1. Move на +5 м -> UV offset не должен меняться (текстура едет вместе с объектом)
    host_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::MoveEntities {
        subspace: 0,
        uids: vec![uid.clone()],
        delta: [5.0, 0.0, 0.0],
        merge_kind: None,
    }));
    let moved = wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::SceneDelta { modified, .. } => modified.into_iter().find(|e| e.uid == uid),
        _ => None,
    });
    assert!((moved.pos[0] - 5.0).abs() < 0.02);
    assert!((moved.faces_uv_data[4].off[0] - 0.15).abs() < 1e-5);
    assert!((moved.faces_uv_data[4].off[1] - 0.25).abs() < 1e-5);
    assert!((moved.faces_uv_data[4].scl[0] - 1.0).abs() < 1e-5);

    // 2. Resize на +2 м по X -> текстура остаётся в мировых координатах (scl.x изменяется через preserve_texture_pos)
    host_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::ResizeEntities {
        subspace: 0,
        uids: vec![uid.clone()],
        resize_axis: 0,
        resize_delta: 2.0,
        is_alt: false,
    }));
    let resized = wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::SceneDelta { modified, .. } => modified.into_iter().find(|e| e.uid == uid),
        _ => None,
    });
    assert!((resized.scale[0] - 4.0).abs() < 0.02);
    assert!(
        (resized.faces_uv_data[4].scl[0] - 1.0).abs() > 0.1,
        "Resize must recalculate UV scale via preserve_texture_pos, got {:?}",
        resized.faces_uv_data[4]
    );

    host_sess.shutdown();
}

#[test]
fn test_punch_layers_by_ground_holes_network_and_locks() {
    let mut scene = Scene::new();
    let layer1 = create_box_by_2_points(
        &mut scene,
        Vec3::new(-4.0, -0.08, -4.0),
        Vec3::new(4.0, 0.0, 4.0),
        [0.8, 0.8, 0.8, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let layer2 = create_box_by_2_points(
        &mut scene,
        Vec3::new(-4.0, -0.18, -4.0),
        Vec3::new(4.0, -0.10, 4.0),
        [0.6, 0.6, 0.6, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let deep_floor = create_box_by_2_points(
        &mut scene,
        Vec3::new(-4.0, -3.1, -4.0),
        Vec3::new(4.0, -3.0, 4.0),
        [0.4, 0.4, 0.4, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let hole = create_polyhedron_hole(
        &mut scene,
        &[
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 2.0),
        ],
    )
    .unwrap();

    let (host, addr) = start_test_host(scene.entities.clone(), "HostPunch");
    let mut host_sess = MultiplayerSession::from_host(host);
    let _ = host_sess.poll_events();

    let mut guest_sess = connect_test_client(addr, "GuestLocker");

    // 1. Гость блокирует layer1 -> хост при попытке PunchLayersByHoles получает NET_ERR_LOCKED_BY_OTHER
    guest_sess.send_reliable(&ClientMsg::SetEntityLocks {
        uids: vec![layer1.uid.clone()],
        replace_all: true,
        alt_anchor_uid: None,
    });
    wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::LocksUpdated { locks } if locks.iter().any(|(u, _)| u == &layer1.uid) => {
            Some(())
        }
        _ => None,
    });

    host_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::PunchLayersByHoles {
        subspace: 0,
        hole_uids: vec![hole.uid.clone()],
    }));
    let rej_key = wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::ActionRejected { message_key } => Some(message_key),
        _ => None,
    });
    assert_eq!(rej_key, "NET_ERR_LOCKED_BY_OTHER");

    // 2. Гость снимает блок -> хост прорезает оба слоя по дыре
    guest_sess.send_reliable(&ClientMsg::SetEntityLocks {
        uids: Vec::new(),
        replace_all: true,
        alt_anchor_uid: None,
    });
    wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::LocksUpdated { locks } if locks.is_empty() => Some(()),
        _ => None,
    });

    host_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::PunchLayersByHoles {
        subspace: 0,
        hole_uids: vec![hole.uid.clone()],
    }));
    let (added, removed_uids) = wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::SceneDelta {
            added,
            removed_uids,
            ..
        } if !removed_uids.is_empty() => Some((added, removed_uids)),
        _ => None,
    });
    assert!(removed_uids.contains(&layer1.uid));
    assert!(removed_uids.contains(&layer2.uid));
    assert!(!removed_uids.contains(&deep_floor.uid));
    assert!(!added.is_empty());

    // 3. Undo откатывает операцию прорезания на обоих клиентах
    host_sess.send_reliable(&ClientMsg::RequestUndo);
    let restored = wait_server_msg(&mut guest_sess, 3000, |m| match m {
        ServerMsg::SceneDelta { added, .. }
            if added.iter().any(|e| e.uid == layer1.uid)
                && added.iter().any(|e| e.uid == layer2.uid) =>
        {
            Some(added)
        }
        _ => None,
    });
    assert_eq!(restored.len(), 2);

    guest_sess.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_portal_clones_surrounding_wall_over_multiplayer() {
    let mut scene = Scene::new();
    let _wall = create_wall(
        &mut scene,
        Vec3::new(-3.0, 0.0, 0.0),
        Vec3::new(3.0, 3.0, 0.0),
        0.1,
        Some(Vec3::Z),
        [0.8, 0.8, 0.8, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );

    let (host, addr) = start_test_host(scene.entities.clone(), "HostPortal");
    let mut host_sess = MultiplayerSession::from_host(host);
    let _ = host_sess.poll_events();
    let mut guest_sess = connect_test_client(addr, "GuestPortal");

    host_sess.send_reliable(&ClientMsg::ToolCommand(
        SceneToolCommand::Create4DPortalPair {
            subspace: 0,
            p1: [-1.0, 0.0, 0.05],
            p2: [1.0, 2.0, 0.05],
            normal_hint: [0.0, 0.0, 1.0],
            basis_rot: [0.0, 0.0, 0.0, 1.0],
            target_subspace: 1,
            viewer_pos: [0.0, 1.5, 2.0],
        },
    ));

    let added = wait_server_msg(&mut guest_sess, 3000, |m| match m {
        ServerMsg::SceneDelta { added, .. } if added.len() >= 4 => Some(added),
        _ => None,
    });
    let portals_cnt = added.iter().filter(|e| e.is_portal).count();
    let cloned_walls_sub1: Vec<_> = added
        .iter()
        .filter(|e| !e.is_portal && e.subspace == 1)
        .collect();
    assert_eq!(portals_cnt, 2);
    assert!(
        cloned_walls_sub1.len() >= 3,
        "Multiplayer Create4DPortalPair must clone surrounding wall pieces into subspace 1, got {}",
        cloned_walls_sub1.len()
    );
    assert!(cloned_walls_sub1.iter().all(|w| w.group_id.is_none()));

    guest_sess.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_mirror_limit_above_100_data_texture_and_underground_occlusion_culling() {
    assert!(MAX_MIRRORS > 100);
    let mut gfx = GraphicsSettings::default();
    gfx.max_mirrors = 220;
    gfx.clamp_fields();
    assert_eq!(gfx.max_mirrors, 220);

    let frag = build_default_frag_shader();
    assert!(frag.contains("uniform sampler2D uMirrorDataTex"));
    assert!(!frag.contains("uniform vec3 uMirrorPos["));
    assert!(!frag.contains("uniform vec3 uMirrorNormal["));
    assert!(!frag.contains("uniform vec2 uMirrorUVScale["));
    assert!(!frag.contains("uniform int uBounceLayer["));

    // Проверка точного отсечения закрытых подземных зеркал с тонкими 10-см стенами и полом y = 0
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // Подземная комната: y = -3.1 .. -0.05 (глухая, стенки толщиной 0.10 м, изнутри зеркальные)
    let front_wall = create_box_by_2_points(
        &mut scene,
        Vec3::new(-4.0, -3.1, 3.9),
        Vec3::new(4.0, -0.05, 4.0),
        [0.8, 0.8, 0.8, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let back_wall = create_box_by_2_points(
        &mut scene,
        Vec3::new(-4.0, -3.1, -4.0),
        Vec3::new(4.0, -0.05, -3.9),
        [0.8, 0.8, 0.8, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let _ = front_wall;
    scene.rebuild_spatial_grid();

    // 1. Камера над землёй (y = 2.0, z = 8.0) смотрит в сторону подземной комнаты:
    // зеркало на задней стене (-3.9) должно отсекаться и землёй y=0, и передней 10-см стеной!
    let cam_above = Vec3::new(0.0, 2.0, 8.0);
    assert!(
        !App::is_mirror_visible_cpu(
            &scene,
            0,
            cam_above,
            &back_wall.uid,
            Vec3::new(0.0, -1.5, -3.9),
            Vec3::new(4.0, 0.0, 0.0),
            Vec3::new(0.0, 1.5, 0.0),
        ),
        "Underground mirror must be occluded when viewed from above solid ground y=0"
    );

    // 2. Камера под землёй, но снаружи передней 10-см стены (z = 8.0, y = -1.5):
    // старый порог 0.15 м пробивал 10-см стену — новый порог 0.004 м надёжно отсекает
    let cam_outside_wall = Vec3::new(0.0, -1.5, 8.0);
    assert!(
        !App::is_mirror_visible_cpu(
            &scene,
            0,
            cam_outside_wall,
            &back_wall.uid,
            Vec3::new(0.0, -1.5, -3.9),
            Vec3::new(4.0, 0.0, 0.0),
            Vec3::new(0.0, 1.5, 0.0),
        ),
        "Mirror behind a 10cm opaque outer wall must stay occluded"
    );

    // 3. Камера внутри комнаты -> зеркало видно
    let cam_inside = Vec3::new(0.0, -1.5, 0.0);
    assert!(App::is_mirror_visible_cpu(
        &scene,
        0,
        cam_inside,
        &back_wall.uid,
        Vec3::new(0.0, -1.5, -3.9),
        Vec3::new(4.0, 0.0, 0.0),
        Vec3::new(0.0, 1.5, 0.0),
    ));

    // 4. Если сверху над задней стеной прорезана дыра в полу y=0, зеркало видно сверху сквозь дыру
    create_polyhedron_hole(
        &mut scene,
        &[
            Vec3::new(-1.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(1.0, 0.0, -3.0),
            Vec3::new(-1.0, 0.0, -3.0),
        ],
    );
    let cam_looking_into_hole = Vec3::new(0.0, 2.5, 1.0);
    assert!(
        App::is_mirror_visible_cpu(
            &scene,
            0,
            cam_looking_into_hole,
            &back_wall.uid,
            Vec3::new(0.0, -1.5, -3.9),
            Vec3::new(4.0, 0.0, 0.0),
            Vec3::new(0.0, 1.5, 0.0),
        ),
        "Underground mirror visible through an open ground hole must NOT be culled"
    );
}

#[test]
fn test_ground_hole_flat_rendering_and_portal_fog_fade_invariants() {
    let app_src = include_str!("../src/app.rs");

    // 1. Вырезы в полу в render_creative_overlays отрисовываются строго на уровне пола y_floor = 0.012..0.015
    // без объемного add_obb со всеми 12 3D-ребрами и без диагоналей на высоте half.y
    assert!(
        !app_src.contains("self.line_renderer.add_obb(ent.pos, ent.scale, q, Vec4::new(1.0, 0.0, 0.0, 0.8));"),
        "Unselected hole must no longer be drawn as a 3D volume box protruding above ground"
    );
    assert!(
        app_src.contains("let y_floor = 0.012f32;"),
        "Ground hole outline must be drawn flat on floor level"
    );
    assert!(
        app_src.contains("let y_floor = 0.015f32;"),
        "Selected ground hole must be highlighted flat on floor level"
    );

    // 2. В секции выделения (active_selected) вырезы is_hole обрабатываются отдельно плоским контуром
    let sel_pos = app_src
        .find("for &ent in &active_selected {")
        .expect("active_selected loop must exist");
    let sel_slice = &app_src[sel_pos..(sel_pos + 2500).min(app_src.len())];
    assert!(
        sel_slice.contains("if ent.is_hole {") && sel_slice.contains("continue;"),
        "Selected hole must continue to bypass 3D OBB/polyhedron rendering"
    );

    // 3. Порталы и вырезы затухают с расстоянием и полностью скрываются по дальности тумана
    assert!(
        app_src.contains("let label_max_d = fog_dist.min(80.0);"),
        "Portal labels must fade and cut off within comfortable reading distance (<=80m or fog_dist)"
    );
    assert!(
        app_src.contains("if d_ent >= fog_dist {") || app_src.contains("if d >= fog_dist {"),
        "Portal frames and holes must be culled beyond fog_distance"
    );

    // 4. Проверяем, что плоский вырез сохраняет 2D-контур и прорезает слои по Enter
    let mut scene = Scene::new();
    let hole = create_polyhedron_hole(
        &mut scene,
        &[
            Vec3::new(-1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, -1.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(-1.0, 0.0, 1.0),
        ],
    )
    .unwrap();
    assert_eq!(hole.pos.y, 0.0);
    assert!(hole.is_hole);

    // Рейкаст с высоты легко находит плоский вырез благодаря расширению по высоте в check_entity_ray (b_max.y = +0.25)
    let ray = anterio::math::Ray::new(Vec3::new(0.0, 2.0, 0.0), Vec3::NEG_Y);
    let (idx, dist, _) = scene.raycast(&ray, false, None).expect("Raycast must hit flat hole");
    assert_eq!(scene.entities[idx].uid, hole.uid);
    let hit_y = 2.0 - dist;
    assert!((hit_y - 0.25).abs() < 0.05, "Raycast hit top of expanded hole hitbox at y=0.25, got hit_y={}", hit_y);

    // 5. Stencil-меш вырезов в глобальном поле строго плоский (y == 0.0, без 3D-высоты ±0.25 и боковых граней)
    assert!(
        !app_src.contains("sc.y = sc.y.max(0.25);"),
        "rebuild_spatial_caches must not extrude ground hole stencil cubes to 0.25m height"
    );
    assert!(
        !app_src.contains("y_bot = -0.25f32") && !app_src.contains("y_top = 0.25f32"),
        "build_poly_hole_stencil_verts must emit a flat y=0.0 polygon instead of a 3D prism"
    );

    // Прямоугольный вырез (не poly)
    let mut rect_hole = Entity::new(Vec3::new(5.0, 0.0, 5.0), Vec3::new(2.0, 0.05, 3.0));
    rect_hole.is_hole = true;
    let rect_verts = build_poly_hole_stencil_verts(&rect_hole);
    assert_eq!(rect_verts.len(), 6, "Flat quad hole stencil must have exactly 2 triangles (6 verts)");
    assert!(rect_verts.iter().all(|v| v.pos[1] == 0.0));

    // Повёрнутый вокруг Y вырез
    let mut rot_hole = Entity::new(Vec3::new(-4.0, 0.0, 2.0), Vec3::new(2.0, 0.05, 1.0));
    rot_hole.is_hole = true;
    rot_hole.set_rot_quat(Quat::from_rotation_y(35.0f32.to_radians()));
    let rot_verts = build_poly_hole_stencil_verts(&rot_hole);
    assert_eq!(rot_verts.len(), 6);
    assert!(rot_verts.iter().all(|v| v.pos[1] == 0.0));

    // Треугольный полигональный вырез
    let tri_hole = create_polyhedron_hole(
        &mut scene,
        &[
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(12.0, 0.0, 0.0),
            Vec3::new(10.0, 0.0, 2.0),
        ],
    )
    .unwrap();
    let tri_verts = build_poly_hole_stencil_verts(&tri_hole);
    assert_eq!(tri_verts.len(), 3, "Flat triangle hole stencil must have exactly 1 triangle (3 verts)");
    assert!(tri_verts.iter().all(|v| v.pos[1] == 0.0));

    // Наземный 4D-портал (pos.y = 0.005, толщина 0.01) тоже вырезает плоский контур на y = 0.0
    let (gp, _) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-1.0, 0.0, -1.0),
        Vec3::new(1.0, 0.0, 1.0),
        Vec3::Y,
        Quat::IDENTITY,
        1,
    )
    .unwrap();
    let gp_verts = build_poly_hole_stencil_verts(&gp);
    assert_eq!(gp_verts.len(), 6);
    assert!(gp_verts.iter().all(|v| v.pos[1] == 0.0));
}

#[test]
fn test_swing_door_thick_axis_and_preview_alignment() {
    use anterio::tools::DoorManager;

    let mut door = Entity::new(Vec3::new(0.0, 1.1, 0.0), Vec3::new(1.0, 2.2, 0.1));
    let (edge, p_closest, a_closest) = DoorManager::get_closest_edge_info(&door, Vec3::new(-0.48, 1.1, 0.05));
    assert!(edge >= 0);

    let (p1, p2) = DoorManager::get_edge_endpoints(&door, edge).expect("Edge endpoints must resolve");
    assert!(((p1 + p2) * 0.5 - p_closest).length() < 1e-4);

    let (pivot, axis) = DoorManager::get_swing_pivot_and_axis(&door, edge).expect("Swing pivot/axis must resolve");
    assert!((pivot - p_closest).length() < 1e-4);
    assert!(axis.dot(a_closest).abs() > 0.999);
    assert!(axis.y >= 0.0);

    let dq = Quat::from_axis_angle(axis, 90.0f32.to_radians());
    let ghost_center = pivot + dq * (door.pos - pivot);
    assert!((ghost_center - pivot).length() - (door.pos - pivot).length() < 1e-4);

    let mut scene = Scene::new();
    door.is_door = true;
    door.door_type = anterio::scene::DoorType::Swing;
    door.hinge_edge = edge;
    let d_uid = door.uid.clone();
    scene.add_entity(door, false);

    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut scene, &d_uid, 0.0);
    assert_eq!(dm.door_animations.len(), 1);
    assert!((dm.door_animations[0].pivot - pivot).length() < 1e-4);
    assert!((dm.door_animations[0].axis - axis).length() < 1e-4);

    let app_src = include_str!("../src/app.rs");
    assert!(app_src.contains("add_thick_line_3d"));
    assert!(app_src.contains("DoorManager::get_swing_pivot_and_axis"));
}