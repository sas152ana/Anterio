use anterio::camera::CameraManager;
use anterio::io::ProjectFile;
use anterio::net::address::{
    parse_and_resolve_server_addr, SavedServerEntry, ServerConnectionKind, ServerListStore,
};
use anterio::net::auth_store::{PlayerAuthHistory, ServerPlayerRecord, ServerPlayersDatabase};
use anterio::net::crypto::{
    canonical_net_tex_key, derive_player_password_verifier, derive_server_password_verifier,
    generate_random_u64,
};
use anterio::net::eos_credentials::EosAppConfig;
use anterio::net::eos_service::{
    format_room_code_display, generate_room_code, normalize_room_code, EosPacketFramer,
    EosPacketReassembler,
};
use anterio::net::headless::HeadlessServerApp;
use anterio::net::{
    AuthFailureReason, ClientMsg, MultiplayerSession, NetClientEvent, PlayerRole, RemotePlayerInfo,
    RemotePlayerInterpolator, RemotePlayerState, SceneToolCommand, ServerHostConfig,
    ServerHostHandle, ServerMsg, DEFAULT_MAX_PLAYERS, DEFAULT_SERVER_PORT,
};
use anterio::render::{PlayerAppearance, PlayerProfile, TextureManager};
use anterio::scene::{DoorType, Entity, Scene};
use anterio::ui::{
    AuthModalAction, AuthModalState, AuthPromptModal, HostTransportMode, MultiplayerMenu,
    MultiplayerMenuAction, NetworkServerAction, NetworkServerMenu,
};
use glam::Vec3;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use winit::keyboard::KeyCode;

fn make_profile(nick: &str, pass: &str) -> PlayerProfile {
    PlayerProfile {
        nickname: nick.to_string(),
        password: pass.to_string(),
        appearance: PlayerAppearance::default(),
    }
}

