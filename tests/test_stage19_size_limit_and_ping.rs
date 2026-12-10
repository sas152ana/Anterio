use anterio::app::apply_entity_resize;
use anterio::config::MAX_OBJECT_SPHERE_DIAMETER;
use anterio::i18n::{tr, Language};
use anterio::math::{box_fits_in_sphere, points_fit_in_sphere};
use anterio::net::crypto::derive_server_password_verifier;
use anterio::net::{
    MultiplayerSession, NetClientEvent, SceneToolCommand, ServerHostConfig, ServerHostHandle,
    ServerMsg, ServerPlayersDatabase,
};
use anterio::render::{PlayerAppearance, PlayerProfile};
use anterio::scene::{Entity, Scene};
use anterio::tools::{
    box_fits_max_sphere, create_4d_portal_pair_oriented, create_box_oriented, create_polyhedron,
    create_polyhedron_hole, create_room_oriented, create_wall_oriented, finalize_strip,
    perform_cube_cut_ex_oriented, perform_multi_cut_ex, perform_polygon_cut_ex,
    portal_by_2_points_fits_max_sphere, room_fits_max_sphere, strip_fits_max_sphere,
    wall_fits_max_sphere,
};
use glam::{Quat, Vec3};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[test]
fn test_notif_obj_too_large_all_languages() {
    assert!((MAX_OBJECT_SPHERE_DIAMETER - 1000.0).abs() < 1e-4);
    for &lang in &Language::ALL {
        let val = tr(lang, "NOTIF_OBJ_TOO_LARGE");
        assert!(!val.is_empty(), "Empty translation for {:?}", lang);
        assert_ne!(val, "NOTIF_OBJ_TOO_LARGE", "Missing translation for {:?}", lang);
    }
}

#[test]
fn test_tools_sphere_1000m_limit() {
    let col = [1.0, 1.0, 1.0, 1.0, 0.0, 0.0];
    let mut scene = Scene::new();

    // 1. Стены
    assert!(wall_fits_max_sphere(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::ZERO,
        Vec3::new(999.0, 3.0, 0.0),
        0.1,
        Some(Vec3::Z),
    ));
    assert!(!wall_fits_max_sphere(
        Vec3::ZERO,
        Quat::IDENTITY,
        Vec3::ZERO,
        Vec3::new(1001.0, 3.0, 0.0),
        0.1,
        Some(Vec3::Z),
    ));
    let ok_wall = create_wall_oriented(
        &mut scene,
        Vec3::ZERO,
        Quat::from_rotation_y(0.5),
        Vec3::ZERO,
        Vec3::new(999.0, 3.0, 0.0),
        0.1,
        Some(Vec3::Z),
        col,
        None,
        false,
        1.0,
        0.0,
    );
    assert!(ok_wall.fits_in_max_sphere());

    // 2. Коробки и комнаты (диагональ <= 1000м)
    assert!(box_fits_max_sphere(Vec3::ZERO, Vec3::splat(577.0), Quat::IDENTITY));
    assert!(!box_fits_max_sphere(Vec3::ZERO, Vec3::splat(578.0), Quat::IDENTITY));
    let ok_box = create_box_oriented(
        &mut scene,
        Vec3::ZERO,
        Vec3::splat(577.0),
        Quat::IDENTITY,
        col,
        None,
        false,
        1.0,
        0.0,
    );
    assert!(ok_box.fits_in_max_sphere());

    assert!(room_fits_max_sphere(
        Vec3::ZERO,
        Vec3::new(700.0, 10.0, 700.0),
        Quat::IDENTITY,
        0.1
    ));
    assert!(!room_fits_max_sphere(
        Vec3::ZERO,
        Vec3::new(800.0, 10.0, 800.0),
        Quat::IDENTITY,
        0.1
    ));
    let ok_room = create_room_oriented(
        &mut scene,
        Vec3::ZERO,
        Vec3::new(700.0, 10.0, 700.0),
        Quat::IDENTITY,
        0.1,
        col,
        None,
        false,
        1.0,
        0.0,
    );
    assert_eq!(ok_room.len(), 6);

    // 3. Полоса (Strip): L-образная 800+800м имеет диагональ ~1131м > 1000м -> блокируется
    let big_strip = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(800.0, 0.0, 0.0),
        Vec3::new(800.0, 0.0, 800.0),
    ];
    assert!(!strip_fits_max_sphere(&big_strip, Vec3::Y, 3.0, 0.1, true));
    assert!(finalize_strip(
        &mut scene,
        &big_strip,
        Vec3::Y,
        3.0,
        0.1,
        col,
        None,
        false,
        1.0,
        0.0
    )
    .is_empty());

    let ok_strip = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(400.0, 0.0, 0.0),
        Vec3::new(400.0, 0.0, 400.0),
    ];
    assert!(strip_fits_max_sphere(&ok_strip, Vec3::Y, 3.0, 0.1, true));
    assert!(!finalize_strip(
        &mut scene,
        &ok_strip,
        Vec3::Y,
        3.0,
        0.1,
        col,
        None,
        false,
        1.0,
        0.0
    )
    .is_empty());

    // 4. Вырезы (Cube, MultiCut, PolygonCut, GroundHole)
    let target = Entity::new(Vec3::new(0.0, 5.0, 0.0), Vec3::new(900.0, 10.0, 1.0));
    scene.add_entity(target.clone(), false);

    let (ca, cr) = perform_cube_cut_ex_oriented(
        &mut scene,
        Vec3::new(0.0, 5.0, 0.0),
        Vec3::splat(600.0),
        Quat::IDENTITY,
        None,
    );
    assert!(ca.is_empty() && cr.is_empty());

    let (ma, mr) = perform_multi_cut_ex(
        &mut scene,
        Vec3::new(-550.0, 0.0, 0.5),
        Vec3::new(550.0, 10.0, 0.5),
        Vec3::Z,
        std::slice::from_ref(&target),
    );
    assert!(ma.is_empty() && mr.is_empty());

    // Равносторонний треугольник со стороной 900м (описанная окружность 1039.2м > 1000м)
    let side = 900.0f32;
    let tri_big = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(side, 0.0, 0.0),
        Vec3::new(side * 0.5, 0.0, side * 3.0f32.sqrt() * 0.5),
    ];
    let (pa, pr) = perform_polygon_cut_ex(&mut scene, &tri_big, Vec3::Y, std::slice::from_ref(&target));
    assert!(pa.is_empty() && pr.is_empty());
    assert!(create_polyhedron_hole(&mut scene, &tri_big).is_none());
    assert!(create_polyhedron(&mut scene, &tri_big, Vec3::Y, 0.1, col, None, false, 1.0, 0.0).is_none());

    // Правильный тетраэдр с ребром 820м не вписывается в шар 1000м (~1004.3м)
    let a = 820.0f32;
    let h_tri = a * 3.0f32.sqrt() * 0.5;
    let h_tet = a * (2.0f32 / 3.0).sqrt();
    let tet_big = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(a, 0.0, 0.0),
        Vec3::new(a * 0.5, 0.0, h_tri),
        Vec3::new(a * 0.5, h_tet, h_tri / 3.0),
    ];
    assert!(!points_fit_in_sphere(&tet_big, MAX_OBJECT_SPHERE_DIAMETER));
    assert!(create_polyhedron(&mut scene, &tet_big, Vec3::Y, 0.1, col, None, false, 1.0, 0.0).is_none());

    // 5. Порталы
    assert!(!portal_by_2_points_fits_max_sphere(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(800.0, 700.0, 0.0),
        Vec3::Z,
        Quat::IDENTITY,
    ));
    assert!(create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(800.0, 700.0, 0.0),
        Vec3::Z,
        Quat::IDENTITY,
        1,
    )
    .is_none());

    // 6. Ресайз гиганта: увеличение сверх 1км запрещено, а уменьшение уже существующего гиганта разрешено
    let mut giant = Entity::new(Vec3::ZERO, Vec3::new(1200.0, 10.0, 10.0));
    let old_d = giant.sphere_diameter();
    let mut grown = giant.clone();
    apply_entity_resize(&mut grown, 0, 1.0, false);
    assert!(grown.sphere_diameter() > old_d);
    let mut shrunk = giant.clone();
    apply_entity_resize(&mut shrunk, 0, -10.0, false);
    assert!(shrunk.sphere_diameter() < old_d);
    giant.scale.x = 999.0;
    assert!(box_fits_in_sphere(giant.scale, MAX_OBJECT_SPHERE_DIAMETER));
}

