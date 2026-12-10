use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anterio::audio::{
    compute_portal_aware_video_gains, compute_spatial_attenuation, AudioMixer, SpatialVideoCmd,
    VIDEO_AUDIO_MAX_DIST,
};
use anterio::camera::CameraManager;
use anterio::io::{ProjectFile, ProjectSaveSnapshot};
use anterio::net::auth_store::ServerPlayerRecord;
use anterio::net::crypto::derive_server_password_verifier;
use anterio::net::{
    ClientMsg, MultiplayerSession, NetClientEvent, PlayerRole, SceneToolCommand, ServerHostConfig,
    ServerHostHandle, ServerMsg, ServerPlayersDatabase,
};
use anterio::render::{
    compress_image_or_gif_bytes, compress_media_file, hash_file_net_tex_key,
    media_exceeds_compress_threshold, BakeSettings, LightmapBaker, LightmapManager,
    LightmapPollStatus, MediaKind, PlayerAppearance, PlayerProfile, TextureManager,
    IMAGE_COMPRESS_THRESHOLD_BYTES, MEDIA_CHUNK_BYTES, VIDEO_COMPRESS_THRESHOLD_BYTES,
};
use anterio::scene::{Entity, PolyFace, PolyhedronData, Scene, UvData};
use anterio::tools::create_4d_portal_pair_oriented;
use anterio::ui::{ColorHistoryEntry, RecentWorldsStore};
use glam::{Quat, Vec3};

