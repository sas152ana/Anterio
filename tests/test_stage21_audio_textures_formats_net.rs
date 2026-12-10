use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anterio::audio::{compute_portal_aware_media_audio_gains, AudioMixer, SpatialVideoCmd};
use anterio::camera::CameraManager;
use anterio::io::{ProjectFile, ProjectSaveSnapshot};
use anterio::net::crypto::derive_server_password_verifier;
use anterio::net::{
    ClientMsg, MultiplayerSession, NetClientEvent, SceneToolCommand, ServerHostConfig,
    ServerHostHandle, ServerMsg, ServerPlayersDatabase,
};
use anterio::render::{
    decode_audio_to_pcm_file, hash_file_net_tex_key, is_audio_extension, is_image_extension,
    is_supported_media_extension, is_video_extension, parse_ffmpeg_probe_output, BakeSettings,
    LightmapBaker, LightmapLayout, PlayerAppearance, PlayerProfile, TextureManager,
    MEDIA_CHUNK_BYTES,
};
use anterio::scene::{
    ChunkMeshBuilder, DoorType, Entity, PlaneIndex, PolyFace, PolyhedronData, Scene, UvData,
};
use anterio::tools::{create_4d_portal_pair_oriented, DoorManager};
use glam::{Quat, Vec3};

fn write_test_wav_mono(path: &std::path::Path, sample_rate: u32, samples: &[i16]) {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut f = std::fs::File::create(path).unwrap();
    f.write_all(b"RIFF").unwrap();
    f.write_all(&riff_size.to_le_bytes()).unwrap();
    f.write_all(b"WAVE").unwrap();
    f.write_all(b"fmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap(); // PCM fmt chunk size
    f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM format
    f.write_all(&1u16.to_le_bytes()).unwrap(); // Mono
    f.write_all(&sample_rate.to_le_bytes()).unwrap();
    f.write_all(&(sample_rate * 2).to_le_bytes()).unwrap(); // byte rate
    f.write_all(&2u16.to_le_bytes()).unwrap(); // block align
    f.write_all(&16u16.to_le_bytes()).unwrap(); // bits per sample
    f.write_all(b"data").unwrap();
    f.write_all(&data_bytes.to_le_bytes()).unwrap();
    for &s in samples {
        f.write_all(&s.to_le_bytes()).unwrap();
    }
    f.flush().unwrap();
}

fn start_test_host(
    initial_entities: Vec<Entity>,
    initial_textures: HashMap<String, Vec<u8>>,
    initial_media: HashMap<String, PathBuf>,
) -> (ServerHostHandle, std::net::SocketAddr) {
    let mut prof = PlayerProfile::load_from_file("__stage21_nonexistent_host__.json");
    prof.nickname = "HostS21".to_string();
    prof.password = "host_pass".to_string();
    let cfg = ServerHostConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        eos_options: None,
        server_name: "Stage21 Server".to_string(),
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
        initial_textures,
        initial_media,
    )
    .unwrap();
    let addr = host.bind_addr;
    (host, addr)
}