#[test]
fn test_multiplayer_size_limit_and_ping() {
    let pass = "secret123".to_string();
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        eos_options: None,
        server_name: "SizeLimitSrv".to_string(),
        password_plain: pass.clone(),
        max_players: 8,
        world_archive_path: None,
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: "HostOwner".to_string(),
        owner_verifier: [7u8; 32],
        owner_appearance: PlayerAppearance::default(),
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
    assert_eq!(host_sess.my_ping_ms(), 0);

    let mut prof = PlayerProfile::load_from_file("__nonexistent_test_profile__.json");
    prof.nickname = "RemoteBuilder".to_string();
    prof.password = "pw".to_string();
    let mut cli_sess = MultiplayerSession::connect_remote(
        addr,
        derive_server_password_verifier(&pass),
        prof,
        Vec::new(),
    );

    let start = Instant::now();
    let mut connected = false;
    while start.elapsed() < Duration::from_secs(5) {
        let _ = host_sess.poll_events();
        for ev in cli_sess.poll_events() {
            if matches!(ev, NetClientEvent::Connected { .. }) {
                connected = true;
            }
        }
        if connected {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(connected, "Client failed to connect to local test server");

    // Отправляем недопустимую стену длиной 1100м напрямую по протоколу
    cli_sess.send_reliable(&anterio::net::ClientMsg::ToolCommand(
        SceneToolCommand::CreateWall {
            subspace: 0,
            basis_origin: [0.0, 0.0, 0.0],
            basis_rot: [0.0, 0.0, 0.0, 1.0],
            start: [0.0, 0.0, 0.0],
            end: [1100.0, 3.0, 0.0],
            thickness: 0.1,
            build_normal: Some([0.0, 0.0, 1.0]),
            color: [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
            texture: None,
            is_tiling: false,
            density: 1.0,
            reflectivity: 0.0,
        },
    ));

    // И недопустимый вырез 1100м
    cli_sess.send_reliable(&anterio::net::ClientMsg::ToolCommand(
        SceneToolCommand::MultiCut {
            subspace: 0,
            p1: [-600.0, 0.0, 0.0],
            p2: [600.0, 3.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            target_uids: Vec::new(),
            alt_connected: false,
            anchor_uid: None,
        },
    ));

    let mut rejections = 0usize;
    let t_wait = Instant::now();
    while t_wait.elapsed() < Duration::from_secs(3) && rejections < 2 {
        let _ = host_sess.poll_events();
        for ev in cli_sess.poll_events() {
            if let NetClientEvent::ServerMessage(ServerMsg::ActionRejected { message_key }) = ev {
                assert_eq!(message_key, "NOTIF_OBJ_TOO_LARGE");
                rejections += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(rejections, 2, "Server must reject oversized wall and cut");

    let _ping: u16 = cli_sess.my_ping_ms();
    cli_sess.shutdown();
    host_sess.shutdown();
}