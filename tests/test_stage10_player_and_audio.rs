use anterio::audio::{synthesize_sound, AudioMixer, SoundEvent, AUDIO_SAMPLE_RATE};
use anterio::camera::FpsCamera;
use anterio::physics::PlayerPhysics;
use anterio::render::{
    measure_text, rasterize_text_badge_rgba, PlayerAnimState, PlayerAppearance,
    PlayerModelBuilder, PlayerProfile, PlayerRenderState,
};
use anterio::scene::{Entity, Scene};
use glam::Vec3;

#[test]
fn test_player_model_proportions_and_bounds_standing_and_crouching() {
    let mut anim = PlayerAnimState::new();
    anim.reset(Vec3::new(0.0, 1.8, 0.0), -90.0);

    // 1. Стоящий игрок (ноги на y = 0.0, глаза на y = 1.80)
    let state_stand = PlayerRenderState {
        eye_pos: Vec3::new(0.0, 1.8, 0.0),
        feet_y: 0.0,
        yaw: -90.0,
        pitch: 0.0,
        appearance: PlayerAppearance::default(),
    };
    let verts_stand = PlayerModelBuilder::build_vertices(&state_stand, &anim);
    assert!(verts_stand.len() > 200);
    assert_eq!(verts_stand.len() % 3, 0);

    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut max_horiz_r = 0.0f32;
    for v in &verts_stand {
        let n = Vec3::from_array(v.normal);
        assert!(
            (n.length() - 1.0).abs() < 1e-3,
            "Non-unit normal in player mesh: {:?}",
            n
        );
        min_y = min_y.min(v.pos[1]);
        max_y = max_y.max(v.pos[1]);
        let r = (v.pos[0] * v.pos[0] + v.pos[2] * v.pos[2]).sqrt();
        max_horiz_r = max_horiz_r.max(r);
    }

    assert!(
        min_y >= -0.015 && min_y <= 0.025,
        "Standing feet must rest on floor y=0.0, got min_y={}",
        min_y
    );
    assert!(
        max_y <= state_stand.eye_pos.y + 0.01 && max_y >= state_stand.eye_pos.y - 0.05,
        "Standing crown must stay inside collider [..1.80], got max_y={}",
        max_y
    );
    assert!(
        max_horiz_r <= 0.31,
        "Standing silhouette exceeds player collision radius (0.30): r={}",
        max_horiz_r
    );

    // 2. Присевший игрок (ноги на y = 0.0, глаза на y = 1.20)
    let mut anim_crouch = anim.clone();
    anim_crouch.crouch_blend = 1.0;
    let state_crouch = PlayerRenderState {
        eye_pos: Vec3::new(0.0, 1.2, 0.0),
        feet_y: 0.0,
        yaw: -90.0,
        pitch: -15.0,
        appearance: PlayerAppearance::default(),
    };
    let verts_crouch = PlayerModelBuilder::build_vertices(&state_crouch, &anim_crouch);
    assert_eq!(verts_crouch.len() % 3, 0);

    let mut c_min_y = f32::INFINITY;
    let mut c_max_y = f32::NEG_INFINITY;
    for v in &verts_crouch {
        c_min_y = c_min_y.min(v.pos[1]);
        c_max_y = c_max_y.max(v.pos[1]);
    }
    assert!(
        c_min_y >= -0.02 && c_min_y <= 0.03,
        "Crouching feet sank into floor or floated! min_y={}",
        c_min_y
    );
    assert!(
        c_max_y <= state_crouch.eye_pos.y + 0.01,
        "Crouching head pokes above crouch ceiling! max_y={}",
        c_max_y
    );

    // 3. При экстремальном взгляде вверх/вниз (pitch = -60) макушка также остаётся внутри коллизии
    let steep_state = PlayerRenderState {
        pitch: -60.0,
        ..state_crouch
    };
    let verts_steep = PlayerModelBuilder::build_vertices(&steep_state, &anim_crouch);
    let steep_max_y = verts_steep.iter().map(|v| v.pos[1]).fold(f32::NEG_INFINITY, f32::max);
    assert!(
        steep_max_y <= steep_state.eye_pos.y + 0.01,
        "Steep-pitch head pokes above crouch ceiling! max_y={}",
        steep_max_y
    );
}