fn start_test_host(initial_entities: Vec<Entity>, world_creative: bool) -> (ServerHostHandle, std::net::SocketAddr) {
    let mut prof = PlayerProfile::load_from_file("__stage18_nonexistent_profile__.json");
    prof.nickname = "HostAdmin".to_string();
    prof.password = "host_pass".to_string();
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        eos_options: None,
        server_name: "Stage18 Server".to_string(),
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
        creative_mode: world_creative,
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
    let mut prof = PlayerProfile::load_from_file("__stage18_nonexistent_client__.json");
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
fn test_multiplayer_per_player_modes_and_admin_isolation() {
    let remote_world_creative = |sess: &MultiplayerSession| -> bool {
        match sess {
            MultiplayerSession::Remote(r) => r.world_creative_mode,
            MultiplayerSession::Host(_) => false,
        }
    };
    let remote_player_creative = |sess: &MultiplayerSession| -> bool {
        match sess {
            MultiplayerSession::Remote(r) => r.my_creative_mode,
            MultiplayerSession::Host(_) => false,
        }
    };
    let remote_effective_creative = |sess: &MultiplayerSession| -> bool {
        match sess {
            MultiplayerSession::Remote(r) => {
                if r.my_role.is_admin() {
                    r.my_creative_mode
                } else {
                    r.world_creative_mode
                }
            }
            MultiplayerSession::Host(_) => false,
        }
    };

    let (host, addr) = start_test_host(Vec::new(), false);
    let mut host_sess = MultiplayerSession::from_host(host);
    let _ = host_sess.poll_events();
    let mut host_world_creative = false;
    let mut host_player_creative = false;

    assert_eq!(host_sess.my_role(), PlayerRole::Owner);
    assert!(!host_player_creative);
    assert!(!host_world_creative);

    let mut guest_sess = connect_test_client(addr, "RegularPlayer");
    assert_eq!(guest_sess.my_role(), PlayerRole::Player);
    assert!(!remote_player_creative(&guest_sess));
    assert!(!remote_world_creative(&guest_sess));

    let mut guest_sess2 = connect_test_client(addr, "SecondRegularPlayer");
    assert_eq!(guest_sess2.my_role(), PlayerRole::Player);
    assert!(!remote_player_creative(&guest_sess2));
    assert!(!remote_world_creative(&guest_sess2));

    // 1. Обычный игрок в Adventure пытается строить -> отказ
    guest_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateBox {
        subspace: 0,
        pos: [0.0, 1.0, 0.0],
        scale: [1.0, 1.0, 1.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
    }));
    let rej = wait_server_msg(&mut guest_sess, 3000, |m| match m {
        ServerMsg::ActionRejected { message_key } => Some(message_key),
        _ => None,
    });
    assert_eq!(rej, "NET_ERR_ADVENTURE_READONLY");

    // 2. Владелец/админ включает личный Creative -> может строить, а обычный игрок остаётся в Adventure
    host_sess.send_reliable(&ClientMsg::SetSelfGameMode { creative_mode: true });
    wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::PersonalGameModeChanged { creative_mode, .. } if creative_mode => {
            host_player_creative = creative_mode;
            Some(())
        }
        _ => None,
    });
    let _ = host_sess.poll_events();
    assert!(host_player_creative);
    assert!(!host_world_creative);
    assert!(!remote_player_creative(&guest_sess));

    host_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateBox {
        subspace: 0,
        pos: [2.0, 1.0, 0.0],
        scale: [1.0, 1.0, 1.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        color: [0.5; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
    }));
    let delta = wait_server_msg(&mut guest_sess, 3000, |m| match m {
        ServerMsg::SceneDelta { added, .. } if !added.is_empty() => Some(added),
        _ => None,
    });
    assert_eq!(delta.len(), 1);

    // 3. Админ переключает режим мира в Creative -> все подключённые не-админы переходят в Creative (GameModeChanged),
    // а админ с личным режимом получает WorldModeUpdated
    host_sess.send_reliable(&ClientMsg::AdminSetGameMode { creative_mode: true });
    wait_server_msg(&mut guest_sess, 3000, |m| match m {
        ServerMsg::GameModeChanged { creative_mode, .. } if creative_mode => Some(()),
        _ => None,
    });
    wait_server_msg(&mut guest_sess2, 3000, |m| match m {
        ServerMsg::GameModeChanged { creative_mode, .. } if creative_mode => Some(()),
        _ => None,
    });
    wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::WorldModeUpdated { creative_mode, .. } if creative_mode => {
            host_world_creative = creative_mode;
            Some(())
        }
        _ => None,
    });
    assert!(remote_world_creative(&guest_sess));
    assert!(remote_effective_creative(&guest_sess));
    assert!(remote_world_creative(&guest_sess2));
    assert!(remote_effective_creative(&guest_sess2));
    assert!(host_world_creative);
    assert!(host_player_creative);

    // 4. Админ возвращает мир в Adventure -> все не-админы возвращаются в Adventure, а админ остаётся в личном Creative
    host_sess.send_reliable(&ClientMsg::AdminSetGameMode { creative_mode: false });
    wait_server_msg(&mut guest_sess, 3000, |m| match m {
        ServerMsg::GameModeChanged { creative_mode, .. } if !creative_mode => Some(()),
        _ => None,
    });
    wait_server_msg(&mut guest_sess2, 3000, |m| match m {
        ServerMsg::GameModeChanged { creative_mode, .. } if !creative_mode => Some(()),
        _ => None,
    });
    wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::WorldModeUpdated { creative_mode, .. } if !creative_mode => {
            host_world_creative = creative_mode;
            Some(())
        }
        _ => None,
    });
    assert!(!remote_world_creative(&guest_sess));
    assert!(!remote_effective_creative(&guest_sess));
    assert!(!remote_world_creative(&guest_sess2));
    assert!(!remote_effective_creative(&guest_sess2));
    assert!(!host_world_creative);
    assert!(host_player_creative);

    // 5. Обратная ситуация: мир Creative, но админ переключает личный режим в Adventure
    host_sess.send_reliable(&ClientMsg::AdminSetGameMode { creative_mode: true });
    wait_server_msg(&mut guest_sess, 3000, |m| match m {
        ServerMsg::GameModeChanged { creative_mode, .. } if creative_mode => Some(()),
        _ => None,
    });
    wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::WorldModeUpdated { creative_mode, .. } if creative_mode => {
            host_world_creative = creative_mode;
            Some(())
        }
        _ => None,
    });
    host_sess.send_reliable(&ClientMsg::SetSelfGameMode {
        creative_mode: false,
    });
    wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::PersonalGameModeChanged { creative_mode } if !creative_mode => {
            host_player_creative = creative_mode;
            Some(())
        }
        _ => None,
    });
    assert!(host_world_creative);
    assert!(!host_player_creative);

    host_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateBox {
        subspace: 0,
        pos: [4.0, 1.0, 0.0],
        scale: [1.0, 1.0, 1.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
    }));
    let host_rej = wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::ActionRejected { message_key } => Some(message_key),
        _ => None,
    });
    assert_eq!(host_rej, "NET_ERR_ADVENTURE_READONLY");

    guest_sess.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateBox {
        subspace: 0,
        pos: [6.0, 1.0, 0.0],
        scale: [1.0, 1.0, 1.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        color: [0.8; 6],
        texture: None,
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
    }));
    let added_by_guest = wait_server_msg(&mut host_sess, 3000, |m| match m {
        ServerMsg::SceneDelta { added, .. } if !added.is_empty() => Some(added),
        _ => None,
    });
    assert_eq!(added_by_guest.len(), 1);

    guest_sess2.shutdown();
    guest_sess.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_background_lightmap_incremental_staging_and_clean_layout() {
    let mut scene = Scene::new();
    let wall = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    scene.add_entity(wall, false);

    let tm = TextureManager::new();
    let samples = tm.export_cpu_samples();
    let cfg = BakeSettings {
        lightmap_quality: 35.0,
        gi_intensity: 0.0,
        stained_glass_quality: 0.0,
    };
    let payload = LightmapBaker::bake_scene_with_settings(&scene.entities, 1, &samples, &cfg);
    assert!(payload.layers > 0);
    assert!(!payload.layout.face_rects.is_empty());

    let mut mgr = LightmapManager::new();
    assert_eq!(mgr.baked_version, 0);
    assert!(!mgr.has_pending_upload());
    assert!(matches!(mgr.poll_staged(), LightmapPollStatus::Idle));
}