fn try_wait_until_connected(
    sess: &mut MultiplayerSession,
    timeout: Duration,
) -> Result<(u64, PlayerRole, anterio::net::WorldSnapshotData), String> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        for ev in sess.poll_events() {
            match ev {
                NetClientEvent::Connected {
                    your_client_id,
                    your_role,
                    snapshot,
                    ..
                } => return Ok((your_client_id, your_role, snapshot)),
                NetClientEvent::NeedPasswordResolution { reason, .. } => {
                    return Err(format!("AuthFailed({:?})", reason));
                }
                NetClientEvent::Disconnected(msg) => {
                    return Err(format!("Disconnected({})", msg));
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    Err("Timeout waiting for client connection".to_string())
}

fn wait_until_connected(
    sess: &mut MultiplayerSession,
    timeout: Duration,
) -> Result<(u64, PlayerRole, anterio::net::WorldSnapshotData), AuthFailureReason> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        for ev in sess.poll_events() {
            match ev {
                NetClientEvent::Connected {
                    your_client_id,
                    your_role,
                    snapshot,
                    ..
                } => return Ok((your_client_id, your_role, snapshot)),
                NetClientEvent::NeedPasswordResolution { reason, .. } => return Err(reason),
                NetClientEvent::Disconnected(msg) => {
                    panic!("Unexpected disconnect while waiting connect: {}", msg);
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    panic!("Timeout waiting for client connection");
}

fn wait_for_event<F, T>(sess: &mut MultiplayerSession, timeout: Duration, mut pred: F) -> Option<T>
where
    F: FnMut(NetClientEvent) -> Option<T>,
{
    let start = Instant::now();
    while start.elapsed() < timeout {
        for ev in sess.poll_events() {
            if let Some(res) = pred(ev) {
                return Some(res);
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    None
}

#[test]
fn test_multiplayer_server_password_and_profile_auth_rotation() {
    let tmp_dir = std::env::temp_dir().join(format!(
        "anterio_mp_auth_test_{}",
        generate_random_u64()
    ));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let world1_path = tmp_dir.join("srv1.ant");
    let world2_path = tmp_dir.join("srv2.ant");

    let mut empty_scene = Scene::new();
    let empty_tex = TextureManager::new();
    let envs = [anterio::config::SubspaceEnv {
        sun_time: 90.0,
        sun_tilt: 20.0,
        sun_rotation: 0.0,
        sun_speed: 0.25,
    }; 10];
    ProjectFile::save_project_with_subspaces_ex(
        &world1_path.to_string_lossy(),
        &mut empty_scene,
        Vec3::new(0.0, 1.8, 5.0),
        -90.0,
        0.0,
        true,
        5.0,
        15.0,
        envs,
        [false; 10],
        0.1,
        100.0,
        true,
        &CameraManager::new(),
        &[],
        &empty_tex,
        None,
        None,
    )
    .unwrap();

    let owner_prof = make_profile("OwnerHost", "owner_pass");
    let cfg1 = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        eos_options: None,
        server_name: "Auth Test Server 1".to_string(),
        password_plain: "srv_secret".to_string(),
        max_players: DEFAULT_MAX_PLAYERS,
        world_archive_path: Some(world1_path.to_string_lossy().to_string()),
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: owner_prof.nickname.clone(),
        owner_verifier: owner_prof.current_verifier(),
        owner_appearance: owner_prof.appearance.clone(),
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

    let host1 =
        ServerHostHandle::start_with_media(cfg1, Vec::new(), HashMap::new(), HashMap::new())
            .unwrap();
    let addr1 = host1.bind_addr.to_string();
    let mut host1_sess = MultiplayerSession::from_host(host1);
    let (h_id, h_role, _) = wait_until_connected(&mut host1_sess, Duration::from_secs(2)).unwrap();
    assert_eq!(h_id, 1);
    assert_eq!(h_role, PlayerRole::Owner);

    // 1. Неверный пароль сервера отклоняется
    let mut bad_srv = MultiplayerSession::connect_remote(
        addr1.clone(),
        derive_server_password_verifier("wrong_srv_pass"),
        make_profile("Intruder", "123"),
        Vec::new(),
    );
    let got_bad_srv = wait_for_event(&mut bad_srv, Duration::from_secs(3), |ev| {
        if let NetClientEvent::Disconnected(msg) = ev {
            Some(msg)
        } else {
            None
        }
    });
    assert!(got_bad_srv.is_some());
    bad_srv.shutdown();

    // 2. Alice впервые входит на Сервер 1 с паролем "pass_A"
    let srv_ver = derive_server_password_verifier("srv_secret");
    let mut alice = MultiplayerSession::connect_remote(
        addr1.clone(),
        srv_ver,
        make_profile("Alice", "pass_A"),
        Vec::new(),
    );
    let (alice_id, alice_role, _) = wait_until_connected(&mut alice, Duration::from_secs(3)).unwrap();
    assert!(alice_id >= 2);
    assert_eq!(alice_role, PlayerRole::Player);

    // 3. Пока Alice онлайн, другой клиент с ником Alice получает NicknameAlreadyOnline,
    // меняет ник прямо из модального сценария -> успешно входит!
    let mut alice_dup = MultiplayerSession::connect_remote(
        addr1.clone(),
        srv_ver,
        make_profile("Alice", "pass_A"),
        Vec::new(),
    );
    let dup_res = wait_for_event(&mut alice_dup, Duration::from_secs(3), |ev| {
        if let NetClientEvent::NeedPasswordResolution { reason, auth_nonce } = ev {
            Some((reason, auth_nonce))
        } else {
            None
        }
    })
    .expect("Expected NicknameAlreadyOnline");
    assert!(matches!(dup_res.0, AuthFailureReason::NicknameAlreadyOnline));
    alice_dup.submit_new_nickname("Alice2".to_string(), dup_res.1);
    let (_, _, _) = wait_until_connected(&mut alice_dup, Duration::from_secs(3)).unwrap();
    alice_dup.shutdown();
    alice.shutdown();
    let got_alice_left = wait_for_event(&mut host1_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::PlayerLeft { client_id, .. }) = ev {
            if client_id == alice_id {
                return Some(());
            }
        }
        None
    });
    assert!(
        got_alice_left.is_some(),
        "Host must immediately observe PlayerLeft after alice.shutdown()"
    );

    // 4. Вход под ником Alice с другим паролем "pass_B" (без знания старого) -> WrongPlayerPassword;
    // Неудачная попытка ручной смены -> OldPasswordDidNotMatch;
    // Успешная ручная смена со старым "pass_A" -> новый "pass_B" -> вход разрешен!
    let mut alice_rot = MultiplayerSession::connect_remote(
        addr1.clone(),
        srv_ver,
        make_profile("Alice", "pass_B"),
        Vec::new(),
    );
    let (_, nonce1) = wait_for_event(&mut alice_rot, Duration::from_secs(3), |ev| {
        if let NetClientEvent::NeedPasswordResolution { reason, auth_nonce } = ev {
            assert!(matches!(reason, AuthFailureReason::WrongPlayerPassword));
            Some((reason, auth_nonce))
        } else {
            None
        }
    })
    .unwrap();

    alice_rot.submit_manual_password_fix(
        "wrong_old".to_string(),
        "pass_B".to_string(),
        None,
        nonce1,
    );
    let (_, nonce2) = wait_for_event(&mut alice_rot, Duration::from_secs(3), |ev| {
        if let NetClientEvent::NeedPasswordResolution { reason, auth_nonce } = ev {
            assert!(matches!(reason, AuthFailureReason::OldPasswordDidNotMatch));
            Some((reason, auth_nonce))
        } else {
            None
        }
    })
    .unwrap();

    alice_rot.submit_manual_password_fix(
        "pass_A".to_string(),
        "pass_B".to_string(),
        None,
        nonce2,
    );
    let (_, _, _) = wait_until_connected(&mut alice_rot, Duration::from_secs(3)).unwrap();
    alice_rot.shutdown();
    host1_sess.shutdown();

    // 5. Сценарий "второй сервер": на Сервере 2 у Alice сохранен старый пароль "pass_A".
    // Alice с новым профилем ("pass_B") и PlayerAuthHistory("pass_A") заходит автоматически без ввода!
    let mut db2 = ServerPlayersDatabase::default();
    let mut old_rec = ServerPlayerRecord {
        nickname: "Alice".to_string(),
        password_verifier_hex: String::new(),
        role: PlayerRole::Admin,
        last_pos: [0.0, 1.8, 5.0],
        last_yaw: -90.0,
        last_pitch: 0.0,
        last_subspace: 0,
    };
    old_rec.set_verifier(&derive_player_password_verifier("pass_A"));
    db2.players.insert("alice".to_string(), old_rec);

    ProjectFile::save_project_with_subspaces_ex(
        &world2_path.to_string_lossy(),
        &mut empty_scene,
        Vec3::new(0.0, 1.8, 5.0),
        -90.0,
        0.0,
        true,
        5.0,
        15.0,
        envs,
        [false; 10],
        0.1,
        100.0,
        true,
        &CameraManager::new(),
        &[],
        &empty_tex,
        Some(&db2),
        None,
    )
    .unwrap();

    let cfg2 = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        eos_options: None,
        server_name: "Auth Test Server 2".to_string(),
        password_plain: "srv_secret".to_string(),
        max_players: DEFAULT_MAX_PLAYERS,
        world_archive_path: Some(world2_path.to_string_lossy().to_string()),
        initial_players_db: db2,
        owner_nickname: owner_prof.nickname.clone(),
        owner_verifier: owner_prof.current_verifier(),
        owner_appearance: owner_prof.appearance.clone(),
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
    let host2 =
        ServerHostHandle::start_with_media(cfg2, Vec::new(), HashMap::new(), HashMap::new())
            .unwrap();
    let addr2 = host2.bind_addr.to_string();
    let mut host2_sess = MultiplayerSession::from_host(host2);
    let _ = wait_until_connected(&mut host2_sess, Duration::from_secs(2)).unwrap();

    let mut history = PlayerAuthHistory::default();
    history.record_old_password("pass_A");

    let mut alice_auto = MultiplayerSession::connect_remote(
        addr2.clone(),
        srv_ver,
        make_profile("Alice", "pass_B"),
        history.verifier_candidates(),
    );
    let (_, role_on_srv2, _) = wait_until_connected(&mut alice_auto, Duration::from_secs(3)).unwrap();
    assert_eq!(role_on_srv2, PlayerRole::Admin);

    alice_auto.shutdown();
    host2_sess.shutdown();

    // Убеждаемся, что обновлённый пароль Alice сохранился прямо внутри world2.ant без сторонних файлов
    assert!(!tmp_dir.join("srv1.ant.players.json").exists());
    assert!(!tmp_dir.join("srv2.ant.players.json").exists());
    let mut ls = Scene::new();
    let mut lt = TextureManager::new();
    let mut lc = CameraManager::new();
    let reloaded =
        ProjectFile::load_project(&world2_path.to_string_lossy(), &mut ls, &mut lt, &mut lc)
            .unwrap();
    let reloaded_db = reloaded.server_players.unwrap();
    assert_eq!(
        reloaded_db.players["alice"].verifier_bytes().unwrap(),
        derive_player_password_verifier("pass_B")
    );

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_multiplayer_roles_game_mode_sun_and_thickness() {
    let mut door_ent = Entity::new(Vec3::new(0.0, 1.1, 0.0), Vec3::new(1.0, 2.2, 0.1));
    door_ent.is_door = true;
    door_ent.door_type = DoorType::Slide;
    door_ent.slide_dir = [1.0, 0.0, 0.0];
    let door_uid = door_ent.uid.clone();

    let owner_prof = make_profile("Owner", "op");
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        eos_options: None,
        server_name: "Roles & Mode World".to_string(),
        password_plain: "1234".to_string(),
        max_players: 16,
        world_archive_path: None,
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: owner_prof.nickname.clone(),
        owner_verifier: owner_prof.current_verifier(),
        owner_appearance: owner_prof.appearance.clone(),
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
        ServerHostHandle::start_with_media(cfg, vec![door_ent], HashMap::new(), HashMap::new())
            .unwrap();
    let addr = host.bind_addr.to_string();
    let mut host_sess = MultiplayerSession::from_host(host);
    let _ = wait_until_connected(&mut host_sess, Duration::from_secs(2)).unwrap();

    let srv_ver = derive_server_password_verifier("1234");
    let mut p_bob = MultiplayerSession::connect_remote(
        addr.clone(),
        srv_ver,
        make_profile("Bob", "bp"),
        Vec::new(),
    );
    let (bob_id, bob_role, _) = wait_until_connected(&mut p_bob, Duration::from_secs(3)).unwrap();
    assert_eq!(bob_role, PlayerRole::Player);

    // 1. Обычный игрок не может переключать режим или управлять солнцем
    p_bob.send_reliable(&ClientMsg::AdminSetGameMode { creative_mode: false });
    let rej1 = wait_for_event(&mut p_bob, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::ActionRejected { message_key }) = ev {
            Some(message_key)
        } else {
            None
        }
    });
    assert_eq!(rej1.as_deref(), Some("NET_ERR_ADMIN_ONLY"));

    p_bob.send_reliable(&ClientMsg::AdminSetSun {
        sun_angle_time: 200.0,
        sun_angle_tilt: 15.0,
        sun_rotation_y: 30.0,
        sun_speed: 1.0,
    });
    let rej2 = wait_for_event(&mut p_bob, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::ActionRejected { message_key }) = ev {
            Some(message_key)
        } else {
            None
        }
    });
    assert_eq!(rej2.as_deref(), Some("NET_ERR_ADMIN_ONLY"));

    // 2. Каждый строит со своей локальной толщиной стен
    p_bob.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateWall {
        subspace: 0,
        basis_origin: [0.0, 0.0, 0.0],
        basis_rot: [0.0, 0.0, 0.0, 1.0],
        start: [2.0, 0.0, 0.0],
        end: [5.0, 2.0, 0.0],
        thickness: 0.35,
        build_normal: Some([0.0, 0.0, 1.0]),
        color: [1.0; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
    }));
    let wall_seen_by_host = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { added, .. }) = ev {
            added.into_iter().next()
        } else {
            None
        }
    })
    .expect("Host must receive Bob's wall");
    assert!((wall_seen_by_host.scale[2] - 0.35).abs() < 1e-4);

    // 3. Владелец выдает Bob админку; Bob не может разжаловать Owner, но может переключить мир в Приключения и менять солнце
    host_sess.send_reliable(&ClientMsg::AdminSetPlayerRole {
        target_client_id: bob_id,
        make_admin: true,
    });
    let got_admin = wait_for_event(&mut p_bob, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::PlayerRoleChanged {
            client_id,
            new_role,
        }) = ev
        {
            if client_id == bob_id {
                Some(new_role)
            } else {
                None
            }
        } else {
            None
        }
    });
    assert_eq!(got_admin, Some(PlayerRole::Admin));

    p_bob.send_reliable(&ClientMsg::AdminSetPlayerRole {
        target_client_id: 1,
        make_admin: false,
    });
    let cant_demote = wait_for_event(&mut p_bob, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::ActionRejected { message_key }) = ev {
            Some(message_key)
        } else {
            None
        }
    });
    assert_eq!(cant_demote.as_deref(), Some("NET_ERR_CANT_DEMOTE_OWNER"));

    // Переключаем мир в Приключения
    p_bob.send_reliable(&ClientMsg::AdminSetGameMode {
        creative_mode: false,
    });
    let mode_changed = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::GameModeChanged { creative_mode, .. }) = ev {
            Some(creative_mode)
        } else {
            None
        }
    });
    assert_eq!(mode_changed, Some(false));

    // В Приключениях стройка запрещена, а открывание дверей разрешено!
    p_bob.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateCube {
        subspace: 0,
        center: [0.0, 1.0, 0.0],
        size: [0.5, 0.5, 0.5],
        rot: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
        inherit_from_uid: None,
    }));
    let adv_rej = wait_for_event(&mut p_bob, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::ActionRejected { message_key }) = ev {
            Some(message_key)
        } else {
            None
        }
    });
    assert_eq!(adv_rej.as_deref(), Some("NET_ERR_ADVENTURE_READONLY"));

    p_bob.send_reliable(&ClientMsg::TriggerDoor {
        ent_uid: door_uid.clone(),
        door_smoothness: 0.5,
    });
    let got_door = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::DoorTriggered { ent_uid, is_slide, .. }) = ev {
            Some((ent_uid, is_slide))
        } else {
            None
        }
    });
    assert_eq!(got_door, Some((door_uid, true)));

    p_bob.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_multiplayer_locks_alt_cut_undo_conflicts_textures_and_portals() {
    let w1 = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    let w2 = Entity::new(Vec3::new(4.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    let w1_uid = w1.uid.clone();
    let w2_uid = w2.uid.clone();

    let owner_prof = make_profile("Host", "hp");
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        eos_options: None,
        server_name: "Locks & CSG World".to_string(),
        password_plain: "pass".to_string(),
        max_players: 16,
        world_archive_path: None,
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: owner_prof.nickname.clone(),
        owner_verifier: owner_prof.current_verifier(),
        owner_appearance: owner_prof.appearance.clone(),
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
        ServerHostHandle::start_with_media(cfg, vec![w1, w2], HashMap::new(), HashMap::new())
            .unwrap();
    let addr = host.bind_addr.to_string();
    let mut host_sess = MultiplayerSession::from_host(host);
    let _ = wait_until_connected(&mut host_sess, Duration::from_secs(2)).unwrap();

    let srv_ver = derive_server_password_verifier("pass");
    let mut c2 = MultiplayerSession::connect_remote(
        addr.clone(),
        srv_ver,
        make_profile("Builder2", "b2"),
        Vec::new(),
    );
    let (c2_id, _, _) = wait_until_connected(&mut c2, Duration::from_secs(3)).unwrap();

    // 1. Host блокирует стену #2; Builder2 пытается сделать Alt-рез от стены #1 (связной с #2) -> отказ!
    host_sess.send_reliable(&ClientMsg::SetEntityLocks {
        uids: vec![w2_uid.clone()],
        replace_all: true,
        alt_anchor_uid: None,
    });
    let got_locks = wait_for_event(&mut c2, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::LocksUpdated { locks }) = ev {
            Some(locks)
        } else {
            None
        }
    })
    .unwrap();
    assert!(got_locks.iter().any(|(u, owner)| u == &w2_uid && *owner == 1));

    c2.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::Slice {
        subspace: 0,
        slice_point: [2.0, 1.5, 0.0],
        slice_normal: [0.0, 1.0, 0.0],
        target_uids: vec![w1_uid.clone()],
        alt_connected: true,
        anchor_uid: Some(w1_uid.clone()),
    }));
    let lock_rej = wait_for_event(&mut c2, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::ActionRejected { message_key }) = ev {
            Some(message_key)
        } else {
            None
        }
    });
    assert_eq!(lock_rej.as_deref(), Some("NET_ERR_LOCKED_BY_OTHER"));

    // 2. Host снимает блокировку и ставит новый куб; Builder2 режет его -> Host пытается откатить (Undo) -> NET_ERR_UNDO_CONFLICT!
    host_sess.send_reliable(&ClientMsg::SetEntityLocks {
        uids: Vec::new(),
        replace_all: true,
        alt_anchor_uid: None,
    });
    host_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateCube {
        subspace: 0,
        center: [0.0, 1.0, -5.0],
        size: [2.0, 2.0, 2.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
        inherit_from_uid: None,
    }));
    let host_cube = wait_for_event(&mut c2, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { added, .. }) = ev {
            added.into_iter().next()
        } else {
            None
        }
    })
    .unwrap();

    c2.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::Slice {
        subspace: 0,
        slice_point: [0.0, 1.0, -5.0],
        slice_normal: [1.0, 0.0, 0.0],
        target_uids: vec![host_cube.uid.clone()],
        alt_connected: false,
        anchor_uid: None,
    }));
    let sliced = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta {
            added,
            removed_uids,
            ..
        }) = ev
        {
            if removed_uids.contains(&host_cube.uid) {
                Some(added)
            } else {
                None
            }
        } else {
            None
        }
    })
    .unwrap();
    assert_eq!(sliced.len(), 2);

    host_sess.send_reliable(&ClientMsg::RequestUndo);
    let undo_conflict = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::ActionRejected { message_key }) = ev {
            Some(message_key)
        } else {
            None
        }
    });
    assert_eq!(undo_conflict.as_deref(), Some("NET_ERR_UNDO_CONFLICT"));

    // 3. Кастомная текстура по хэшу + скачивание мира
    let fake_png = vec![137u8, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3, 4, 5, 6];
    let net_key = canonical_net_tex_key(&fake_png, "brick.png");
    c2.send_reliable(&ClientMsg::UploadTexture {
        tex_key: net_key.clone(),
        raw_bytes: fake_png.clone(),
    });
    let recv_tex = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::TextureAvailable { tex_key, raw_bytes }) = ev {
            Some((tex_key, raw_bytes))
        } else {
            None
        }
    })
    .unwrap();
    assert_eq!(recv_tex.0, net_key);
    assert_eq!(recv_tex.1, fake_png);

    let mut painted = sliced[0].clone();
    painted.faces_textures[2] = Some(net_key.clone());
    c2.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::ApplyEntitySnapshots {
        snapshots: vec![painted.clone()],
        record_undo: true,
    }));
    let got_painted = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { modified, .. }) = ev {
            modified.into_iter().next()
        } else {
            None
        }
    })
    .unwrap();
    assert_eq!(got_painted.faces_textures[2].as_deref(), Some(net_key.as_str()));

    // Проверка, что скачанный мир сохраняется в .ant с упакованной net_tex текстурой
    let tmp_ant = std::env::temp_dir().join(format!("test_dl_{}.ant", generate_random_u64()));
    let mut dl_scene = Scene::new();
    dl_scene.add_entity(got_painted.to_entity(), false);
    let mut dl_tex = TextureManager::new();
    dl_tex.register_raw_data(&net_key, fake_png.clone());
    let envs = [anterio::config::SubspaceEnv {
        sun_time: 90.0,
        sun_tilt: 20.0,
        sun_rotation: 0.0,
        sun_speed: 0.25,
    }; 10];
    ProjectFile::save_project_with_subspaces_ex(
        &tmp_ant.to_string_lossy(),
        &mut dl_scene,
        Vec3::new(0.0, 1.8, 5.0),
        -90.0,
        0.0,
        true,
        5.0,
        15.0,
        envs,
        [false; 10],
        0.1,
        100.0,
        true,
        &CameraManager::new(),
        &[],
        &dl_tex,
        None,
        None,
    )
    .unwrap();
    assert!(tmp_ant.exists());
    let _ = std::fs::remove_file(tmp_ant);

    // 4. Проверка телепортации через портал и сброса интерполятора RemotePlayerInterpolator
    let init_st = RemotePlayerState {
        client_id: c2_id,
        eye_pos: [0.0, 1.8, 1.0],
        feet_y: 0.0,
        yaw: -90.0,
        pitch: 0.0,
        player_height: 1.8,
        subspace: 0,
        is_creative: false,
        is_grounded: true,
        is_swimming: false,
        crouch_t: 0.0,
        lantern_active: false,
        teleport_epoch: 1,
        timestamp_ms: 100,
    };
    let mut interp = RemotePlayerInterpolator::new(
        RemotePlayerInfo {
            client_id: c2_id,
            nickname: "Builder2".to_string(),
            role: PlayerRole::Player,
            appearance: anterio::net::NetAppearance::from(&PlayerAppearance::default()),
            ping_ms: 10,
        },
        init_st.clone(),
    );
    let tele_st = RemotePlayerState {
        eye_pos: [150.0, 1.8, -50.0],
        subspace: 3,
        teleport_epoch: 2,
        timestamp_ms: 200,
        ..init_st
    };
    interp.push_snapshot(tele_st);
    let sampled = interp.sample_and_update_anim(0.016);
    assert!((sampled.eye_pos - Vec3::new(150.0, 1.8, -50.0)).length() < 0.01);

    c2.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_multiplayer_address_dns_server_list_and_ui_menus() {
    // 1. Хранилище списка серверов
    let tmp_servers = std::env::temp_dir().join(format!("test_servers_{}.json", generate_random_u64()));
    let mut store = ServerListStore::default();
    store
        .servers
        .push(SavedServerEntry::new("Local Test", "127.0.0.1", "secret"));
    store
        .servers
        .push(SavedServerEntry::new("DuckDNS", "localhost:27055", "pass2"));
    store.save_to_file(&tmp_servers.to_string_lossy()).unwrap();

    let loaded = ServerListStore::load_from_file(&tmp_servers.to_string_lossy());
    assert_eq!(loaded.servers.len(), 2);
    assert!(loaded.servers[0].password_verifier().is_some());
    let _ = std::fs::remove_file(tmp_servers);

    // 2. Разбор адреса с дефолтным портом 27015
    let parsed_def = parse_and_resolve_server_addr("localhost", DEFAULT_SERVER_PORT).unwrap();
    assert_eq!(parsed_def[0].port(), 27015);
    let parsed_ip = parse_and_resolve_server_addr("127.0.0.1:28888", DEFAULT_SERVER_PORT).unwrap();
    assert_eq!(parsed_ip[0].port(), 28888);

    // 3. Проверка виджетов MultiplayerMenu, NetworkServerMenu и AuthPromptModal
    let mut mp = MultiplayerMenu::new(1600.0, 900.0, 24.0);
    assert!(matches!(mp.handle_key(KeyCode::Escape, false), MultiplayerMenuAction::Back));

    let mut srv = NetworkServerMenu::new(1600.0, 900.0, 24.0);
    srv.open(1600.0, 900.0, false, false, true, "MyWorld", None);
    // Пустой пароль -> ошибка валидации
    srv.field_pass.set_text("");
    assert!(matches!(srv.handle_key(KeyCode::Enter, false, false), NetworkServerAction::None));
    assert!(!srv.error_text.is_empty());

    // Неверный порт < 1024 -> ошибка
    srv.field_pass.set_text("qwerty");
    srv.field_port.set_text("80");
    assert!(matches!(srv.handle_key(KeyCode::Enter, false, false), NetworkServerAction::None));
    assert!(!srv.error_text.is_empty());

    // Корректный ввод -> StartServer
    srv.field_port.set_text("27015");
    let start_act = srv.handle_key(KeyCode::Enter, false, false);
    assert!(matches!(
        start_act,
        NetworkServerAction::StartServer {
            mode: HostTransportMode::Lan,
            port: 27015,
            ..
        }
    ));

    // AuthPromptModal при WrongPlayerPassword и смене ника
    let mut modal = AuthPromptModal::new(1600.0, 900.0, 24.0);
    modal.open_auth_issue(
        &AuthFailureReason::WrongPlayerPassword,
        [7u8; 32],
        "Player",
        1600.0,
        900.0,
    );
    assert_eq!(modal.state, AuthModalState::PasswordMismatch);
    modal.field_old_pass.set_text("old1");
    modal.field_new_pass.set_text("new2");
    let rot_act = modal.handle_key(KeyCode::Enter, false);
    assert!(matches!(
        rot_act,
        AuthModalAction::SubmitPasswordRotation { .. }
    ));
}