#[test]
fn test_player_model_custom_appearance_and_anim_states() {
    let custom = PlayerAppearance {
        primary_color: [0.22, 0.25, 0.30, 1.0],
        secondary_color: [0.10, 0.12, 0.14, 1.0],
        accent_color: [1.0, 0.28, 0.12, 1.0],
        visor_color: [0.05, 0.05, 0.08, 1.0],
        accent_emission: 0.88,
        ..PlayerAppearance::default()
    };

    let mut anim = PlayerAnimState::new();
    anim.reset(Vec3::new(0.0, 1.8, 0.0), -90.0);

    // Имитация движения вперёд и поворота головы
    for _ in 0..20 {
        let next_pos = anim.prev_pos + Vec3::new(0.0, 0.0, -0.15);
        anim.update(next_pos, -45.0, true, false, false, 0.0, true, 0.03);
    }
    assert!(anim.move_blend > 0.3);
    assert!(anim.lantern_blend > 0.5);
    assert!((anim.body_yaw - -45.0).abs() < 36.0);

    let state = PlayerRenderState {
        eye_pos: anim.prev_pos,
        feet_y: anim.prev_pos.y - 1.8,
        yaw: -45.0,
        pitch: 10.0,
        appearance: custom.clone(),
    };
    let verts = PlayerModelBuilder::build_vertices(&state, &anim);

    let has_custom_primary = verts.iter().any(|v| (v.color[0] - 0.22).abs() < 1e-3);
    let has_custom_accent = verts
        .iter()
        .any(|v| (v.color[0] - 1.0).abs() < 1e-3 && (v.color[1] - 0.28).abs() < 1e-3 && v.emission >= 0.85);
    let has_lantern_emitter = verts
        .iter()
        .any(|v| v.color[0] > 0.95 && v.color[1] > 0.90 && v.color[2] > 0.70 && v.emission > 0.5);

    assert!(has_custom_primary, "Custom primary color missing from player vertices");
    assert!(has_custom_accent, "Custom emissive accent color missing from player vertices");
    assert!(has_lantern_emitter, "Active lantern hand emitter missing from player vertices");

    // Режим полёта и плавания не должны ломать геометрию
    anim.update(anim.prev_pos, -45.0, false, true, false, 0.0, false, 0.2);
    assert!(!PlayerModelBuilder::build_vertices(&state, &anim).is_empty());

    anim.update(anim.prev_pos, -45.0, false, false, true, 0.0, false, 0.2);
    assert!(!PlayerModelBuilder::build_vertices(&state, &anim).is_empty());
}

#[test]
fn test_player_physics_swimming_flag() {
    let mut scene = Scene::new();
    let mut water = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(6.0, 2.0, 6.0));
    water.density = 0.72;
    scene.add_entity(water, false);

    let mut physics = PlayerPhysics::new();
    let mut cam = FpsCamera::new(Vec3::new(0.0, 1.5, 0.0));
    let _ = physics.update_with_portals(&mut cam, &mut scene, false, false, false, false, false, false, false, 0.03);
    assert!(physics.is_swimming, "Physics should report is_swimming=true inside water");

    cam.pos = Vec3::new(20.0, 1.8, 20.0);
    let _ = physics.update_with_portals(&mut cam, &mut scene, false, false, false, false, false, false, false, 0.03);
    assert!(!physics.is_swimming, "Physics should report is_swimming=false on dry land");
}