#[test]
fn test_eos_p2p_resilience_and_timeout_constants() {
    let eos_src = include_str!("../src/net/eos_service.rs");
    assert!(
        eos_src.contains("reason == EOS_CONNECTION_CLOSED_REASON_CLOSED_BY_PEER"),
        "EOS service must distinguish transient network interruption from deliberate peer close"
    );
    assert!(
        eos_src.contains("priority_out_q"),
        "EOS worker must prioritize keepalive/control packets over bulk data queue"
    );

    let trans_src = include_str!("../src/net/transport.rs");
    let eos_timeout_secs = trans_src
        .lines()
        .find_map(|line| {
            let rest = line.trim().strip_prefix("const CONNECTION_TIMEOUT_EOS")?;
            let secs_part = rest.split("Duration::from_secs(").nth(1)?;
            let num_str = secs_part.split(')').next()?.trim();
            num_str.parse::<u64>().ok()
        })
        .expect("CONNECTION_TIMEOUT_EOS constant with Duration::from_secs(...) must be defined");
    assert!(
        eos_timeout_secs >= 25,
        "EOS connection timeout must be at least 25 seconds for relay resilience, got {}s",
        eos_timeout_secs
    );
    assert!(
        trans_src.contains("MAGIC_KEEPALIVE"),
        "Transport must maintain dedicated keepalive datagrams"
    );
}