#[test]
fn test_multiplayer_disconnect_live_edit_rollback_alt_cut_and_privacy() {
    use anterio::net::protocol::{decode_server_msg, NetEntity, CHANNEL_RELIABLE_ORDERED};
    use anterio::net::transport::{ClientTransportState, TransportClient};

    let w1 = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    let w2 = Entity::new(Vec3::new(4.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    let w1_uid = w1.uid.clone();
    let w2_uid = w2.uid.clone();

    let owner_prof = make_profile("Host", "hp");
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        eos_options: None,
        server_name: "Privacy & Rollback World".to_string(),
        password_plain: "secret".to_string(),
        max_players: 16,
        world_archive_path: None,
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: owner_prof.nickname.clone(),
        owner_verifier: owner_prof.current_verifier(),
        owner_appearance: owner_prof.appearance.clone(),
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
    let host = ServerHostHandle::start_with_media(
        cfg,
        vec![w1.clone(), w2.clone()],
        HashMap::new(),
        HashMap::new(),
    )
    .unwrap();
    let addr = host.bind_addr;
    let addr_str = addr.to_string();
    let mut host_sess = MultiplayerSession::from_host(host);
    let _ = wait_until_connected(&mut host_sess, Duration::from_secs(2)).unwrap();

    // 1. Неавторизованный UDP-клиент (прошёл X25519 handshake, но не послал AuthLogin)
    // не должен получать SceneDelta от действий хоста!
    let mut unauth = TransportClient::connect(addr).unwrap();
    let t_hs = Instant::now();
    while t_hs.elapsed() < Duration::from_secs(2) {
        unauth.poll(Duration::from_millis(10));
        unauth.flush();
        if matches!(unauth.state, ClientTransportState::Connected) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(unauth.state, ClientTransportState::Connected));

    host_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateCube {
        subspace: 0,
        center: [0.0, 1.0, -4.0],
        size: [1.0, 1.0, 1.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
        inherit_from_uid: None,
    }));
    std::thread::sleep(Duration::from_millis(120));
    unauth.poll(Duration::from_millis(10));
    let leaked: Vec<_> = unauth
        .receive_messages(CHANNEL_RELIABLE_ORDERED)
        .into_iter()
        .filter_map(|raw| decode_server_msg(&raw).ok())
        .collect();
    assert!(
        leaked.is_empty(),
        "Unauthenticated socket received server messages before AuthLogin: {:?}",
        leaked
    );
    unauth.disconnect();

    // 2. Live-покраска без коммита (record_undo: false) должна откатываться при отключении клиента
    let srv_ver = derive_server_password_verifier("secret");
    let mut painter = MultiplayerSession::connect_remote(
        addr_str.clone(),
        srv_ver,
        make_profile("Painter", "p1"),
        Vec::new(),
    );
    let _ = wait_until_connected(&mut painter, Duration::from_secs(3)).unwrap();

    let mut painted_w1 = NetEntity::from_entity(&w1);
    painted_w1.faces_colors[4] = [0.1, 0.9, 0.2, 1.0, 0.0, 0.0];
    painter.send_reliable(&ClientMsg::ToolCommand(
        SceneToolCommand::ApplyEntitySnapshots {
            snapshots: vec![painted_w1],
            record_undo: false,
        },
    ));
    let got_preview = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { modified, .. }) = ev {
            modified.into_iter().find(|e| e.uid == w1_uid)
        } else {
            None
        }
    })
    .unwrap();
    assert!((got_preview.faces_colors[4][1] - 0.9).abs() < 1e-4);

    // Painter отключается, не нажав Enter -> цвет должен откатиться к [1.0, 1.0, 1.0, ...]
    painter.shutdown();
    let got_rollback = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { modified, .. }) = ev {
            modified.into_iter().find(|e| e.uid == w1_uid)
        } else {
            None
        }
    })
    .unwrap();
    assert!((got_rollback.faces_colors[4][0] - 1.0).abs() < 1e-4);

    // 3. Проверка Alt+Cut блокировки и освобождения, а также отката live-edit при переходе в Adventure
    let mut builder = MultiplayerSession::connect_remote(
        addr_str,
        srv_ver,
        make_profile("Builder", "b1"),
        Vec::new(),
    );
    let _ = wait_until_connected(&mut builder, Duration::from_secs(3)).unwrap();

    builder.send_reliable(&ClientMsg::SetEntityLocks {
        uids: vec![w1_uid.clone()],
        replace_all: false,
        alt_anchor_uid: Some(w1_uid.clone()),
    });
    let locks1 = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::LocksUpdated { locks }) = ev {
            Some(locks)
        } else {
            None
        }
    })
    .unwrap();
    assert!(locks1.iter().any(|(u, _)| u == &w1_uid));
    assert!(locks1.iter().any(|(u, _)| u == &w2_uid));

    // Имитация отмены Alt+Cut (replace_all: true, uids: []) -> оба блока должны освободиться
    builder.send_reliable(&ClientMsg::SetEntityLocks {
        uids: Vec::new(),
        replace_all: true,
        alt_anchor_uid: None,
    });
    let locks2 = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::LocksUpdated { locks }) = ev {
            Some(locks)
        } else {
            None
        }
    })
    .unwrap();
    assert!(locks2.is_empty(), "Locks must be completely cleared on replace_all");

    // Live-покраска без коммита, затем админ переводит мир в Adventure -> автоматический откат!
    let mut painted_w2 = NetEntity::from_entity(&w2);
    painted_w2.faces_colors[2] = [0.95, 0.2, 0.1, 1.0, 0.0, 0.0];
    builder.send_reliable(&ClientMsg::ToolCommand(
        SceneToolCommand::ApplyEntitySnapshots {
            snapshots: vec![painted_w2],
            record_undo: false,
        },
    ));
    let _ = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { modified, .. }) = ev {
            modified.into_iter().find(|e| e.uid == w2_uid)
        } else {
            None
        }
    })
    .unwrap();

    host_sess.send_reliable(&ClientMsg::AdminSetGameMode {
        creative_mode: false,
    });
    let adv_rollback = wait_for_event(&mut builder, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { modified, .. }) = ev {
            modified.into_iter().find(|e| e.uid == w2_uid)
        } else {
            None
        }
    })
    .unwrap();
    assert!(
        (adv_rollback.faces_colors[2][1] - 1.0).abs() < 1e-4,
        "Uncommitted ColorPicker preview must roll back when switching to Adventure"
    );

    builder.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_eos_room_codes_framer_config_and_headless_options() {
    // 1. Нормализация, форматирование и генерация кодов комнат
    let code = generate_room_code();
    assert_eq!(code.len(), 7);
    assert!(code.starts_with("ANT"));
    let disp = format_room_code_display(&code);
    assert!(disp.starts_with("ANT-"));
    assert_eq!(normalize_room_code(&disp.to_lowercase()), code);
    assert_eq!(normalize_room_code(" ant - 7k 2m "), "ANT7K2M");

    // 2. Фрагментатор и сборщик пакетов <= EOS_P2P_MAX_PACKET_SIZE (1170)
    let mut framer = EosPacketFramer::new();
    let mut reasm = EosPacketReassembler::new();

    let small = b"small_packet_hello".to_vec();
    let small_frames = framer.fragment(&small).unwrap();
    assert_eq!(small_frames.len(), 1);
    assert!(small_frames[0].len() <= 1170);
    assert_eq!(reasm.push("puidA", 0, &small_frames[0]).unwrap(), small);

    let big: Vec<u8> = (0..5432).map(|i| (i % 251) as u8).collect();
    let big_frames = framer.fragment(&big).unwrap();
    assert_eq!(big_frames.len(), 5);
    for f in &big_frames {
        assert!(f.len() <= 1170);
    }
    // Собираем в обратном порядке (проверка out-of-order устойчивости)
    let mut assembled = None;
    for f in big_frames.iter().rev() {
        assembled = reasm.push("puidA", 0, f);
    }
    assert_eq!(assembled.unwrap(), big);

    // 3. Проверка обратной совместимости servers.json и EOS-записей
    let legacy_json = r#"{"servers":[{"name":"OldSrv","address":"127.0.0.1:27015","password_verifier_hex":""}]}"#;
    let parsed: ServerListStore = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(parsed.servers[0].kind, ServerConnectionKind::DirectUdp);

    let eos_entry = SavedServerEntry::new_eos("Friend Room", "ant-7k2m", "pass");
    assert_eq!(eos_entry.kind, ServerConnectionKind::EosRoom);
    assert_eq!(eos_entry.address, "ANT7K2M");
    assert!(eos_entry.is_eos());

    // 4. Проверка парсинга и валидации EosAppConfig
    let empty_cfg = EosAppConfig::default();
    assert!(!empty_cfg.is_configured());
    let valid_cfg = EosAppConfig {
        product_name: "Anterio".to_string(),
        product_version: "0.1.0".to_string(),
        product_id: "prod123".to_string(),
        sandbox_id: "sbx123".to_string(),
        deployment_id: "dep123".to_string(),
        client_id: "cid123".to_string(),
        client_secret: "csec123".to_string(),
        force_relays: true,
    };
    assert!(valid_cfg.is_configured());

    // 5. Проверка консольных команд headless для EOS
    let mut hl = HeadlessServerApp::new();
    let (out_b, _) = hl.process_command("bind eos");
    assert!(out_b[0].contains("EOS"));
    assert!(hl.cfg.is_eos);
    let (out_v, _) = hl.process_command("eos code");
    assert!(out_v[0].contains("CODE ONLY"));
    assert!(!hl.cfg.eos_public);
    let (out_r, _) = hl.process_command("eos relay force");
    assert!(out_r[0].contains("ForceRelays"));
    assert!(hl.cfg.eos_force_relays);
    let (out_st, _) = hl.process_command("status");
    assert!(out_st.iter().any(|l| l.contains("EPIC EOS P2P")));
}