#[test]
fn test_player_crouch_and_stand_feet_stay_planted_on_ground() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();
    let mut cam = FpsCamera::new(Vec3::new(0.0, 1.8, 0.0));
    let mut anim = PlayerAnimState::new();
    anim.reset(cam.pos, cam.yaw);

    // Стабилизируем контакт с землёй
    let _ = physics.update_with_portals(&mut cam, &mut scene, false, false, false, false, false, false, false, 0.016);
    assert!(physics.is_grounded);

    // Фаза 1: садимся (удерживаем Shift) — ступни не должны ни отрываться (is_grounded=true), ни проваливаться (< 0)
    for step in 0..30 {
        let _ = physics.update_with_portals(&mut cam, &mut scene, false, false, false, false, false, true, false, 0.016);
        cam.visual_y += physics.height_delta_y;
        cam.update_smooth_y(0.016, 14.0);
        assert!(physics.is_grounded, "Lost ground contact during crouch at step {}", step);

        let feet_y = cam.pos.y - physics.player_height;
        assert!(feet_y.abs() < 0.005, "Feet drifted from y=0 during crouch: {}", feet_y);

        let crouch_t = ((physics.stand_height - physics.player_height) / (physics.stand_height - physics.crouch_height)).clamp(0.0, 1.0);
        anim.update(Vec3::new(cam.pos.x, cam.visual_y, cam.pos.z), cam.yaw, physics.is_grounded, false, false, crouch_t, false, 0.016);
        assert!(anim.air_blend < 0.02, "Jump/air pose triggered while crouching on ground! air_blend={}", anim.air_blend);

        let st = PlayerRenderState {
            eye_pos: Vec3::new(cam.pos.x, cam.visual_y, cam.pos.z),
            feet_y,
            yaw: cam.yaw,
            pitch: cam.pitch,
            appearance: PlayerAppearance::default(),
        };
        let verts = PlayerModelBuilder::build_vertices(&st, &anim);
        let min_y = verts.iter().map(|v| v.pos[1]).fold(f32::INFINITY, f32::min);
        assert!(min_y >= -0.015 && min_y <= 0.02, "Feet sank or floated at crouch step {}: min_y={}", step, min_y);
    }

    // Фаза 2: встаём (отпускаем Shift) — ступни также остаются строго на y=0
    for step in 0..30 {
        let _ = physics.update_with_portals(&mut cam, &mut scene, false, false, false, false, false, false, false, 0.016);
        cam.visual_y += physics.height_delta_y;
        cam.update_smooth_y(0.016, 14.0);
        assert!(physics.is_grounded, "Lost ground contact while standing up at step {}", step);

        let feet_y = cam.pos.y - physics.player_height;
        assert!(feet_y.abs() < 0.005, "Feet drifted from y=0 while standing up: {}", feet_y);

        let crouch_t = ((physics.stand_height - physics.player_height) / (physics.stand_height - physics.crouch_height)).clamp(0.0, 1.0);
        anim.update(Vec3::new(cam.pos.x, cam.visual_y, cam.pos.z), cam.yaw, physics.is_grounded, false, false, crouch_t, false, 0.016);

        let st = PlayerRenderState {
            eye_pos: Vec3::new(cam.pos.x, cam.visual_y, cam.pos.z),
            feet_y,
            yaw: cam.yaw,
            pitch: cam.pitch,
            appearance: PlayerAppearance::default(),
        };
        let verts = PlayerModelBuilder::build_vertices(&st, &anim);
        let min_y = verts.iter().map(|v| v.pos[1]).fold(f32::INFINITY, f32::min);
        assert!(min_y >= -0.015 && min_y <= 0.02, "Feet sank under floor while standing up at step {}: min_y={}", step, min_y);
    }
}

#[test]
fn test_player_backward_and_strafe_walk_animation() {
    let mut anim = PlayerAnimState::new();
    let start_pos = Vec3::new(0.0, 1.8, 0.0);
    // Смотрим на север (-Z, yaw = -90)
    anim.reset(start_pos, -90.0);
    anim.walk_phase = 2.0;

    // 1. Шаг назад (+Z) должен отматывать walk_phase в обратную сторону и задавать walk_dir < 0
    for _ in 0..5 {
        let next_pos = anim.prev_pos + Vec3::new(0.0, 0.0, 0.12);
        anim.update(next_pos, -90.0, true, false, false, 0.0, false, 0.03);
    }
    assert!(
        anim.walk_phase < 2.0,
        "Walking backward must reverse walk_phase! got phase={}",
        anim.walk_phase
    );
    assert!(anim.walk_dir < 0.0, "Walking backward must set negative walk_dir");

    // 2. Шаг вперёд (-Z) должен снова увеличивать walk_phase
    let phase_before_fwd = anim.walk_phase;
    for _ in 0..5 {
        let next_pos = anim.prev_pos + Vec3::new(0.0, 0.0, -0.12);
        anim.update(next_pos, -90.0, true, false, false, 0.0, false, 0.03);
    }
    assert!(
        anim.walk_phase > phase_before_fwd,
        "Walking forward must advance walk_phase! before={}, after={}",
        phase_before_fwd,
        anim.walk_phase
    );
    assert!(anim.walk_dir > 0.0);

    // 3. Стрейф вправо (+X) обновляет strafe_blend в плюс
    for _ in 0..8 {
        let next_pos = anim.prev_pos + Vec3::new(0.12, 0.0, 0.0);
        anim.update(next_pos, -90.0, true, false, false, 0.0, false, 0.03);
    }
    assert!(anim.strafe_blend > 0.3, "Strafing right must raise strafe_blend");
}