fn connect_test_client(addr: std::net::SocketAddr, nick: &str) -> (MultiplayerSession, bool) {
    let mut prof = PlayerProfile::load_from_file("__stage21_nonexistent_client__.json");
    prof.nickname = nick.to_string();
    prof.password = format!("{}_pass", nick);
    let mut sess = MultiplayerSession::connect_remote(
        addr.to_string(),
        derive_server_password_verifier(""),
        prof,
        Vec::new(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut connected = false;
    let mut saw_clock_sync = false;
    while Instant::now() < deadline {
        for ev in sess.poll_events() {
            match ev {
                NetClientEvent::Connected { .. } => connected = true,
                NetClientEvent::ServerMessage(ServerMsg::MediaClockSync { .. }) => {
                    saw_clock_sync = true;
                }
                _ => {}
            }
        }
        if connected {
            return (sess, saw_clock_sync);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("Client '{}' failed to connect within timeout", nick);
}

#[test]
fn test_new_image_formats_and_content_based_sniffing() {
    let dir = std::env::temp_dir().join(format!("anterio_stage21_fmt_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    for ext in ["png", "jpg", "bmp", "gif", "webp", "tga", "tiff", "ico", "qoi", "ppm"] {
        assert!(is_image_extension(&format!("pic.{}", ext)));
        assert!(is_supported_media_extension(&format!("pic.{}", ext)));
    }
    for ext in ["mp4", "mkv", "avi", "mov", "webm", "m4v", "flv", "wmv", "ts"] {
        assert!(is_video_extension(&format!("vid.{}", ext)));
        assert!(is_supported_media_extension(&format!("vid.{}", ext)));
    }
    for ext in ["mp3", "wav", "ogg", "opus", "flac", "m4a", "aac", "wma", "aiff"] {
        assert!(is_audio_extension(&format!("aud.{}", ext)));
        assert!(is_supported_media_extension(&format!("aud.{}", ext)));
    }

    let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([40, 180, 230, 255]));
    let dyn_img = image::DynamicImage::ImageRgba8(img);
    let mut tm = TextureManager::new();

    for (fmt, ext) in [
        (image::ImageFormat::WebP, "webp"),
        (image::ImageFormat::Tga, "tga"),
        (image::ImageFormat::Tiff, "tiff"),
        (image::ImageFormat::Ico, "ico"),
        (image::ImageFormat::Qoi, "qoi"),
        (image::ImageFormat::Pnm, "ppm"),
    ] {
        let mut buf = Vec::new();
        dyn_img
            .write_to(&mut std::io::Cursor::new(&mut buf), fmt)
            .unwrap();
        let key = format!("mem_test.{}", ext);
        let tid = tm.load_from_memory(&key, &buf);
        assert!(tid.is_some(), "Failed loading format {}", ext);
        let info = tm.get_texture_info(&key).unwrap();
        assert_eq!((info.width, info.height), (8, 8));
    }

    // Проверка подмены расширения (PNG и WebP байты, сохранённые как .jpg)
    let mut png_buf = Vec::new();
    dyn_img
        .write_to(&mut std::io::Cursor::new(&mut png_buf), image::ImageFormat::Png)
        .unwrap();
    let spoof_png_path = dir.join("spoof_png.jpg");
    std::fs::write(&spoof_png_path, &png_buf).unwrap();
    assert!(image::load_from_memory(&std::fs::read(&spoof_png_path).unwrap()).is_ok());
    assert!(tm
        .load_from_file(&spoof_png_path.to_string_lossy())
        .is_some());

    let mut gif_buf = Vec::new();
    {
        let mut enc = image::codecs::gif::GifEncoder::new(&mut gif_buf);
        let frame = image::Frame::from_parts(
            image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 200, 90, 255])),
            0,
            0,
            image::Delay::from_numer_denom_ms(50, 1),
        );
        enc.encode_frame(frame).unwrap();
    }
    let spoof_gif_path = dir.join("spoof_gif.jpg");
    std::fs::write(&spoof_gif_path, &gif_buf).unwrap();
    assert!(tm
        .load_from_file(&spoof_gif_path.to_string_lossy())
        .is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_ffmpeg_probe_parser_mkv_mov_vfr_rotation_and_alpha() {
    let mov_rotated = "\
Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'phone.mov':
  Duration: 00:01:23.50, start: 0.000000, bitrate: 4500 kb/s
  Stream #0:0[0x1](und): Video: hevc (Main) (hvc1 / 0x31637668), yuv420p(tv, bt709), 1920x1080, 30.01 fps, 30 tbr, 600 tbn
    Metadata:
      rotate          : 90
    Side data:
      displaymatrix: rotation of -90.00 degrees
  Stream #0:1[0x2](eng): Audio: aac (LC), 48000 Hz, stereo, fltp, 128 kb/s
";
    let p_mov = parse_ffmpeg_probe_output(mov_rotated);
    assert_eq!((p_mov.width, p_mov.height), (1080, 1920));
    assert!((p_mov.fps - 30.01).abs() < 0.05);
    assert!(p_mov.has_audio);
    assert!(!p_mov.has_alpha);
    assert!((p_mov.duration_sec - 83.5).abs() < 0.1);
    assert_eq!(p_mov.video_stream_idx, Some(0));

    let mkv_attached_and_vfr = "\
Input #0, matroska,webm, from 'clip.mkv':
  Duration: 00:00:12.00, start: 0.000000
  Stream #0:0: Video: mjpeg (Baseline), yuvj420p(pc), 500x500, 90k tbr, 90k tbn (attached pic)
  Stream #0:1: Video: vp9 (Profile 0), yuva420p(tv, bt709/unknown/unknown), 800x600, SAR 1:1 DAR 4:3, 1k tbr, 1k tbn
";
    let p_mkv = parse_ffmpeg_probe_output(mkv_attached_and_vfr);
    assert_eq!(p_mkv.video_stream_idx, Some(1));
    assert_eq!((p_mkv.width, p_mkv.height), (800, 600));
    assert!(p_mkv.has_alpha);
    assert!(!p_mkv.has_audio);
    // VFR 1k tbr (> 240 fps) не должен загонять fps в 120.0
    assert!((p_mkv.fps - 30.0).abs() < 0.1);
}

#[test]
fn test_symphonia_wav_decode_to_44100_stereo_pcm_and_spatial_audio() {
    let dir = std::env::temp_dir().join(format!("anterio_stage21_aud_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Генерируем 0.25 сек моно WAV с частотой 22050 Hz (проверяет и Symphonia, и ресемплинг к 44100 Hz stereo)
    let wav_path = dir.join("tone.wav");
    let n_src = 22050 / 4;
    let mut samples = Vec::with_capacity(n_src);
    for i in 0..n_src {
        let t = i as f32 / 22050.0;
        samples.push(((t * 440.0 * std::f32::consts::TAU).sin() * 14000.0) as i16);
    }
    write_test_wav_mono(&wav_path, 22050, &samples);

    let pcm_path = dir.join("decoded.pcm");
    let dur = decode_audio_to_pcm_file(&wav_path, &pcm_path).unwrap();
    assert!((dur - 0.25).abs() < 0.05);
    let pcm_bytes = std::fs::read(&pcm_path).unwrap();
    let expected_stereo_bytes = 44100 / 4 * 4;
    assert!(pcm_bytes.len().abs_diff(expected_stereo_bytes) <= 64);

    let mut tm = TextureManager::new();
    let key = wav_path.to_string_lossy().to_string();
    let tid = tm.load_audio_from_file(&key, &wav_path).unwrap();
    assert_eq!(tid, tm.get_white_texture());
    assert!(tm.is_audio_texture(&key));
    assert!(!tm.export_cpu_samples().contains_key(&key));
    let info = tm.get_texture_info(&key).unwrap();
    assert!(!info.has_alpha);

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut ready_pcm = None;
    while Instant::now() < deadline {
        if let Some(p) = tm.get_audio_pcm_path(&key) {
            ready_pcm = Some(p);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let ready_pcm = ready_pcm.expect("Background symphonia decode must finish quickly");

    // Проверяем проброс звука чистой аудио-текстуры через 4D-портал и потоковое микширование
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
    let mut speaker = Entity::new(Vec3::new(0.0, 1.0, -4.0), Vec3::new(1.0, 1.0, 1.0));
    speaker.subspace = 1;
    speaker.faces_textures[4] = Some(key.clone());
    speaker.video_volume = 0.9;
    scene.add_entity(speaker, false);

    let gains = compute_portal_aware_media_audio_gains(
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::X,
        0,
        &scene.entities,
        |k| tm.is_video_texture(k) || tm.is_audio_texture(k),
    );
    let &(lg, rg) = gains
        .get(&key)
        .expect("Portal must propagate pure audio texture sound");
    assert!(lg > 0.05 && rg > 0.05);

    let mut mixer = AudioMixer::new();
    mixer.sync_spatial_video_cmds(vec![SpatialVideoCmd {
        key: key.clone(),
        pcm_path: ready_pcm,
        left_gain: lg,
        right_gain: rg,
        sync_time_sec: Some(0.05),
    }]);
    let mut stereo_buf = vec![0i16; 256 * 2];
    mixer.mix_into_i16_stereo(&mut stereo_buf);
    assert!(stereo_buf.iter().any(|&s| s != 0));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_audio_texture_chunk_door_lightmap_and_ant_roundtrip() {
    let dir = std::env::temp_dir().join(format!("anterio_stage21_ant_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let wav_path = dir.join("bgm.wav");
    write_test_wav_mono(&wav_path, 44100, &[1000, -1000, 2000, -2000, 1500, -1500]);
    let wav_key = wav_path.to_string_lossy().to_string();

    let mut tm = TextureManager::new();
    tm.load_audio_from_file(&wav_key, &wav_path).unwrap();
    let white_id = tm.get_white_texture();

    let mut block = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 0.5));
    block.faces_colors[4] = [0.2, 0.5, 0.9, 1.0, 0.0, 0.4];
    block.faces_textures[4] = Some(wav_key.clone());

    let mut poly_ent = Entity::new(Vec3::new(4.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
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
            color: [0.9, 0.3, 0.2, 1.0, 0.0, 0.2],
            texture: Some(wav_key.clone()),
            uv_data: UvData::default(),
            tiling: false,
            reflectivity: 0.0,
            uv_origin: [0.0; 3],
            uv_u: [1.0, 0.0, 0.0],
            uv_v: [0.0, 1.0, 0.0],
        }],
    });

    let mut door = Entity::new(Vec3::new(-3.0, 1.0, 0.0), Vec3::new(1.0, 2.0, 0.1));
    door.is_door = true;
    door.door_type = DoorType::Swing;
    door.hinge_edge = 4;
    door.faces_textures[4] = Some(wav_key.clone());

    let meta = PlaneIndex::build_entity_meta(&block, &Default::default(), &tm);
    assert!(meta.faces[4].is_opaque);
    assert!(!meta.faces[4].has_texture);

    let lm = LightmapLayout::empty();
    let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &[block.clone(), poly_ent.clone()],
        &[block.clone(), poly_ent.clone()],
        &mut tm,
        &lm,
    );
    assert!(batches.contains_key(&(white_id, 0, false)));
    assert!(!batches.keys().any(|&(_, mode, is_trans)| mode != 0 || is_trans));

    let mut scene = Scene::new();
    scene.add_entity(block, false);
    scene.add_entity(poly_ent, false);
    let door_uid = door.uid.clone();
    scene.add_entity(door, false);

    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut scene, &door_uid, 0.8);
    dm.update(&mut scene, 0.05);
    let door_batches = dm.generate_animating_door_vertices_with_bounds(&scene, &mut tm);
    assert!(door_batches
        .keys()
        .all(|&(_, (tid, mode, is_trans))| tid == white_id && mode == 0 && !is_trans));

    // LightmapBaker не должен считать аудио-текстуру картинкой
    let baked = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &tm.export_cpu_samples(),
        &BakeSettings {
            lightmap_quality: 25.0,
            gi_intensity: 20.0,
            stained_glass_quality: 0.0,
        },
    );
    assert!(baked.layers > 0);

    // Проверка сохранения в .ant, обычной загрузки и headless-загрузки
    let ant_path = dir.join("audio_world.ant");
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
        Vec::new(),
        &tm,
        None,
        None,
    );
    snap.write_atomic().unwrap();

    let mut loaded_scene = Scene::new();
    let mut loaded_tm = TextureManager::new();
    let mut loaded_cam = CameraManager::new();
    ProjectFile::load_project(&ant_str, &mut loaded_scene, &mut loaded_tm, &mut loaded_cam).unwrap();
    let loaded_key = loaded_scene.entities[0].faces_textures[4].as_ref().unwrap();
    assert!(loaded_tm.is_audio_texture(loaded_key));
    assert!(loaded_tm.get_audio_file_path(loaded_key).is_some());

    let mut hl_scene = Scene::new();
    let mut hl_cam = CameraManager::new();
    let (_hl_data, _hl_texs, hl_media) =
        ProjectFile::load_project_headless_raw(&ant_str, &mut hl_scene, &mut hl_cam).unwrap();
    let hl_key = hl_scene.entities[0].faces_textures[4].as_ref().unwrap();
    assert!(hl_key.starts_with("net_tex://"));
    assert!(hl_media.contains_key(hl_key));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_network_race_condition_late_upload_and_pending_subscriber() {
    let (mut host, addr) = start_test_host(Vec::new(), HashMap::new(), HashMap::new());
    let (mut cli_a, _) = connect_test_client(addr, "AuthorA");
    let (mut cli_b, _) = connect_test_client(addr, "ViewerB");

    // Файл 350 КБ (> MEDIA_STREAM_THRESHOLD_BYTES)
    let payload: Vec<u8> = (0..(350 * 1024))
        .map(|i| ((i * 73 + 11) & 0xFF) as u8)
        .collect();
    let dir = std::env::temp_dir().join(format!("anterio_stage21_race_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let tmp_img = dir.join("big_pic.png");
    std::fs::write(&tmp_img, &payload).unwrap();
    let tex_key = hash_file_net_tex_key(&tmp_img).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    // 1. Клиент A ставит блок с ещё НЕ догруженной текстурой и начинает UploadMediaStart (без Finish)
    cli_a.send_reliable(&ClientMsg::UploadMediaStart {
        tex_key: tex_key.clone(),
        total_bytes: payload.len() as u64,
        is_video: false,
    });
    cli_a.send_reliable(&ClientMsg::ToolCommand(SceneToolCommand::CreateBox {
        subspace: 0,
        pos: [0.0, 1.0, 0.0],
        scale: [2.0, 2.0, 2.0],
        rot: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 6],
        texture: Some(tex_key.clone()),
        is_tiling: false,
        density: 1.0,
        reflectivity: 0.0,
    }));

    // 2. Клиент B получает SceneDelta ДО UploadMediaFinish и запрашивает RequestTexture
    let mut b_saw_delta = false;
    let t0 = Instant::now();
    while !b_saw_delta && t0.elapsed() < Duration::from_secs(3) {
        for ev in cli_b.poll_events() {
            if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { added, .. }) = ev {
                if !added.is_empty() {
                    b_saw_delta = true;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(b_saw_delta);
    cli_b.send_reliable(&ClientMsg::RequestTexture {
        tex_key: tex_key.clone(),
    });
    // Дадим серверу обработать RequestTexture ДО отправки чанков от A
    std::thread::sleep(Duration::from_millis(40));

    // 3. Теперь клиент A досылает чанки и UploadMediaFinish
    let mut off = 0usize;
    while off < payload.len() {
        let end = (off + MEDIA_CHUNK_BYTES).min(payload.len());
        cli_a.send_reliable(&ClientMsg::UploadMediaChunk {
            tex_key: tex_key.clone(),
            offset: off as u64,
            chunk: payload[off..end].to_vec(),
        });
        off = end;
    }
    cli_a.send_reliable(&ClientMsg::UploadMediaFinish {
        tex_key: tex_key.clone(),
    });

    // 4. Клиент B должен АВТОМАТИЧЕСКИ получить весь файл без повторного RequestTexture!
    let mut got_bytes = Vec::new();
    let mut finished = false;
    let dl_deadline = Instant::now() + Duration::from_secs(6);
    while !finished && Instant::now() < dl_deadline {
        let _ = cli_a.poll_events();
        for ev in cli_b.poll_events() {
            if let NetClientEvent::ServerMessage(msg) = ev {
                match msg {
                    ServerMsg::MediaStreamStart {
                        tex_key: k, ..
                    } if k == tex_key => {
                        cli_b.send_reliable(&ClientMsg::MediaChunkAck {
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
                        cli_b.send_reliable(&ClientMsg::MediaChunkAck {
                            tex_key: tex_key.clone(),
                            received_bytes: got_bytes.len() as u64,
                        });
                    }
                    ServerMsg::MediaStreamFinish { tex_key: k } if k == tex_key => {
                        finished = true;
                    }
                    _ => {}
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(finished, "Client B must automatically receive late-uploaded media");
    assert_eq!(got_bytes, payload);

    cli_b.shutdown();
    cli_a.shutdown();
    host.shutdown();
}

#[test]
fn test_network_host_large_image_direct_and_headless_ant_video_audio() {
    let dir = std::env::temp_dir().join(format!("anterio_stage21_host_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Подготовим .ant с видео, аудио и текстурой на полиэдре, загрузим через load_project_headless_raw
    let vid_path = dir.join("clip.mp4");
    let aud_path = dir.join("track.wav");
    let vid_bytes = b"TEST_VIDEO_BYTES_0123456789ABCDEF".to_vec();
    std::fs::write(&vid_path, &vid_bytes).unwrap();
    write_test_wav_mono(&aud_path, 44100, &[500, -500, 1200, -1200]);
    let aud_bytes = std::fs::read(&aud_path).unwrap();

    let mut png_bytes = Vec::new();
    {
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 90, 240, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
    }
    let png_path = dir.join("poly.png");
    std::fs::write(&png_path, &png_bytes).unwrap();

    let mut tm = TextureManager::new();
    let v_key = vid_path.to_string_lossy().to_string();
    let a_key = aud_path.to_string_lossy().to_string();
    let p_key = png_path.to_string_lossy().to_string();
    tm.register_video_file(&v_key, vid_path.clone());
    tm.load_audio_from_file(&a_key, &aud_path).unwrap();
    tm.load_from_file(&p_key).unwrap();

    let mut e_vid = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(3.0, 2.0, 0.2));
    e_vid.faces_textures[4] = Some(v_key);
    let mut e_aud = Entity::new(Vec3::new(3.0, 1.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
    e_aud.faces_textures[0] = Some(a_key);
    let mut e_poly = Entity::new(Vec3::new(-3.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    e_poly.poly = Some(PolyhedronData {
        verts: vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        faces: vec![PolyFace {
            indices: vec![0, 1, 2],
            normal: [0.0, 0.0, -1.0],
            color: [1.0; 6],
            texture: Some(p_key),
            uv_data: UvData::default(),
            tiling: false,
            reflectivity: 0.0,
            uv_origin: [0.0; 3],
            uv_u: [1.0, 0.0, 0.0],
            uv_v: [0.0, 1.0, 0.0],
        }],
    });

    let ant_path = dir.join("world_media.ant");
    let ant_str = ant_path.to_string_lossy().to_string();
    ProjectSaveSnapshot::from_scene(
        &ant_str,
        &[e_vid, e_aud, e_poly],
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
        Vec::new(),
        &tm,
        None,
        None,
    )
    .write_atomic()
    .unwrap();

    let mut hl_scene = Scene::new();
    let mut hl_cam = CameraManager::new();
    let (_hl_data, hl_texs, hl_media) =
        ProjectFile::load_project_headless_raw(&ant_str, &mut hl_scene, &mut hl_cam).unwrap();
    let net_vid_key = hl_scene.entities[0].faces_textures[4].clone().unwrap();
    let net_aud_key = hl_scene.entities[1].faces_textures[0].clone().unwrap();

    let (host, addr) = start_test_host(hl_scene.entities, hl_texs, hl_media);
    let (mut cli, initial_clock_sync) = connect_test_client(addr, "MediaClient");

    // Проверяем получение MediaClockSync при входе и возможность скачать и видео, и аудио из мира
    let mut saw_clock_sync = initial_clock_sync;
    cli.send_reliable(&ClientMsg::RequestTexture {
        tex_key: net_vid_key.clone(),
    });
    cli.send_reliable(&ClientMsg::RequestTexture {
        tex_key: net_aud_key.clone(),
    });

    // Хост напрямую регистрирует большую картинку (320 КБ) без чанк-очереди
    let host_img_bytes = vec![0x7Cu8; 320 * 1024];
    let host_img_key = "net_tex://host_direct_320kb.png".to_string();
    host.register_host_media_bytes(host_img_key.clone(), host_img_bytes.clone());
    std::thread::sleep(Duration::from_millis(30));
    cli.send_reliable(&ClientMsg::RequestTexture {
        tex_key: host_img_key.clone(),
    });

    let mut buffers: HashMap<String, Vec<u8>> = HashMap::new();
    let mut finished_keys: Vec<String> = Vec::new();
    let dl_deadline = Instant::now() + Duration::from_secs(6);
    while finished_keys.len() < 3 && Instant::now() < dl_deadline {
        for ev in cli.poll_events() {
            if let NetClientEvent::ServerMessage(msg) = ev {
                match msg {
                    ServerMsg::MediaClockSync { .. } => {
                        saw_clock_sync = true;
                    }
                    ServerMsg::MediaStreamStart { tex_key, .. } => {
                        buffers.insert(tex_key.clone(), Vec::new());
                        cli.send_reliable(&ClientMsg::MediaChunkAck {
                            tex_key,
                            received_bytes: 0,
                        });
                    }
                    ServerMsg::MediaStreamChunk {
                        tex_key,
                        offset,
                        chunk,
                    } => {
                        let buf = buffers.entry(tex_key.clone()).or_default();
                        if offset as usize == buf.len() {
                            buf.extend_from_slice(&chunk);
                        }
                        let len = buf.len() as u64;
                        cli.send_reliable(&ClientMsg::MediaChunkAck {
                            tex_key,
                            received_bytes: len,
                        });
                    }
                    ServerMsg::MediaStreamFinish { tex_key } => {
                        if !finished_keys.contains(&tex_key) {
                            finished_keys.push(tex_key);
                        }
                    }
                    _ => {}
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(saw_clock_sync, "Client must receive MediaClockSync from server");
    assert_eq!(buffers.get(&net_vid_key).unwrap(), &vid_bytes);
    assert_eq!(buffers.get(&net_aud_key).unwrap(), &aud_bytes);
    assert_eq!(buffers.get(&host_img_key).unwrap(), &host_img_bytes);

    cli.shutdown();
    drop(host);
    let _ = std::fs::remove_dir_all(&dir);
}