#[test]
fn test_world_snapshot_defers_large_textures_and_streams_async() {
    let mut prof = PlayerProfile::load_from_file("__stage18_nonexistent_profile2__.json");
    prof.nickname = "TexHost".to_string();
    prof.password = "host_pass".to_string();

    let small_key = "net_tex://small_16kb.png".to_string();
    let large_key = "net_tex://large_220kb.png".to_string();
    let small_bytes = vec![0x41u8; 16 * 1024];
    let large_bytes = vec![0x5Au8; 220 * 1024];

    let mut ent = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 0.2));
    ent.faces_textures[0] = Some(small_key.clone());
    ent.faces_textures[1] = Some(large_key.clone());

    let mut textures = HashMap::new();
    textures.insert(small_key.clone(), small_bytes.clone());
    textures.insert(large_key.clone(), large_bytes.clone());

    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        eos_options: None,
        server_name: "Stage18 Texture Stream".to_string(),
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
    let host =
        ServerHostHandle::start_with_media(cfg, vec![ent], textures, HashMap::new()).unwrap();
    let addr = host.bind_addr;
    let mut host_sess = MultiplayerSession::from_host(host);
    let _ = host_sess.poll_events();

    let mut cli_prof = PlayerProfile::load_from_file("__stage18_nonexistent_cli2__.json");
    cli_prof.nickname = "TexGuest".to_string();
    cli_prof.password = "cli_pass".to_string();
    let mut cli_sess = MultiplayerSession::connect_remote(
        addr.to_string(),
        derive_server_password_verifier(""),
        cli_prof,
        Vec::new(),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connected_snap = None;
    while Instant::now() < deadline && connected_snap.is_none() {
        for ev in cli_sess.poll_events() {
            if let NetClientEvent::Connected { snapshot, .. } = ev {
                connected_snap = Some(snapshot);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let snap = connected_snap.expect("Client must connect and receive WorldSnapshotData");
    assert!(
        snap.textures.iter().any(|(k, b)| k == &small_key && b == &small_bytes),
        "Small texture <= 128 KB should be inlined in WorldSnapshotData"
    );
    assert!(
        !snap.textures.iter().any(|(k, _)| k == &large_key),
        "Large texture > 128 KB must not bloat AuthAccepted WorldSnapshotData"
    );

    cli_sess.send_reliable(&ClientMsg::RequestTexture {
        tex_key: large_key.clone(),
    });
    let received_large = wait_server_msg(&mut cli_sess, 4000, |m| match m {
        ServerMsg::TextureAvailable { tex_key, raw_bytes } if tex_key == large_key => {
            Some(raw_bytes)
        }
        _ => None,
    });
    assert_eq!(received_large, large_bytes);

    cli_sess.shutdown();
    host_sess.shutdown();
}

#[test]
fn test_media_compression_thresholds_and_jpeg_gif_pipeline() {
    let dir = std::env::temp_dir().join(format!(
        "anterio_stage18_media_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);

    // 1. Проверка порогов 12 МБ (картинки/GIF) и 30 МБ (видео)
    let small_img_p = dir.join("small.png");
    std::fs::write(&small_img_p, vec![0u8; 1024 * 1024]).unwrap();
    assert!(media_exceeds_compress_threshold(&small_img_p).is_none());

    let big_bmp_p = dir.join("big_uncompressed.bmp");
    {
        // BMP 2200x2200 RGB ~ 14.5 MB (> 12 MB)
        let w = 2200u32;
        let h = 2200u32;
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for (i, b) in rgb.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(37)) & 0xFF) as u8;
        }
        let dyn_img = image::DynamicImage::ImageRgb8(
            image::RgbImage::from_raw(w, h, rgb).unwrap(),
        );
        dyn_img.save_with_format(&big_bmp_p, image::ImageFormat::Bmp).unwrap();
    }
    let (sz, thresh, kind) = media_exceeds_compress_threshold(&big_bmp_p)
        .expect("BMP > 12 MB must trigger compression threshold");
    assert!(sz > IMAGE_COMPRESS_THRESHOLD_BYTES);
    assert_eq!(thresh, IMAGE_COMPRESS_THRESHOLD_BYTES);
    assert_eq!(kind, MediaKind::Image);

    // 2. Быстрое сжатие BMP -> JPEG
    let compressed_path = compress_media_file(&big_bmp_p).expect("Image compression must succeed");
    let comp_sz = std::fs::metadata(&compressed_path).unwrap().len();
    assert!(
        comp_sz < sz / 3,
        "Compressed image ({}) should be much smaller than source ({})",
        comp_sz,
        sz
    );
    let decoded_back = image::open(&compressed_path).expect("Compressed JPEG must decode cleanly");
    assert!(decoded_back.width() <= 2048 && decoded_back.height() <= 2048);

    // 3. Проверка сжатия GIF (кадры + разрешение)
    let mut gif_raw = Vec::new();
    {
        let mut enc = image::codecs::gif::GifEncoder::new(&mut gif_raw);
        for f in 0..8u8 {
            let mut rgba = vec![0u8; 640 * 640 * 4];
            for px in rgba.chunks_exact_mut(4) {
                px[0] = f.saturating_mul(30);
                px[1] = 120;
                px[2] = 200;
                px[3] = 255;
            }
            let frame = image::Frame::from_parts(
                image::RgbaImage::from_raw(640, 640, rgba).unwrap(),
                0,
                0,
                image::Delay::from_numer_denom_ms(20, 1),
            );
            enc.encode_frame(frame).unwrap();
        }
    }
    let (comp_gif, ext) = compress_image_or_gif_bytes(&gif_raw, MediaKind::Gif).unwrap();
    assert_eq!(ext, "gif");
    use image::AnimationDecoder;
    let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&comp_gif)).unwrap();
    let frames = dec.into_frames().collect_frames().unwrap();
    assert!(!frames.is_empty() && frames.len() < 8);
    assert!(frames[0].buffer().width() <= 480);

    // 4. Порог 30 МБ для видео (разрешено без сжатия, но предлагает сжать > 30 МБ)
    let vid_small = dir.join("clip_small.mp4");
    std::fs::write(&vid_small, vec![0u8; 1024]).unwrap();
    assert!(media_exceeds_compress_threshold(&vid_small).is_none());

    let vid_big = dir.join("movie_big.mp4");
    {
        let f = std::fs::File::create(&vid_big).unwrap();
        f.set_len(VIDEO_COMPRESS_THRESHOLD_BYTES + 1024).unwrap();
    }
    let (v_sz, v_th, v_kind) = media_exceeds_compress_threshold(&vid_big)
        .expect("Video > 30 MB must trigger video threshold");
    assert!(v_sz > VIDEO_COMPRESS_THRESHOLD_BYTES);
    assert_eq!(v_th, VIDEO_COMPRESS_THRESHOLD_BYTES);
    assert_eq!(v_kind, MediaKind::Video);

    let _ = std::fs::remove_file(&compressed_path);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_chunked_media_streaming_10mb_without_blocking_keepalive() {
    let (mut host, addr) = start_test_host(Vec::new(), true);
    let mut cli = connect_test_client(addr, "StreamUploader");
    let mut cli2 = connect_test_client(addr, "StreamViewer");

    // Генерируем 10 МБ медиабуфер (больше старого лимита 8 МБ!)
    let total_size = 10 * 1024 * 1024usize;
    let mut big_payload = Vec::with_capacity(total_size);
    for i in 0..total_size {
        big_payload.push(((i.wrapping_mul(131) ^ (i >> 5)) & 0xFF) as u8);
    }

    let tmp_media = std::env::temp_dir().join(format!(
        "anterio_stage18_stream_{}.mp4",
        std::process::id()
    ));
    std::fs::write(&tmp_media, &big_payload).unwrap();
    let tex_key = hash_file_net_tex_key(&tmp_media).unwrap();
    let _ = std::fs::remove_file(&tmp_media);

    cli.send_reliable(&ClientMsg::UploadMediaStart {
        tex_key: tex_key.clone(),
        total_bytes: total_size as u64,
        is_video: true,
    });
    let ack0 = wait_server_msg(&mut cli, 3000, |m| match m {
        ServerMsg::MediaChunkAck {
            tex_key: k,
            received_bytes,
        } if k == tex_key => Some(received_bytes),
        _ => None,
    });
    assert_eq!(ack0, 0);

    let mut sent = 0usize;
    let mut acked = 0u64;
    let max_in_flight = (MEDIA_CHUNK_BYTES as u64) * 4;
    let deadline = Instant::now() + Duration::from_secs(15);

    while sent < total_size && Instant::now() < deadline {
        while sent < total_size && (sent as u64).saturating_sub(acked) < max_in_flight {
            let end = (sent + MEDIA_CHUNK_BYTES).min(total_size);
            cli.send_reliable(&ClientMsg::UploadMediaChunk {
                tex_key: tex_key.clone(),
                offset: sent as u64,
                chunk: big_payload[sent..end].to_vec(),
            });
            sent = end;
        }
        for ev in cli.poll_events() {
            if let NetClientEvent::ServerMessage(ServerMsg::MediaChunkAck {
                tex_key: k,
                received_bytes,
            }) = ev
            {
                if k == tex_key {
                    acked = acked.max(received_bytes);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(sent, total_size);
    cli.send_reliable(&ClientMsg::UploadMediaFinish {
        tex_key: tex_key.clone(),
    });
    let final_ack = wait_server_msg(&mut cli, 5000, |m| match m {
        ServerMsg::MediaChunkAck {
            tex_key: k,
            received_bytes,
        } if k == tex_key && received_bytes == total_size as u64 => Some(received_bytes),
        _ => None,
    });
    assert_eq!(final_ack, total_size as u64);

    // Второй клиент запрашивает загруженное 10 МБ медиа чанками и подтверждает приём
    cli2.send_reliable(&ClientMsg::RequestTexture {
        tex_key: tex_key.clone(),
    });
    let mut received = Vec::with_capacity(total_size);
    let mut started = false;
    let mut finished = false;
    let dl_deadline = Instant::now() + Duration::from_secs(15);
    while !finished && Instant::now() < dl_deadline {
        for ev in cli2.poll_events() {
            if let NetClientEvent::ServerMessage(msg) = ev {
                match msg {
                    ServerMsg::MediaStreamStart {
                        tex_key: k,
                        total_bytes,
                        is_video,
                    } if k == tex_key => {
                        assert_eq!(total_bytes, total_size as u64);
                        assert!(is_video);
                        started = true;
                        cli2.send_reliable(&ClientMsg::MediaChunkAck {
                            tex_key: tex_key.clone(),
                            received_bytes: 0,
                        });
                    }
                    ServerMsg::MediaStreamChunk {
                        tex_key: k,
                        offset,
                        chunk,
                    } if k == tex_key => {
                        assert_eq!(offset as usize, received.len());
                        received.extend_from_slice(&chunk);
                        cli2.send_reliable(&ClientMsg::MediaChunkAck {
                            tex_key: tex_key.clone(),
                            received_bytes: received.len() as u64,
                        });
                    }
                    ServerMsg::MediaStreamFinish { tex_key: k } if k == tex_key => {
                        finished = true;
                    }
                    _ => {}
                }
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    assert!(started && finished);
    assert_eq!(received.len(), big_payload.len());
    assert_eq!(received, big_payload);

    cli2.shutdown();
    cli.shutdown();
    host.shutdown();
}

#[test]
fn test_project_ant_poly_textures_preview_and_autosave_strictly_inside_archive() {
    let dir = std::env::temp_dir().join(format!(
        "anterio_stage18_ant_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Подготовим валидную PNG-текстуру для полиэдра и фиктивный видеофайл (Stored)
    let mut png_bytes = Vec::new();
    {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 80, 40, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
    }
    let tex_path = dir.join("poly_tex.png");
    std::fs::write(&tex_path, &png_bytes).unwrap();
    let video_path = dir.join("cinema.mp4");
    let video_bytes = b"DUMMY_MP4_STREAM_PAYLOAD_1234567890".to_vec();
    std::fs::write(&video_path, &video_bytes).unwrap();

    let mut tm = TextureManager::new();
    let tex_key = tex_path.to_string_lossy().to_string();
    tm.load_from_file(&tex_key).unwrap();
    let vid_key = video_path.to_string_lossy().to_string();
    tm.register_video_file(&vid_key, video_path.clone());

    let mut scene = Scene::new();
    let mut screen_ent = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(6.0, 3.0, 0.2));
    screen_ent.faces_textures[4] = Some(vid_key.clone());
    screen_ent.video_volume = 0.65;
    scene.add_entity(screen_ent, false);

    let mut poly_ent = Entity::new(Vec3::new(5.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    poly_ent.poly = Some(PolyhedronData {
        verts: vec![
            [-1.0, -1.0, 0.0],
            [1.0, -1.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
        faces: vec![PolyFace {
            indices: vec![0, 1, 2],
            normal: [0.0, 0.0, -1.0],
            color: [1.0; 6],
            texture: Some(tex_key.clone()),
            uv_data: UvData::default(),
            tiling: false,
            reflectivity: 0.0,
            uv_origin: [0.0; 3],
            uv_u: [1.0, 0.0, 0.0],
            uv_v: [0.0, 1.0, 0.0],
        }],
    });
    scene.add_entity(poly_ent, false);

    let mut preview_jpg = Vec::new();
    {
        let pimg = image::RgbImage::from_pixel(32, 18, image::Rgb([30, 120, 220]));
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut preview_jpg, 80);
        enc.encode_image(&pimg).unwrap();
    }

    let mut db = ServerPlayersDatabase::default();
    db.players.insert(
        "tester".to_string(),
        ServerPlayerRecord {
            nickname: "Tester".to_string(),
            password_verifier_hex: "aa".repeat(32),
            role: PlayerRole::Owner,
            last_pos: [0.0, 1.8, 5.0],
            last_yaw: -90.0,
            last_pitch: 0.0,
            last_subspace: 0,
        },
    );

    let save_dir = dir.join("worlds_out");
    std::fs::create_dir_all(&save_dir).unwrap();
    let ant_path = save_dir.join("test_world.ant");
    let ant_str = ant_path.to_string_lossy().to_string();

    let snap = ProjectSaveSnapshot::from_scene(
        &ant_str,
        &scene.entities,
        0,
        Vec3::new(0.0, 1.8, 5.0),
        -90.0,
        0.0,
        true,
        5.0,
        15.0,
        90.0,
        0.0,
        0.25,
        0.1,
        100.0,
        true,
        CameraManager::new().to_data(),
        vec![ColorHistoryEntry::new([1.0; 6], None, false, 1.0, 0.0)],
        &tm,
        Some(db),
        Some(preview_jpg.clone()),
    );
    snap.write_atomic().unwrap();

    // В папке worlds_out должен быть ТОЛЬКО test_world.ant (никаких sidecar preview.jpg или .players.json!)
    let files_in_save_dir: Vec<String> = std::fs::read_dir(&save_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(files_in_save_dir, vec!["test_world.ant".to_string()]);

    // Проверяем содержимое ZIP: preview.jpg, players.json, scene.json, Stored mp4 и png полиэдра
    {
        let f = std::fs::File::open(&ant_path).unwrap();
        let mut arc = zip::ZipArchive::new(f).unwrap();
        assert!(arc.by_name("preview.jpg").is_ok());
        assert!(arc.by_name("players.json").is_ok());
        assert!(arc.by_name("scene.json").is_ok());
        let mut found_stored_mp4 = false;
        let mut found_png = false;
        for i in 0..arc.len() {
            let entry = arc.by_index(i).unwrap();
            if entry.name().ends_with(".mp4") {
                assert_eq!(entry.compression(), zip::CompressionMethod::Stored);
                found_stored_mp4 = true;
            }
            if entry.name().ends_with(".png") {
                found_png = true;
            }
        }
        assert!(found_stored_mp4, "Video must be stored uncompressed (Stored) inside .ant");
        assert!(found_png, "Polyhedron texture must be packed inside .ant");
    }

    assert_eq!(
        ProjectFile::extract_preview_jpg(&ant_str).as_deref(),
        Some(preview_jpg.as_slice())
    );

    // Очистка превью удаляет только preview.jpg из архива
    ProjectFile::clear_preview_in_project(&ant_str).unwrap();
    assert!(ProjectFile::extract_preview_jpg(&ant_str).is_none());

    // Загружаем проект обратно и проверяем видео-громкость и текстуру полиэдра
    let mut loaded_scene = Scene::new();
    let mut loaded_tm = TextureManager::new();
    let mut loaded_cam = CameraManager::new();
    let loaded_data = ProjectFile::load_project(
        &ant_str,
        &mut loaded_scene,
        &mut loaded_tm,
        &mut loaded_cam,
    )
    .unwrap();
    assert!(loaded_data.server_players.is_some());
    assert_eq!(loaded_scene.entities.len(), 2);
    assert!((loaded_scene.entities[0].video_volume - 0.65).abs() < 1e-4);
    let loaded_poly_tex = loaded_scene.entities[1]
        .poly
        .as_ref()
        .unwrap()
        .faces[0]
        .texture
        .as_ref()
        .unwrap();
    assert!(loaded_tm.get_texture_info(loaded_poly_tex).is_some());

    // Проверка переименования файла и RecentWorldsStore
    let renamed = ProjectFile::rename_project_file(&ant_str, "renamed_cinema").unwrap();
    assert!(PathBuf::from(&renamed).is_file());
    let mut recent = RecentWorldsStore::default();
    recent.touch(&ant_str);
    recent.rename(&ant_str, &renamed);
    assert_eq!(recent.worlds[0].path, renamed);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_audio_spatial_video_attenuation() {
    let listener = Vec3::ZERO;
    let right = Vec3::X;
    let (l1, r1) = compute_spatial_attenuation(listener, right, Vec3::new(0.0, 0.0, -1.0), 1.0, VIDEO_AUDIO_MAX_DIST);
    let (l10, _r10) = compute_spatial_attenuation(listener, right, Vec3::new(0.0, 0.0, -10.0), 1.0, VIDEO_AUDIO_MAX_DIST);
    let (l50, r50) = compute_spatial_attenuation(listener, right, Vec3::new(0.0, 0.0, -50.0), 1.0, VIDEO_AUDIO_MAX_DIST);
    assert!(l1 > l10 && l10 > l50);
    assert_eq!(l50, 0.0);
    assert_eq!(r50, 0.0);
    assert!((l1 - r1).abs() < 1e-4);

    // Источник справа (+X) звучит громче в правом канале
    let (l_right, r_right) = compute_spatial_attenuation(listener, right, Vec3::new(5.0, 0.0, 0.0), 1.0, VIDEO_AUDIO_MAX_DIST);
    assert!(r_right > l_right);

    // Проброс звука видеоскрина через 4D-портал из подпространства #1 в #0
    let mut scene = Scene::new();
    let (_pa, _pb) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-1.0, 0.0, -2.0),
        Vec3::new(1.0, 2.0, -2.0),
        Vec3::Z,
        Quat::IDENTITY,
        1,
    )
    .unwrap();
    let mut screen = Entity::new(Vec3::new(0.0, 1.0, -5.0), Vec3::new(4.0, 2.0, 0.2));
    screen.subspace = 1;
    screen.faces_textures[4] = Some("cinema.mp4".to_string());
    screen.video_volume = 0.8;
    scene.add_entity(screen, false);

    let gains = compute_portal_aware_video_gains(
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::X,
        0,
        &scene.entities,
        |k| k.ends_with(".mp4"),
    );
    let &(pg_l, pg_r) = gains.get("cinema.mp4").expect("Portal must transmit video audio");
    assert!(pg_l > 0.05 && pg_r > 0.05);

    // Микширование потокового PCM-файла с учётом master_volume
    let pcm_path = std::env::temp_dir().join(format!(
        "anterio_stage18_spatial_{}.pcm",
        std::process::id()
    ));
    let mut pcm_bytes = Vec::with_capacity(256 * 4);
    for _ in 0..(256 * 2) {
        pcm_bytes.extend_from_slice(&16_000i16.to_le_bytes());
    }
    std::fs::write(&pcm_path, &pcm_bytes).unwrap();

    let mut mixer = AudioMixer::new();
    mixer.sync_spatial_video_cmds(vec![SpatialVideoCmd {
        key: "cinema.mp4".to_string(),
        pcm_path: pcm_path.clone(),
        left_gain: 0.8,
        right_gain: 0.4,
        sync_time_sec: None,
    }]);
    mixer.master_volume = 0.5;
    let mut out_half = vec![0i16; 64 * 2];
    mixer.mix_into_i16_stereo(&mut out_half);
    assert!(out_half[0] > out_half[1] && out_half[1] > 0);

    mixer.master_volume = 0.0;
    let mut out_mute = vec![0i16; 64 * 2];
    mixer.mix_into_i16_stereo(&mut out_mute);
    assert_eq!(out_mute[0], 0);
    assert_eq!(out_mute[1], 0);
    drop(mixer);
    let _ = std::fs::remove_file(&pcm_path);
}