fn estimate_zero_crossing_freq(samples: &[f32]) -> f32 {
    if samples.len() < 4 {
        return 0.0;
    }
    let mut crossings = 0usize;
    for i in 1..samples.len() {
        if (samples[i - 1] < 0.0 && samples[i] >= 0.0) || (samples[i - 1] >= 0.0 && samples[i] < 0.0) {
            crossings += 1;
        }
    }
    let dur = samples.len() as f32 / AUDIO_SAMPLE_RATE as f32;
    (crossings as f32 * 0.5) / dur.max(1e-5)
}

#[test]
fn test_procedural_audio_synthesis_loudness_variation_and_contours() {
    let events = [
        SoundEvent::UiClick,
        SoundEvent::Create,
        SoundEvent::CutSlice,
        SoundEvent::Delete,
        SoundEvent::Success,
        SoundEvent::ErrorCancel,
        SoundEvent::DoorSwing,
        SoundEvent::DoorSlide,
        SoundEvent::Undo,
        SoundEvent::Redo,
    ];

    let mut min_rms = f32::INFINITY;
    let mut max_rms = 0.0f32;

    for &ev in &events {
        let s1 = synthesize_sound(ev, 1001);
        let s2 = synthesize_sound(ev, 9009);
        assert!(s1.len() >= 1000, "Sound {:?} is too short", ev);
        assert!(
            s1.iter().all(|x| x.is_finite() && x.abs() <= 1.0),
            "Invalid sample range in {:?}",
            ev
        );
        assert!(
            s1[0].abs() < 0.02 && s1[s1.len() - 1].abs() < 0.02,
            "Sound {:?} edges are not smoothly faded (click risk)",
            ev
        );

        // Проверка вариативности между разными запусками
        let max_diff = s1
            .iter()
            .zip(s2.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_diff > 0.005, "Sound {:?} lacks organic micro-variation", ev);

        let sum_sq: f32 = s1.iter().filter(|x| x.abs() > 0.002).map(|x| x * x).sum();
        let cnt = s1.iter().filter(|x| x.abs() > 0.002).count().max(1);
        let rms = (sum_sq / cnt as f32).sqrt();
        min_rms = min_rms.min(rms);
        max_rms = max_rms.max(rms);
    }

    assert!(
        max_rms / min_rms.max(1e-5) < 1.5,
        "Loudness mismatch across synthesized sounds: min_rms={}, max_rms={}",
        min_rms,
        max_rms
    );

    // Проверка правил саунд-дизайна: Create / Success / Redo — вверх; Delete / ErrorCancel / Undo — вниз
    for up_ev in [SoundEvent::Create, SoundEvent::Success, SoundEvent::Redo] {
        let s = synthesize_sound(up_ev, 42);
        let mid = s.len() / 2;
        let f_start = estimate_zero_crossing_freq(&s[..mid]);
        let f_end = estimate_zero_crossing_freq(&s[mid..]);
        assert!(
            f_end > f_start,
            "{:?} should move upward in pitch (start={}Hz, end={}Hz)",
            up_ev,
            f_start,
            f_end
        );
    }

    for down_ev in [SoundEvent::Delete, SoundEvent::ErrorCancel, SoundEvent::Undo] {
        let s = synthesize_sound(down_ev, 42);
        let mid = s.len() / 2;
        let f_start = estimate_zero_crossing_freq(&s[..mid]);
        let f_end = estimate_zero_crossing_freq(&s[mid..]);
        assert!(
            f_end < f_start,
            "{:?} should move downward in pitch (start={}Hz, end={}Hz)",
            down_ev,
            f_start,
            f_end
        );
    }

    // Проверка микшера и soft-лимитера при наложении множества голосов
    let mut mixer = AudioMixer::new();
    for _ in 0..8 {
        mixer.trigger_with_gain(SoundEvent::Success, 1.0);
    }
    let mut stereo_pcm = [0i16; 1024];
    mixer.mix_into_i16_stereo(&mut stereo_pcm);
    assert!(stereo_pcm.iter().any(|&v| v != 0));
    assert!(stereo_pcm.chunks_exact(2).all(|pair| pair[0] == pair[1]));
}