#[test]
#[ignore]
fn test_live_eos_smoke() {
    use anterio::net::eos_service::{EosAvailability, EosService};

    let cfg = EosAppConfig::load();
    assert!(cfg.is_configured(), "eos_config.json must be configured");

    let svc = EosService::global();
    let _ = svc.ensure_started();

    let t0 = Instant::now();
    let mut ready_puid = None;
    while t0.elapsed() < Duration::from_secs(12) {
        match svc.availability() {
            EosAvailability::Ready {
                local_puid,
                sdk_version,
            } => {
                println!("[EOS SMOKE] Ready! SDK={}, PUID={}", sdk_version, local_puid);
                ready_puid = Some(local_puid);
                break;
            }
            EosAvailability::Unavailable(err) => {
                panic!("[EOS SMOKE] Unavailable: {}", err);
            }
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let my_puid = ready_puid.expect("EOS login timed out");

    let mut hl = HeadlessServerApp::new();
    hl.process_command("name Anterio EOS Smoke");
    hl.process_command("password smoke_secret");
    hl.process_command("bind eos");
    hl.process_command("eos public");

    let (start_out, _) = hl.process_command("start");
    println!("[EOS SMOKE] Start output: {:?}", start_out);
    assert!(
        start_out.iter().any(|l| l.contains("STARTED via EPIC EOS P2P")),
        "Failed to start EOS session: {:?}",
        start_out
    );

    let code_line = start_out
        .iter()
        .find(|l| l.contains("Room Code:"))
        .expect("Missing Room Code in output");
    let raw_code = code_line.split("Room Code:").nth(1).unwrap().trim();
    let norm_code = normalize_room_code(raw_code);
    println!("[EOS SMOKE] Room code: {} ({})", raw_code, norm_code);

    std::thread::sleep(Duration::from_millis(600));
    let found = svc
        .find_room_by_code_blocking(&norm_code, Duration::from_secs(10))
        .expect("Failed to find own session by room code");
    println!("[EOS SMOKE] Found room via EOS Search: {:?}", found);
    assert_eq!(found.room_code, norm_code);
    assert_eq!(found.host_puid, my_puid);
    assert_eq!(found.server_name, "Anterio EOS Smoke");

    let public_rooms = svc
        .search_public_rooms_blocking(Duration::from_secs(10))
        .expect("Failed to search public rooms");
    println!("[EOS SMOKE] Public rooms visible: {}", public_rooms.len());
    assert!(
        public_rooms.iter().any(|r| r.room_code == norm_code),
        "Created public room must be listed in public room browser"
    );

    let (stop_out, _) = hl.process_command("stop");
    println!("[EOS SMOKE] Stop output: {:?}", stop_out);
    std::thread::sleep(Duration::from_millis(400));
}

#[test]
fn test_network_menu_port_display_and_long_nickname_fitting() {
    use anterio::render::measure_text;

    let mut srv = NetworkServerMenu::new(1600.0, 900.0, 28.0);
    srv.open(1600.0, 900.0, true, true, true, "TestWorld", None);
    srv.set_active_network_info(
        true,
        None,
        Some(28123),
        Some(HostTransportMode::Wan),
        None,
    );
    srv.sync_runtime_labels(true, true, true);
    assert!(
        srv.lbl_ips.text.contains("28123") && srv.lbl_ips.text.contains("WAN"),
        "Server info label must show port and mode: {}",
        srv.lbl_ips.text
    );

    // Проверяем отображение EOS кода комнаты
    srv.set_active_network_info(
        true,
        Some("ANT7K2M".to_string()),
        None,
        Some(HostTransportMode::EosRelay),
        None,
    );
    assert!(srv.lbl_ips.text.contains("ANT-7K2M"));

    // Максимально длинный ник из примера пользователя должен помещаться целиком на 1600x900
    let long_nick = "sas152ana sas152ana sas152anasa152anas";
    let rw_1600 = srv.list_rect.2 - 12.0 * srv.scale;
    let (_, name_max_w_1600, role_x_1600, _, ping_x_1600, _) =
        srv.row_column_layout(rw_1600, true);
    assert!(name_max_w_1600 >= 650.0);
    assert!(role_x_1600 > name_max_w_1600 + 14.0 * srv.scale);
    assert!(ping_x_1600 > role_x_1600 + 100.0);

    let fit_wide = NetworkServerMenu::format_fitting_player_name(
        long_nick,
        0,
        28.0 * 0.80,
        name_max_w_1600,
    );
    assert_eq!(fit_wide, format!("{}  (#0)", long_nick));

    // На самом узком поддерживаемом окне (960x720) экстремально широкий ник не вылезает за name_max_w
    srv.update_layout(960.0, 720.0);
    let rw_960 = srv.list_rect.2 - 12.0 * srv.scale;
    let (_, name_max_w_960, _, _, _, _) = srv.row_column_layout(rw_960, true);
    let ultra_wide = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
    let fit_narrow = NetworkServerMenu::format_fitting_player_name(
        ultra_wide,
        3,
        28.0 * 0.80,
        name_max_w_960,
    );
    assert!(
        fit_narrow.ends_with("(#3)"),
        "Subspace badge must remain visible: {}",
        fit_narrow
    );
    let (w_measured, _) = measure_text(&fit_narrow, 28.0 * 0.80);
    assert!(
        w_measured * 0.86 <= name_max_w_960 + 1.0,
        "Fitted nick ({} px) exceeds column width ({} px)",
        w_measured,
        name_max_w_960
    );
}

#[test]
fn test_remote_player_interpolator_timestamps_out_of_order_and_extrapolation() {
    let info = RemotePlayerInfo {
        client_id: 2,
        nickname: "Runner".to_string(),
        role: PlayerRole::Player,
        appearance: anterio::net::NetAppearance::from(&PlayerAppearance::default()),
        ping_ms: 0,
    };
    let make_st = |ts_ms: u64, x: f32, epoch: u32| RemotePlayerState {
        client_id: 2,
        eye_pos: [x, 1.8, 0.0],
        feet_y: 0.0,
        yaw: -90.0,
        pitch: 0.0,
        player_height: 1.8,
        subspace: 0,
        is_creative: false,
        is_grounded: true,
        is_swimming: false,
        crouch_t: 0.0,
        lantern_active: false,
        teleport_epoch: epoch,
        timestamp_ms: ts_ms,
    };

    let mut interp = RemotePlayerInterpolator::new(info, make_st(1000, 0.0, 1));
    std::thread::sleep(Duration::from_millis(16));
    interp.push_snapshot(make_st(1016, 0.16, 1));
    std::thread::sleep(Duration::from_millis(16));
    interp.push_snapshot(make_st(1033, 0.33, 1));
    std::thread::sleep(Duration::from_millis(16));
    interp.push_snapshot(make_st(1050, 0.50, 1));
    std::thread::sleep(Duration::from_millis(16));
    interp.push_snapshot(make_st(1066, 0.66, 1));

    // Запоздавший out-of-order пакет (ts=1040 <= 1066) должен быть проигнорирован!
    interp.push_snapshot(make_st(1040, 0.40, 1));
    assert!((interp.latest_state.eye_pos[0] - 0.66).abs() < 1e-5);

    // Плавный проход вперёд (включая затухающую экстраполяцию после 1066)
    let mut prev_x = -1.0f32;
    for _ in 0..8 {
        let st = interp.sample_and_update_anim(0.016);
        assert!(
            st.eye_pos.x >= prev_x - 1e-5,
            "Interpolated X stepped backwards: {} -> {}",
            prev_x,
            st.eye_pos.x
        );
        prev_x = st.eye_pos.x;
    }
    assert!(
        prev_x > 0.66 && prev_x < 1.6,
        "Expected smooth limited extrapolation past 0.66, got {}",
        prev_x
    );

    // Телепорт через портал (новая эпоха) сбрасывает буфер мгновенно
    interp.push_snapshot(make_st(1200, 120.0, 2));
    let post_tp = interp.sample_and_update_anim(0.016);
    assert!((post_tp.eye_pos.x - 120.0).abs() < 1e-3);
}

#[test]
fn test_multiplayer_furry_appearance_sync() {
    use anterio::net::NetAppearance;
    use anterio::render::{FurPattern, PlayerModelType};

    let owner_prof = make_profile("HostFox", "hp");
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        eos_options: None,
        server_name: "Furry Sync World".to_string(),
        password_plain: "pass".to_string(),
        max_players: 16,
        world_archive_path: None,
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: owner_prof.nickname.clone(),
        owner_verifier: owner_prof.current_verifier(),
        owner_appearance: owner_prof.appearance.clone(),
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
    let _ = wait_until_connected(&mut host_sess, Duration::from_secs(2)).unwrap();

    let srv_ver = derive_server_password_verifier("pass");
    let mut furry_prof = make_profile("LynxClient", "lp");
    furry_prof.appearance = PlayerAppearance::default_furry();
    furry_prof.appearance.fur_pattern = FurPattern::Striped;
    furry_prof.appearance.muzzle_length = 0.20;
    furry_prof.appearance.ear_size = 1.20;
    furry_prof.appearance.tail_size = 0.40;

    let mut client = MultiplayerSession::connect_remote(addr, srv_ver, furry_prof.clone(), Vec::new());
    let (cid, _, _) = wait_until_connected(&mut client, Duration::from_secs(3)).unwrap();

    let joined_info = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::PlayerJoined(info, _)) = ev {
            if info.client_id == cid {
                return Some(info);
            }
        }
        None
    })
    .expect("Host must receive furry player join info");
    let joined_app = PlayerAppearance::from(&joined_info.appearance);
    assert_eq!(joined_app.model_type, PlayerModelType::Furry);
    assert_eq!(joined_app.fur_pattern, FurPattern::Striped);
    assert!((joined_app.muzzle_length - 0.20).abs() < 1e-4);

    let mut updated_app = furry_prof.appearance.clone();
    updated_app.fur_pattern = FurPattern::TwoTone;
    updated_app.muzzle_length = 0.92;
    updated_app.tail_size = 1.30;
    client.send_reliable(&ClientMsg::UpdateAppearance {
        appearance: NetAppearance::from(&updated_app),
    });

    let changed_app = wait_for_event(&mut host_sess, Duration::from_secs(2), |ev| {
        if let NetClientEvent::ServerMessage(ServerMsg::PlayerAppearanceChanged {
            client_id,
            appearance,
        }) = ev
        {
            if client_id == cid {
                return Some(PlayerAppearance::from(&appearance));
            }
        }
        None
    })
    .expect("Host must receive live furry appearance change");
    assert_eq!(changed_app.fur_pattern, FurPattern::TwoTone);
    assert!((changed_app.muzzle_length - 0.92).abs() < 1e-4);
    assert!((changed_app.tail_size - 1.30).abs() < 1e-4);

    client.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_eos_framer_and_20mb_concurrent_streaming_stress() {
    use anterio::net::transport::build_eos_connection_config;
    use anterio::render::{hash_file_net_tex_key, MEDIA_CHUNK_BYTES};
    use renet::{RenetClient, RenetServer, ServerEvent};

    // 1. Проверяем работу пары Renet (с EOS-конфигурацией) + EosPacketFramer/Reassembler на 10 МБ данных
    let eos_cfg = build_eos_connection_config();
    let mut r_srv = RenetServer::new(eos_cfg.clone());
    let mut r_cli = RenetClient::new(eos_cfg);
    r_srv.add_connection(2);
    r_cli.set_connected();

    let mut framer_c2s = EosPacketFramer::new();
    let mut framer_s2c = EosPacketFramer::new();
    let mut reasm = EosPacketReassembler::new();

    let mut payload_2mb = vec![0u8; 2 * 1024 * 1024];
    for (i, b) in payload_2mb.iter_mut().enumerate() {
        *b = ((i.wrapping_mul(179) ^ (i >> 3)) & 0xFF) as u8;
    }
    for chunk in payload_2mb.chunks(MEDIA_CHUNK_BYTES) {
        r_cli.send_message(0, chunk.to_vec());
    }
    let mut received_by_srv = Vec::with_capacity(payload_2mb.len());
    let t0 = Instant::now();
    while received_by_srv.len() < payload_2mb.len() && t0.elapsed() < Duration::from_secs(10) {
        r_cli.update(Duration::from_millis(2));
        r_srv.update(Duration::from_millis(2));
        while let Some(ev) = r_srv.get_event() {
            let _ = ev;
            if let ServerEvent::ClientDisconnected { .. } = ev {
                panic!("EOS Renet client disconnected under load");
            }
        }
        // Пересылаем пакеты через EosPacketFramer -> Reassembler (перемешиваем фрагменты в пределах пакета)
        for pkt in r_cli.get_packets_to_send() {
            let frames = framer_c2s.fragment(&pkt).unwrap();
            for f in frames.into_iter().rev() {
                if let Some(full) = reasm.push("cli_puid", 0, &f) {
                    let _ = r_srv.process_packet_from(&full, 2);
                }
            }
        }
        if let Ok(pkts) = r_srv.get_packets_to_send(2) {
            for pkt in pkts {
                let frames = framer_s2c.fragment(&pkt).unwrap();
                for f in frames {
                    if let Some(full) = reasm.push("srv_puid", 1, &f) {
                        r_cli.process_packet(&full);
                    }
                }
            }
        }
        while let Some(m) = r_srv.receive_message(2, 0) {
            received_by_srv.extend_from_slice(&m);
        }
    }
    assert_eq!(received_by_srv, payload_2mb);

    // 2. Многоклиентский стресс-тест: 20 МБ загрузка/скачивание при параллельном трафике состояний 60 Гц
    let owner_prof = make_profile("HostStress", "hp");
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
        eos_options: None,
        server_name: "EOS Sim Stress".to_string(),
        password_plain: "spass".to_string(),
        max_players: 8,
        world_archive_path: None,
        initial_players_db: ServerPlayersDatabase::default(),
        owner_nickname: owner_prof.nickname.clone(),
        owner_verifier: owner_prof.current_verifier(),
        owner_appearance: owner_prof.appearance.clone(),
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
    let _ = wait_until_connected(&mut host_sess, Duration::from_secs(2)).unwrap();

    let srv_ver = derive_server_password_verifier("spass");
    let mut c1 = MultiplayerSession::connect_remote(
        addr.clone(),
        srv_ver,
        make_profile("Uploader20", "p1"),
        Vec::new(),
    );
    let mut c2 = MultiplayerSession::connect_remote(
        addr,
        srv_ver,
        make_profile("Viewer20", "p2"),
        Vec::new(),
    );
    let (c1_id, _, _) = wait_until_connected(&mut c1, Duration::from_secs(3)).unwrap();
    let (c2_id, _, _) = wait_until_connected(&mut c2, Duration::from_secs(3)).unwrap();

    let total_size = 20 * 1024 * 1024usize;
    let mut big_video = Vec::with_capacity(total_size);
    for i in 0..total_size {
        big_video.push(((i.wrapping_mul(113) ^ (i >> 7)) & 0xFF) as u8);
    }
    let tmp_f = std::env::temp_dir().join(format!("anterio_stress_20mb_{}.mp4", generate_random_u64()));
    std::fs::write(&tmp_f, &big_video).unwrap();
    let tex_key = hash_file_net_tex_key(&tmp_f).unwrap();
    let _ = std::fs::remove_file(&tmp_f);

    c1.send_reliable(&ClientMsg::UploadMediaStart {
        tex_key: tex_key.clone(),
        total_bytes: total_size as u64,
        is_video: true,
    });
    let mut sent = 0usize;
    let mut acked = 0u64;
    let max_in_flight = (MEDIA_CHUNK_BYTES as u64) * 8;
    let mut tick_ms = 1u64;
    let up_dl = Instant::now();
    let mut upload_done = false;

    while !upload_done && up_dl.elapsed() < Duration::from_secs(20) {
        while sent < total_size && (sent as u64).saturating_sub(acked) < max_in_flight {
            let end = (sent + MEDIA_CHUNK_BYTES).min(total_size);
            c1.send_reliable(&ClientMsg::UploadMediaChunk {
                tex_key: tex_key.clone(),
                offset: sent as u64,
                chunk: big_video[sent..end].to_vec(),
            });
            sent = end;
            if sent == total_size {
                c1.send_reliable(&ClientMsg::UploadMediaFinish {
                    tex_key: tex_key.clone(),
                });
            }
        }
        // Параллельно нагружаем состоянием игрока 60 Гц
        tick_ms += 16;
        c1.send_unreliable(&ClientMsg::UpdatePlayerState(RemotePlayerState {
            client_id: c1_id,
            eye_pos: [(tick_ms as f32) * 0.01, 1.8, 0.0],
            feet_y: 0.0,
            yaw: -90.0,
            pitch: 0.0,
            player_height: 1.8,
            subspace: 0,
            is_creative: true,
            is_grounded: true,
            is_swimming: false,
            crouch_t: 0.0,
            lantern_active: false,
            teleport_epoch: 1,
            timestamp_ms: tick_ms,
        }));
        for ev in c1.poll_events() {
            if let NetClientEvent::ServerMessage(ServerMsg::MediaChunkAck {
                tex_key: k,
                received_bytes,
            }) = ev
            {
                if k == tex_key {
                    acked = acked.max(received_bytes);
                    if acked == total_size as u64 && sent == total_size {
                        upload_done = true;
                    }
                }
            }
        }
        let _ = c2.poll_events();
        let _ = host_sess.poll_events();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(upload_done, "20 MB concurrent upload timed out (acked={}/{})", acked, total_size);

    c2.send_reliable(&ClientMsg::RequestTexture {
        tex_key: tex_key.clone(),
    });
    let mut downloaded = Vec::with_capacity(total_size);
    let mut dl_done = false;
    let dl_t0 = Instant::now();
    while !dl_done && dl_t0.elapsed() < Duration::from_secs(20) {
        tick_ms += 16;
        c2.send_unreliable(&ClientMsg::UpdatePlayerState(RemotePlayerState {
            client_id: c2_id,
            eye_pos: [0.0, 1.8, (tick_ms as f32) * 0.01],
            feet_y: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            player_height: 1.8,
            subspace: 0,
            is_creative: true,
            is_grounded: true,
            is_swimming: false,
            crouch_t: 0.0,
            lantern_active: false,
            teleport_epoch: 1,
            timestamp_ms: tick_ms,
        }));
        for ev in c2.poll_events() {
            if let NetClientEvent::ServerMessage(msg) = ev {
                match msg {
                    ServerMsg::MediaStreamStart { tex_key: k, .. } if k == tex_key => {
                        c2.send_reliable(&ClientMsg::MediaChunkAck {
                            tex_key: tex_key.clone(),
                            received_bytes: 0,
                        });
                    }
                    ServerMsg::MediaStreamChunk {
                        tex_key: k,
                        offset,
                        chunk,
                    } if k == tex_key => {
                        assert_eq!(offset as usize, downloaded.len());
                        downloaded.extend_from_slice(&chunk);
                        c2.send_reliable(&ClientMsg::MediaChunkAck {
                            tex_key: tex_key.clone(),
                            received_bytes: downloaded.len() as u64,
                        });
                    }
                    ServerMsg::MediaStreamFinish { tex_key: k } if k == tex_key => {
                        dl_done = true;
                    }
                    _ => {}
                }
            }
        }
        let _ = c1.poll_events();
        let _ = host_sess.poll_events();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(dl_done, "20 MB concurrent download timed out ({}/{})", downloaded.len(), total_size);
    assert_eq!(downloaded, big_video);

    c1.shutdown();
    c2.shutdown();
    host_sess.shutdown();
}

#[test]
#[ignore]
fn test_live_eos_stress_100mb() {
    use anterio::net::eos_service::{EosAvailability, EosService};
    use anterio::net::ConnectTarget;
    use anterio::render::{hash_file_net_tex_key, MEDIA_CHUNK_BYTES};

    let cfg = EosAppConfig::load();
    assert!(cfg.is_configured(), "eos_config.json must be configured");

    let svc = EosService::global();
    let _ = svc.ensure_started();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(12) {
        match svc.availability() {
            EosAvailability::Ready { local_puid, sdk_version } => {
                println!("[EOS STRESS] Ready! SDK={}, PUID={}", sdk_version, local_puid);
                break;
            }
            EosAvailability::Unavailable(err) => panic!("[EOS STRESS] Unavailable: {}", err),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }

    // Подготавливаем 100 МБ файл (из ANTERIO_EOS_TEST_FILE или генерируем синтетический .mp4)
    let (test_file, cleanup_file) = if let Ok(custom_path) = std::env::var("ANTERIO_EOS_TEST_FILE") {
        (std::path::PathBuf::from(custom_path), false)
    } else {
        let p = std::env::temp_dir().join(format!("anterio_eos_100mb_{}.mp4", std::process::id()));
        let mut buf = vec![0u8; 100 * 1024 * 1024];
        for (i, b) in buf.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(131) ^ (i >> 9)) & 0xFF) as u8;
        }
        std::fs::write(&p, &buf).expect("Failed to create 100 MB test payload");
        (p, true)
    };
    let expected_bytes = std::fs::read(&test_file).expect("Failed to read stress test file");
    let total_size = expected_bytes.len();
    let tex_key = hash_file_net_tex_key(&test_file).expect("Failed to hash test file");
    println!(
        "[EOS STRESS] Payload ready: {} ({:.2} MB), key={}",
        test_file.display(),
        total_size as f64 / (1024.0 * 1024.0),
        tex_key
    );

    // Проверяем наличие переменной ANTERIO_EOS_TEST_ROOM
    let target_room_opt = std::env::var("ANTERIO_EOS_TEST_ROOM")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if let Some(ref raw_room) = target_room_opt {
        let room_code = normalize_room_code(raw_room);
        println!(
            "[EOS STRESS] Mode: CLIENT. Connecting to specified EOS room '{}' (raw='{}')...",
            room_code, raw_room
        );
        let srv_pass = std::env::var("ANTERIO_EOS_TEST_PASS").unwrap_or_default();
        let srv_ver = derive_server_password_verifier(&srv_pass);

        let mut cli = MultiplayerSession::connect_remote_target(
            ConnectTarget::EosRoomCode(room_code.clone()),
            srv_ver,
            make_profile("EosStressBot", "eos_bot_pass"),
            Vec::new(),
        );
        let connect_res = try_wait_until_connected(&mut cli, Duration::from_secs(40));
        let (cid, role, snap) = match connect_res {
            Ok(triple) => triple,
            Err(e) => {
                cli.shutdown();
                std::thread::sleep(Duration::from_millis(120));
                panic!(
                    "[EOS STRESS] FAILED to connect to room '{}': {}.",
                    room_code, e
                );
            }
        };
        println!(
            "[EOS STRESS] Connected successfully! client_id={}, role={:?}, creative={}",
            cid, role, snap.creative_mode
        );
        if !snap.creative_mode && !role.is_admin() {
            cli.shutdown();
            std::thread::sleep(Duration::from_millis(120));
            panic!(
                "[EOS STRESS] Room '{}' is in Adventure mode; server must be in Creative mode (or grant admin) for upload.",
                room_code
            );
        }

        let io_timeout = Duration::from_secs(300u64.max((total_size as u64) / (128 * 1024)));

        // 1. Загрузка файла на EOS-сервер чанками по 64 КБ параллельно с 60 Гц пакетами движения
        cli.send_reliable(&ClientMsg::UploadMediaStart {
            tex_key: tex_key.clone(),
            total_bytes: total_size as u64,
            is_video: true,
        });
        let mut sent = 0usize;
        let mut acked = 0u64;
        let max_in_flight = (MEDIA_CHUNK_BYTES as u64) * 16;
        let mut ts = 1u64;
        let up_start = Instant::now();
        let mut last_state_send = Instant::now() - Duration::from_millis(20);
        let mut last_up_log = Instant::now();
        let mut up_done = false;
        while !up_done && up_start.elapsed() < io_timeout {
            while sent < total_size && (sent as u64).saturating_sub(acked) < max_in_flight {
                let end = (sent + MEDIA_CHUNK_BYTES).min(total_size);
                cli.send_reliable(&ClientMsg::UploadMediaChunk {
                    tex_key: tex_key.clone(),
                    offset: sent as u64,
                    chunk: expected_bytes[sent..end].to_vec(),
                });
                sent = end;
                if sent == total_size {
                    cli.send_reliable(&ClientMsg::UploadMediaFinish {
                        tex_key: tex_key.clone(),
                    });
                }
            }
            if last_state_send.elapsed() >= Duration::from_millis(16) {
                last_state_send = Instant::now();
                ts += 16;
                cli.send_unreliable(&ClientMsg::UpdatePlayerState(RemotePlayerState {
                    client_id: cid,
                    eye_pos: [(ts as f32 * 0.005).sin() * 3.0, 1.8, 0.0],
                    feet_y: 0.0,
                    yaw: -90.0,
                    pitch: 0.0,
                    player_height: 1.8,
                    subspace: 0,
                    is_creative: true,
                    is_grounded: true,
                    is_swimming: false,
                    crouch_t: 0.0,
                    lantern_active: false,
                    teleport_epoch: 1,
                    timestamp_ms: ts,
                }));
            }
            for ev in cli.poll_events() {
                match ev {
                    NetClientEvent::Disconnected(reason) => {
                        cli.shutdown();
                        panic!("[EOS STRESS] Disconnected during upload: {}", reason);
                    }
                    NetClientEvent::ServerMessage(ServerMsg::MediaChunkAck {
                        tex_key: k,
                        received_bytes,
                    }) if k == tex_key => {
                        acked = acked.max(received_bytes);
                        if acked == total_size as u64 && sent == total_size {
                            up_done = true;
                        }
                    }
                    _ => {}
                }
            }
            if last_up_log.elapsed() >= Duration::from_secs(5) {
                last_up_log = Instant::now();
                let elapsed_s = up_start.elapsed().as_secs_f64().max(0.01);
                println!(
                    "[EOS STRESS] Upload: {:.2}/{:.2} MB ({:.1}%, {:.2} MB/s, ping={}ms)",
                    acked as f64 / (1024.0 * 1024.0),
                    total_size as f64 / (1024.0 * 1024.0),
                    (acked as f64 / total_size.max(1) as f64) * 100.0,
                    (acked as f64 / (1024.0 * 1024.0)) / elapsed_s,
                    cli.my_ping_ms()
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if !up_done {
            cli.shutdown();
            std::thread::sleep(Duration::from_millis(120));
            panic!("Live EOS upload timed out at {}/{} bytes", acked, total_size);
        }
        let up_sec = up_start.elapsed().as_secs_f64();
        println!(
            "[EOS STRESS] Upload complete in {:.2}s ({:.2} MB/s, ping={}ms)",
            up_sec,
            (total_size as f64 / (1024.0 * 1024.0)) / up_sec.max(0.01),
            cli.my_ping_ms()
        );

        // 2. Запрашиваем этот же файл обратно с сервера
        cli.send_reliable(&ClientMsg::RequestTexture {
            tex_key: tex_key.clone(),
        });
        let mut got_bytes = Vec::with_capacity(total_size);
        let dl_start = Instant::now();
        let mut last_dl_log = Instant::now();
        let mut dl_done = false;
        while !dl_done && dl_start.elapsed() < io_timeout {
            for ev in cli.poll_events() {
                match ev {
                    NetClientEvent::Disconnected(reason) => {
                        cli.shutdown();
                        panic!("[EOS STRESS] Disconnected during download: {}", reason);
                    }
                    NetClientEvent::ServerMessage(msg) => match msg {
                        ServerMsg::MediaStreamStart { tex_key: k, .. } if k == tex_key => {
                            cli.send_reliable(&ClientMsg::MediaChunkAck {
                                tex_key: tex_key.clone(),
                                received_bytes: 0,
                            });
                        }
                        ServerMsg::MediaStreamChunk {
                            tex_key: k,
                            offset,
                            chunk,
                        } if k == tex_key => {
                            assert_eq!(offset as usize, got_bytes.len());
                            got_bytes.extend_from_slice(&chunk);
                            cli.send_reliable(&ClientMsg::MediaChunkAck {
                                tex_key: tex_key.clone(),
                                received_bytes: got_bytes.len() as u64,
                            });
                        }
                        ServerMsg::MediaStreamFinish { tex_key: k } if k == tex_key => {
                            dl_done = true;
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            if last_dl_log.elapsed() >= Duration::from_secs(5) {
                last_dl_log = Instant::now();
                let elapsed_s = dl_start.elapsed().as_secs_f64().max(0.01);
                println!(
                    "[EOS STRESS] Download: {:.2}/{:.2} MB ({:.1}%, {:.2} MB/s, ping={}ms)",
                    got_bytes.len() as f64 / (1024.0 * 1024.0),
                    total_size as f64 / (1024.0 * 1024.0),
                    (got_bytes.len() as f64 / total_size.max(1) as f64) * 100.0,
                    (got_bytes.len() as f64 / (1024.0 * 1024.0)) / elapsed_s,
                    cli.my_ping_ms()
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if !dl_done {
            cli.shutdown();
            std::thread::sleep(Duration::from_millis(120));
            panic!("Live EOS download timed out at {}/{} bytes", got_bytes.len(), total_size);
        }
        assert_eq!(got_bytes.len(), expected_bytes.len());
        assert_eq!(got_bytes, expected_bytes);
        let dl_sec = dl_start.elapsed().as_secs_f64();
        println!(
            "[EOS STRESS] Download verified in {:.2}s ({:.2} MB/s, ping={}ms)",
            dl_sec,
            (total_size as f64 / (1024.0 * 1024.0)) / dl_sec.max(0.01),
            cli.my_ping_ms()
        );
        cli.shutdown();
    } else {
        println!(
            "[EOS STRESS] Mode: HOST (ANTERIO_EOS_TEST_ROOM is not set). Starting local room to verify host creation..."
        );
        // Режим без второго ПК: поднимаем живой EOS-хост и проверяем регистрацию 100 МБ медиафайла
        let mut hl = HeadlessServerApp::new();
        hl.process_command("name Anterio EOS 100MB Stress");
        hl.process_command("password stress_pass");
        hl.process_command("bind eos");
        hl.process_command("eos code");
        let (start_out, _) = hl.process_command("start");
        assert!(
            start_out.iter().any(|l| l.contains("STARTED via EPIC EOS P2P")),
            "Failed to start EOS host: {:?}",
            start_out
        );
        let code_line = start_out
            .iter()
            .find(|l| l.contains("Room Code:"))
            .expect("Missing Room Code");
        let code = normalize_room_code(code_line.split("Room Code:").nth(1).unwrap().trim());
        println!(
            "[EOS STRESS] Host active! Room={}. Note: EOS DeviceID binds 1 PUID per OS device; set ANTERIO_EOS_TEST_ROOM={} on another PC to run full P2P 100MB loop.",
            code, code
        );
        std::thread::sleep(Duration::from_millis(800));
        let found = svc
            .find_room_by_code_blocking(&code, Duration::from_secs(10))
            .expect("Host room must be discoverable via EOS");
        assert_eq!(found.room_code, code);
        let _ = hl.process_command("stop");
        std::thread::sleep(Duration::from_millis(400));
    }

    if cleanup_file {
        let _ = std::fs::remove_file(&test_file);
    }
}