#[test]
fn test_player_profile_persistence_and_multilingual_nameplate() {
    let profile = PlayerProfile {
        nickname: "Игрок_玩家42".to_string(),
        password: "secret_пароль_123".to_string(),
        appearance: PlayerAppearance {
            primary_color: [0.3, 0.4, 0.5, 1.0],
            secondary_color: [0.1, 0.12, 0.15, 1.0],
            accent_color: [0.95, 0.35, 0.15, 1.0],
            visor_color: [0.05, 0.08, 0.12, 1.0],
            accent_emission: 1.1,
            ..PlayerAppearance::default()
        },
    };

    let tmp_path = std::env::temp_dir().join("test_stage10_player_profile.json");
    let path_str = tmp_path.to_string_lossy().to_string();
    profile.save_to_file(&path_str).expect("Failed to save PlayerProfile");

    let loaded = PlayerProfile::load_from_file(&path_str);
    assert_eq!(loaded, profile);
    let _ = std::fs::remove_file(tmp_path);

    // Проверка растеризации мультиязычного текста (латиница + кириллица + CJK)
    let (mw, mh) = measure_text(&loaded.nickname, 24.0);
    assert!(mw > 30.0 && mh > 10.0);

    let (bw, bh, rgba) = rasterize_text_badge_rgba(
        &loaded.nickname,
        28.0,
        [20, 24, 32, 245],
        [240, 90, 40, 255],
        [250, 252, 255, 255],
    );
    assert!(bw >= 64 && bh >= 24);
    assert_eq!(rgba.len(), (bw * bh * 4) as usize);
    let bright_text_pixels = rgba
        .chunks_exact(4)
        .filter(|px| px[0] > 200 && px[1] > 200 && px[2] > 200)
        .count();
    assert!(bright_text_pixels > 20, "Nameplate badge text was not rasterized");

    // Проверка 3D-плашек ника на груди и спине
    let mut anim = PlayerAnimState::new();
    anim.reset(Vec3::new(0.0, 1.8, 0.0), -90.0);
    let st = PlayerRenderState {
        eye_pos: Vec3::new(0.0, 1.8, 0.0),
        feet_y: 0.0,
        yaw: -90.0,
        pitch: 0.0,
        appearance: loaded.appearance.clone(),
    };
    let np_verts = PlayerModelBuilder::build_nameplate_vertices_sized(&st, &anim, bw, bh);
    assert_eq!(np_verts.len(), 12);

    // Грудная плашка смотрит на -Z (body_fwd при yaw = -90), левый край u=0.004 правее по +X чем правый u=0.996
    let chest_bl = np_verts[0];
    let chest_br = np_verts[1];
    assert!(chest_bl.normal[2] < -0.9);
    assert!(chest_bl.pos[0] > chest_br.pos[0], "Chest nameplate text must read left-to-right from front observer!");

    // Спинная плашка смотрит на +Z (-body_fwd), левый край u=0.004 левее по -X чем правый u=0.996
    let back_bl = np_verts[6];
    let back_br = np_verts[7];
    assert!(back_bl.normal[2] > 0.9);
    assert!(back_bl.pos[0] < back_br.pos[0], "Back nameplate text must read left-to-right from rear observer!");

    // Проверка сохранения фиксированного шрифта для 1..10 символов и роста рамки до 4 строчек
    let (sw1, sh1, _) = rasterize_text_badge_rgba("Player", 30.0, [20, 24, 32, 245], [40, 180, 255, 255], [250, 252, 255, 255]);
    let (sw10, sh10, _) = rasterize_text_badge_rgba("Player_123", 30.0, [20, 24, 32, 245], [40, 180, 255, 255], [250, 252, 255, 255]);
    assert_eq!(sh1, sh10, "10-char English nick should stay 1 line with identical font height!");
    let np1 = PlayerModelBuilder::build_nameplate_vertices_sized(&st, &anim, sw1, sh1);
    let np10 = PlayerModelBuilder::build_nameplate_vertices_sized(&st, &anim, sw10, sh10);
    let h1 = (Vec3::from_array(np1[2].pos) - Vec3::from_array(np1[1].pos)).length();
    let h10 = (Vec3::from_array(np10[2].pos) - Vec3::from_array(np10[1].pos)).length();
    assert!((h1 - h10).abs() < 1e-4, "Font physical height changed between 6 and 10 chars!");

    // Длинные ники до 4 строчек переносятся без сжатия шрифта и умещаются на груди/спине
    for long_nick in [
        "Космический Герой 20",
        "WWWWWWWWWWWWWWWWWWWW",
        "😀玩家_SuperNickname20",
        "LineOneWord LineTwoWord LineThreeWord LineFourWord",
    ] {
        let (lw, lh, lrgba) = rasterize_text_badge_rgba(
            long_nick,
            30.0,
            [20, 24, 32, 245],
            [40, 180, 255, 255],
            [250, 252, 255, 255],
        );
        assert!(lw <= 320 && lh > bh, "Long nick '{}' should wrap to multi-line badge ({}x{})", long_nick, lw, lh);
        let lit_px = lrgba.chunks_exact(4).filter(|px| px[0] > 200 && px[1] > 200).count();
        assert!(lit_px > 40, "Wrapped badge for '{}' has too few text pixels", long_nick);

        let asp = lw as f32 / lh as f32;
        let np = PlayerModelBuilder::build_nameplate_vertices_sized(&st, &anim, lw, lh);
        let chest_w = (Vec3::from_array(np[1].pos) - Vec3::from_array(np[0].pos)).length();
        let chest_h = (Vec3::from_array(np[2].pos) - Vec3::from_array(np[1].pos)).length();
        assert!(chest_w <= 0.27 && chest_h <= 0.17, "Nameplate exceeded 4-line torso dimensions: {}x{}", chest_w, chest_h);
        assert!((chest_w / chest_h - asp).abs() < 0.05, "Nameplate distorted aspect ratio!");
    }
}

#[test]
fn test_furry_model_proportions_patterns_morphing_and_compat() {
    use anterio::render::{FurPattern, PlayerModelType};

    // 1. Обратная совместимость старого JSON без новых полей фурри
    let legacy_json = r#"{
        "nickname": "OldRobot",
        "password": "123",
        "appearance": {
            "primary_color": [0.8, 0.8, 0.8, 1.0],
            "secondary_color": [0.1, 0.1, 0.1, 1.0],
            "accent_color": [0.2, 0.8, 1.0, 1.0],
            "visor_color": [0.05, 0.05, 0.1, 1.0],
            "accent_emission": 0.9
        }
    }"#;
    let parsed_legacy: PlayerProfile = serde_json::from_str(legacy_json).expect("Legacy profile JSON must still load");
    assert_eq!(parsed_legacy.appearance.model_type, PlayerModelType::Robot);

    // 2. Стойка, присед и экстремальный наклон головы для Фурри (с крупными ушами)
    let mut anim = PlayerAnimState::new();
    anim.reset(Vec3::new(0.0, 1.8, 0.0), -90.0);

    let mut fox = PlayerAppearance::default_furry();
    fox.ear_size = 2.1;
    fox.tail_size = 2.1;
    let stand_state = PlayerRenderState {
        eye_pos: Vec3::new(0.0, 1.8, 0.0),
        feet_y: 0.0,
        yaw: -90.0,
        pitch: 0.0,
        appearance: fox.clone(),
    };
    let stand_verts = PlayerModelBuilder::build_vertices(&stand_state, &anim);
    assert!(stand_verts.len() > 400);
    assert_eq!(stand_verts.len() % 3, 0);

    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for v in &stand_verts {
        let n = Vec3::from_array(v.normal);
        assert!((n.length() - 1.0).abs() < 1e-3, "Non-unit normal in furry mesh");
        min_y = min_y.min(v.pos[1]);
        max_y = max_y.max(v.pos[1]);
    }
    assert!(min_y >= -0.015 && min_y <= 0.025, "Furry feet must touch floor y=0, got {}", min_y);
    assert!(
        max_y > stand_state.eye_pos.y + 0.05 && max_y <= stand_state.eye_pos.y + 0.22,
        "Furry eyes should align with eye_pos while forehead/ears stay proportionate: {}",
        max_y
    );

    // Проверяем, что наклон головы в приседе вращается вокруг шейного шарнира и не опускает плечи/грудь
    let mut anim_crouch = anim.clone();
    anim_crouch.crouch_blend = 1.0;
    let crouch_flat = PlayerRenderState {
        eye_pos: Vec3::new(0.0, 1.2, 0.0),
        feet_y: 0.0,
        yaw: -90.0,
        pitch: 0.0,
        appearance: fox.clone(),
    };
    let crouch_tilt = PlayerRenderState {
        pitch: -60.0,
        ..crouch_flat.clone()
    };
    let crouch_verts = PlayerModelBuilder::build_vertices(&crouch_tilt, &anim_crouch);
    let c_min_y = crouch_verts.iter().map(|v| v.pos[1]).fold(f32::INFINITY, f32::min);
    let c_max_y = crouch_verts.iter().map(|v| v.pos[1]).fold(f32::NEG_INFINITY, f32::max);
    assert!(c_min_y >= -0.02 && c_min_y <= 0.03, "Crouching furry feet sank: {}", c_min_y);
    assert!(c_max_y <= crouch_tilt.eye_pos.y + 0.16, "Tilted crouch head drifted too high: {}", c_max_y);

    // 3. Морфинг длины морды (приплюснутая кошачья 0.0 -> длинная волчья 1.5) влияет на Z-вылет головы вперёд (-Z при yaw = -90)
    let mut short_muzzle = fox.clone();
    short_muzzle.muzzle_length = 0.0;
    let mut long_muzzle = fox.clone();
    long_muzzle.muzzle_length = 1.5;
    let short_verts = PlayerModelBuilder::build_vertices(&PlayerRenderState { appearance: short_muzzle, ..stand_state.clone() }, &anim);
    let long_verts = PlayerModelBuilder::build_vertices(&PlayerRenderState { appearance: long_muzzle, ..stand_state.clone() }, &anim);
    let short_head_min_z = short_verts
        .iter()
        .filter(|v| v.pos[1] > 1.55)
        .map(|v| v.pos[2])
        .fold(f32::INFINITY, f32::min);
    let long_head_min_z = long_verts
        .iter()
        .filter(|v| v.pos[1] > 1.55)
        .map(|v| v.pos[2])
        .fold(f32::INFINITY, f32::min);
    assert!(
        long_head_min_z < short_head_min_z - 0.11,
        "Muzzle slider did not extend snout forward: short={}, long={}",
        short_head_min_z,
        long_head_min_z
    );

    // 4. Морфинг размера ушей расширяет размах и высоту ушей (y > 1.82 отсекает щёчки)
    let mut small_ears = fox.clone();
    small_ears.ear_size = 0.4;
    let small_ear_verts = PlayerModelBuilder::build_vertices(&PlayerRenderState { appearance: small_ears, ..stand_state.clone() }, &anim);
    let small_ear_max_x = small_ear_verts
        .iter()
        .filter(|v| v.pos[1] > 1.82)
        .map(|v| v.pos[0].abs())
        .fold(0.0f32, f32::max);
    let large_ear_max_x = stand_verts
        .iter()
        .filter(|v| v.pos[1] > 1.82)
        .map(|v| v.pos[0].abs())
        .fold(0.0f32, f32::max);
    let small_ear_max_y = small_ear_verts
        .iter()
        .filter(|v| v.pos[1] > 1.82)
        .map(|v| v.pos[1])
        .fold(0.0f32, f32::max);
    let large_ear_max_y = stand_verts
        .iter()
        .filter(|v| v.pos[1] > 1.82)
        .map(|v| v.pos[1])
        .fold(0.0f32, f32::max);
    assert!(
        large_ear_max_x > small_ear_max_x + 0.04 && large_ear_max_y > small_ear_max_y + 0.03,
        "Ear slider did not scale ears: small=({}, {}), large=({}, {})",
        small_ear_max_x,
        small_ear_max_y,
        large_ear_max_x,
        large_ear_max_y
    );

    // 5. Морфинг хвоста (короткий рысий -> пышный лисий) влияет на вылет назад (+Z при yaw = -90)
    let mut stub_tail = fox.clone();
    stub_tail.tail_size = 0.25;
    let stub_verts = PlayerModelBuilder::build_vertices(&PlayerRenderState { appearance: stub_tail, ..stand_state.clone() }, &anim);
    let stub_max_z = stub_verts.iter().map(|v| v.pos[2]).fold(f32::NEG_INFINITY, f32::max);
    let full_max_z = stand_verts.iter().map(|v| v.pos[2]).fold(f32::NEG_INFINITY, f32::max);
    assert!(full_max_z > stub_max_z + 0.15, "Tail slider did not scale tail extent: stub={}, full={}", stub_max_z, full_max_z);

    // 6. Все 4 паттерна окрашивания и все 6 видовых пресетов строят корректную геометрию
    for pat in FurPattern::ALL {
        let mut p_app = fox.clone();
        p_app.fur_pattern = pat;
        let v = PlayerModelBuilder::build_vertices(&PlayerRenderState { appearance: p_app, ..stand_state.clone() }, &anim);
        assert!(v.len() > 400 && v.len() % 3 == 0);
    }
    for preset in anterio::ui::FURRY_PRESETS {
        assert_eq!(preset.model_type, PlayerModelType::Furry);
        let v = PlayerModelBuilder::build_vertices(&PlayerRenderState { appearance: preset, ..stand_state.clone() }, &anim);
        assert!(v.len() > 400 && v.len() % 3 == 0);
    }

    let mut furry_profile = PlayerProfile {
        nickname: "FoxTester".to_string(),
        password: "pw".to_string(),
        appearance: fox,
    };
    // 7. Проверка отображения всех ползунков размеров частей тела Фурри строго 0..100% при сохранении реальных границ
    let mut pmenu = anterio::ui::PlayerSettingsMenu::new(1600.0, 900.0, 20.0, &furry_profile);
    for sl in [&pmenu.slider_muzzle, &pmenu.slider_ears, &pmenu.slider_tail] {
        assert_eq!(sl.min_val, 0.0);
        assert_eq!(sl.max_val, 100.0);
        assert!(sl.value >= 0.0 && sl.value <= 100.0);
    }
    let my_m = pmenu.slider_muzzle.y + pmenu.slider_muzzle.h * 0.5;
    let my_e = pmenu.slider_ears.y + pmenu.slider_ears.h * 0.5;
    let my_t = pmenu.slider_tail.y + pmenu.slider_tail.h * 0.5;
    pmenu.handle_mouse_down(pmenu.slider_muzzle.x, my_m, &mut furry_profile);
    assert!((furry_profile.appearance.muzzle_length - 0.0).abs() < 1e-4);
    pmenu.handle_mouse_down(pmenu.slider_ears.x, my_e, &mut furry_profile);
    assert!((furry_profile.appearance.ear_size - 0.4).abs() < 1e-4);
    pmenu.handle_mouse_down(pmenu.slider_tail.x, my_t, &mut furry_profile);
    assert!((furry_profile.appearance.tail_size - 0.25).abs() < 1e-4);
    pmenu.handle_mouse_down(pmenu.slider_muzzle.x + pmenu.slider_muzzle.w, my_m, &mut furry_profile);
    assert!((furry_profile.appearance.muzzle_length - 1.5).abs() < 1e-4);
    pmenu.handle_mouse_down(pmenu.slider_ears.x + pmenu.slider_ears.w, my_e, &mut furry_profile);
    assert!((furry_profile.appearance.ear_size - 2.1).abs() < 1e-4);
    pmenu.handle_mouse_down(pmenu.slider_tail.x + pmenu.slider_tail.w, my_t, &mut furry_profile);
    assert!((furry_profile.appearance.tail_size - 2.1).abs() < 1e-4);

    let tmp_path = std::env::temp_dir().join("test_stage10_furry_profile.json");
    let path_str = tmp_path.to_string_lossy().to_string();
    furry_profile.save_to_file(&path_str).expect("Failed to save furry profile");
    let reloaded = PlayerProfile::load_from_file(&path_str);
    assert_eq!(reloaded, furry_profile);
    let _ = std::fs::remove_file(tmp_path);
}