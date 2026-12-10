use anterio::audio::{AudioMixer, SoundEvent};
use anterio::controls::{ActionCategory, ActionId, BindKey, ControlsConfig, KeyBind};
use anterio::i18n::{tr, Language};
use anterio::ui::{ControlsMenuAction, ControlsSettingsMenu};
use std::collections::HashSet;
use winit::keyboard::KeyCode;

#[test]
fn test_default_controls_have_no_conflicts_and_cover_all_actions() {
    let cfg = ControlsConfig::default();
    assert!((cfg.audio_volume - 100.0).abs() < 1e-4);
    assert!((cfg.world_volume - 100.0).abs() < 1e-4);
    let empty_keys = HashSet::new();
    for &act in ActionId::ALL {
        if act.is_modifier_action() {
            continue;
        }
        if let Some(b) = cfg.get(act) {
            if let BindKey::Key(kc) = b.key {
                let hits = cfg.find_conflicting_active_actions(
                    kc,
                    act.context_mask(),
                    &empty_keys,
                    b.ctrl,
                    b.shift,
                    b.alt,
                );
                assert_eq!(
                    hits,
                    vec![act],
                    "Default action {:?} conflicted in its own context: {:?}",
                    act,
                    hits
                );
            }
        }
    }
    assert_eq!(
        cfg.get(ActionId::ToolDoorCreator),
        Some(KeyBind::solo(KeyCode::KeyT))
    );
    assert_eq!(
        cfg.get(ActionId::ToolPolyhedron),
        Some(KeyBind::solo(KeyCode::Digit8))
    );
    let idx_slice = ActionId::ALL.iter().position(|&a| a == ActionId::ToolSlice).unwrap();
    let idx_poly = ActionId::ALL.iter().position(|&a| a == ActionId::ToolPolyhedron).unwrap();
    let idx_portal = ActionId::ALL.iter().position(|&a| a == ActionId::ToolPortal).unwrap();
    let idx_door = ActionId::ALL.iter().position(|&a| a == ActionId::ToolDoorCreator).unwrap();
    assert_eq!(idx_poly, idx_slice + 1, "ToolPolyhedron (8) must follow ToolSlice (7)");
    assert_eq!(idx_portal, idx_poly + 1, "ToolPortal (9) must follow ToolPolyhedron (8)");
    assert_eq!(idx_door, idx_portal + 1, "ToolDoorCreator (T) must follow ToolPortal (9)");
    assert_eq!(
        cfg.get(ActionId::Eyedropper),
        Some(KeyBind::chord(KeyCode::KeyX, false, false, true))
    );
    for &act in ActionId::ALL {
        let bind = cfg.get(act);
        assert!(bind.is_some(), "Missing default binding for {:?}", act);
        if act.category() == ActionCategory::CreativeTools {
            assert_ne!(
                bind,
                Some(KeyBind::solo(KeyCode::Digit0)),
                "Digit0 must not be assigned to any tool by default ({:?})",
                act
            );
        }
        for lang in [Language::En, Language::Ru] {
            let key = act.i18n_name_key();
            assert_ne!(tr(lang, key), key, "Missing translation for {:?}", act);
        }
    }
}

#[test]
fn test_conflict_detection_same_mode_vs_different_modes() {
    let mut cfg = ControlsConfig::default();

    // 1. try_set_binding РАЗРЕШАЕТ свободное назначение любых клавиш без блокировок!
    assert!(cfg
        .try_set_binding(ActionId::MoveBackward, KeyBind::solo(KeyCode::KeyW))
        .is_ok());
    assert_eq!(
        cfg.get(ActionId::MoveBackward),
        Some(KeyBind::solo(KeyCode::KeyW))
    );

    // 3. Также и для инструментов в творческом режиме (Wall и Box оба на Digit1)
    assert!(cfg
        .try_set_binding(ActionId::ToolBox, KeyBind::solo(KeyCode::Digit1))
        .is_ok());
    assert_eq!(
        cfg.get(ActionId::ToolBox),
        Some(KeyBind::solo(KeyCode::Digit1))
    );

    // 4. Проверяем обнаружение одновременной активности клавиши в рантайме:
    let keys = HashSet::new();
    let ctx_creative = anterio::controls::CTX_CREATIVE_NAV | anterio::controls::CTX_TOOL_SELECT;

    // В творческом режиме нажатие Digit1 находит сразу оба действия (ToolWall и ToolBox)
    let matching = cfg.find_conflicting_active_actions(
        KeyCode::Digit1,
        ctx_creative,
        &keys,
        false,
        false,
        false,
    );
    assert_eq!(matching.len(), 2);
    assert!(matching.contains(&ActionId::ToolWall));
    assert!(matching.contains(&ActionId::ToolBox));

    // А для раздельных режимов (MoveForward на W и CpUvUp на W) в контексте палитры активен только CpUvUp,
    // а в Adventure и Creative:Select активен только MoveForward!
    let matching_cp = cfg.find_conflicting_active_actions(
        KeyCode::KeyW,
        anterio::controls::CTX_COLOR_PICKER,
        &keys,
        false,
        false,
        false,
    );
    assert_eq!(matching_cp, vec![ActionId::CpUvUp]);

    let def_cfg = ControlsConfig::default();
    let matching_adv_w = def_cfg.find_conflicting_active_actions(
        KeyCode::KeyW,
        anterio::controls::CTX_ADVENTURE,
        &keys,
        false,
        false,
        false,
    );
    assert_eq!(matching_adv_w, vec![ActionId::MoveForward]);

    let matching_sel_w = def_cfg.find_conflicting_active_actions(
        KeyCode::KeyW,
        ctx_creative,
        &keys,
        false,
        false,
        false,
    );
    assert_eq!(matching_sel_w, vec![ActionId::MoveForward]);

    let matching_sel_up = def_cfg.find_conflicting_active_actions(
        KeyCode::ArrowUp,
        ctx_creative,
        &keys,
        false,
        false,
        false,
    );
    assert_eq!(matching_sel_up, vec![ActionId::ManipUp]);

    // Если ToolWall переназначена на W, в Creative она конфликтует с MoveForward, а в Adventure — нет!
    let mut mixed_cfg = ControlsConfig::default();
    mixed_cfg
        .try_set_binding(ActionId::ToolWall, KeyBind::solo(KeyCode::KeyW))
        .unwrap();
    let mixed_creative = mixed_cfg.find_conflicting_active_actions(
        KeyCode::KeyW,
        ctx_creative,
        &keys,
        false,
        false,
        false,
    );
    assert_eq!(mixed_creative.len(), 2);
    let mixed_adv = mixed_cfg.find_conflicting_active_actions(
        KeyCode::KeyW,
        anterio::controls::CTX_ADVENTURE,
        &keys,
        false,
        false,
        false,
    );
    assert_eq!(mixed_adv, vec![ActionId::MoveForward]);
}

#[test]
fn test_chord_priority_and_movement_suppression() {
    let cfg = ControlsConfig::default();
    let mut keys = HashSet::new();

    // Нажата одиночная C -> EnterCineCam срабатывает, Copy нет
    keys.insert(KeyCode::KeyC);
    let ctx_sel = anterio::controls::CTX_CREATIVE_NAV | anterio::controls::CTX_TOOL_SELECT;
    assert!(cfg.matches_discrete_press(ActionId::EnterCineCam, KeyCode::KeyC, ctx_sel, &keys, false, false, false));
    assert!(!cfg.matches_discrete_press(ActionId::Copy, KeyCode::KeyC, ctx_sel, &keys, false, false, false));

    // Нажато Ctrl+C -> Copy срабатывает, а EnterCineCam НЕ срабатывает!
    keys.insert(KeyCode::ControlLeft);
    assert!(cfg.matches_discrete_press(ActionId::Copy, KeyCode::KeyC, ctx_sel, &keys, true, false, false));
    assert!(!cfg.matches_discrete_press(ActionId::EnterCineCam, KeyCode::KeyC, ctx_sel, &keys, true, false, false));

    // Удержание ShiftLeft при полёте вниз не должно блокировать выбор инструментов 1..9
    keys.clear();
    keys.insert(KeyCode::ShiftLeft);
    keys.insert(KeyCode::Digit1);
    assert!(cfg.matches_discrete_press(ActionId::ToolWall, KeyCode::Digit1, ctx_sel, &keys, false, true, false));

    // А Alt+1 переключает подпространство #1, а НЕ включает инструмент Wall!
    keys.clear();
    keys.insert(KeyCode::AltLeft);
    keys.insert(KeyCode::Digit1);
    assert!(cfg.matches_discrete_press(ActionId::Subspace1, KeyCode::Digit1, ctx_sel, &keys, false, false, true));
    assert!(!cfg.matches_discrete_press(ActionId::ToolWall, KeyCode::Digit1, ctx_sel, &keys, false, false, true));

    // При нажатии Ctrl+A в CineCam движение влево (A) подавляется, а в Adventure Ctrl+A (Sprint + A) двигает влево!
    keys.clear();
    keys.insert(KeyCode::ControlLeft);
    keys.insert(KeyCode::KeyA);
    assert!(!cfg.is_movement_held(
        ActionId::MoveLeft,
        anterio::controls::CTX_CINECAM,
        &keys,
        true,
        false,
        false
    ));
    assert!(cfg.is_movement_held(
        ActionId::MoveLeft,
        anterio::controls::CTX_ADVENTURE,
        &keys,
        true,
        false,
        false
    ));
}

#[test]
fn test_controls_persistence_roundtrip_and_lr_toggle() {
    let mut cfg = ControlsConfig::default();
    cfg.audio_volume = 42.0;
    cfg.world_volume = 78.0;
    cfg.try_set_binding(
        ActionId::SelectRotate,
        KeyBind::chord(KeyCode::KeyB, true, false, true),
    )
    .unwrap();
    // Переключаем ModFineSnap с CtrlAny на ControlLeft
    assert!(cfg.try_toggle_lr(ActionId::ModFineSnap).unwrap());
    assert_eq!(
        cfg.get(ActionId::ModFineSnap),
        Some(KeyBind::solo(KeyCode::ControlLeft))
    );

    let tmp_path = std::env::temp_dir().join("test_stage13_controls.json");
    let path_str = tmp_path.to_string_lossy().to_string();
    cfg.save_to_file(&path_str).expect("save failed");

    let loaded = ControlsConfig::load_from_file(&path_str);
    let _ = std::fs::remove_file(tmp_path);

    assert!((loaded.audio_volume - 42.0).abs() < 1e-4);
    assert!((loaded.world_volume - 78.0).abs() < 1e-4);
    assert_eq!(
        loaded.get(ActionId::SelectRotate),
        Some(KeyBind::chord(KeyCode::KeyB, true, false, true))
    );
    assert_eq!(
        loaded.get(ActionId::ModFineSnap),
        Some(KeyBind::solo(KeyCode::ControlLeft))
    );
    assert_eq!(
        loaded.get(ActionId::MoveForward),
        Some(KeyBind::solo(KeyCode::KeyW))
    );

    // Старый файл с удалёнными вариантами ToolDoorCreatorAlt / EyedropperAlt должен загружаться без сброса
    let legacy_json = r#"{
        "audio_volume": 55.0,
        "bindings": {
            "MoveForward": "KeyI",
            "ToolDoorCreatorAlt": "KeyT",
            "EyedropperAlt": "Ctrl+Shift+KeyX"
        }
    }"#;
    let legacy_path = std::env::temp_dir().join("test_stage13_legacy_controls.json");
    std::fs::write(&legacy_path, legacy_json).unwrap();
    let loaded_legacy = ControlsConfig::load_from_file(&legacy_path.to_string_lossy());
    let _ = std::fs::remove_file(legacy_path);
    assert!((loaded_legacy.audio_volume - 55.0).abs() < 1e-4);
    assert_eq!(
        loaded_legacy.get(ActionId::MoveForward),
        Some(KeyBind::solo(KeyCode::KeyI))
    );
    assert_eq!(
        loaded_legacy.get(ActionId::ToolDoorCreator),
        Some(KeyBind::solo(KeyCode::KeyT))
    );
}

#[test]
fn test_controls_menu_capture_solo_mod_and_combo() {
    let mut cfg = ControlsConfig::default();
    let mut menu = ControlsSettingsMenu::new(1600.0, 900.0, 22.0, &cfg);
    assert_eq!(menu.active_category, ActionCategory::All);

    // 1. Захват сольного модификатора: нажатие и отпускание ShiftRight -> назначается ShiftRight на MoveDownCrouch
    menu.capturing_action = Some(ActionId::MoveDownCrouch);
    assert_eq!(
        menu.handle_capture_key_press(KeyCode::ShiftRight, false, true, false, &mut cfg),
        ControlsMenuAction::None
    );
    assert_eq!(
        menu.handle_capture_key_release(KeyCode::ShiftRight, &mut cfg),
        ControlsMenuAction::BindingChanged
    );
    assert_eq!(
        cfg.get(ActionId::MoveDownCrouch),
        Some(KeyBind::solo(KeyCode::ShiftRight))
    );

    // 2. Захват комбинации Ctrl+K для SelectRotate
    menu.capturing_action = Some(ActionId::SelectRotate);
    let _ = menu.handle_capture_key_press(KeyCode::ControlLeft, true, false, false, &mut cfg);
    assert_eq!(
        menu.handle_capture_key_press(KeyCode::KeyK, true, false, false, &mut cfg),
        ControlsMenuAction::BindingChanged
    );
    assert_eq!(
        cfg.get(ActionId::SelectRotate),
        Some(KeyBind::chord(KeyCode::KeyK, true, false, false))
    );

    // 3. Назначение MoveForward на KeyS теперь свободно разрешено без блокировок
    menu.capturing_action = Some(ActionId::MoveForward);
    assert_eq!(
        menu.handle_capture_key_press(KeyCode::KeyS, false, false, false, &mut cfg),
        ControlsMenuAction::BindingChanged
    );
    assert_eq!(cfg.get(ActionId::MoveForward), Some(KeyBind::solo(KeyCode::KeyS)));

    // 4. L/R переключение работает без паники
    assert_eq!(BindKey::CtrlAny.toggle_lr(), BindKey::Key(KeyCode::ControlLeft));
}

#[test]
fn test_audio_mixer_master_volume_scaling() {
    let mut mixer_full = AudioMixer::new();
    mixer_full.master_volume = 1.0;
    mixer_full.trigger_with_gain(SoundEvent::Success, 1.0);
    let mut buf_full = [0i16; 512];
    mixer_full.mix_into_i16_stereo(&mut buf_full);
    let peak_full = buf_full.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(peak_full > 100);

    let mut mixer_half = AudioMixer::new();
    mixer_half.master_volume = 0.25;
    mixer_half.trigger_with_gain(SoundEvent::Success, 1.0);
    let mut buf_half = [0i16; 512];
    mixer_half.mix_into_i16_stereo(&mut buf_half);
    let peak_half = buf_half.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
    assert!(peak_half > 0 && peak_half < peak_full / 2 + 50);

    let mut mixer_mute = AudioMixer::new();
    mixer_mute.master_volume = 0.0;
    mixer_mute.trigger_with_gain(SoundEvent::Success, 1.0);
    let mut buf_mute = [0i16; 512];
    mixer_mute.mix_into_i16_stereo(&mut buf_mute);
    assert!(buf_mute.iter().all(|&s| s == 0), "Muted mixer must output pure silence");

    // Проверка независимого разделения громкости интерфейса и громкости мира
    let mut mixer_split = AudioMixer::new();
    mixer_split.ui_volume = 0.0;
    mixer_split.world_volume = 1.0;
    mixer_split.trigger_with_gain(SoundEvent::Success, 1.0);
    let mut buf_ui_muted = [0i16; 512];
    mixer_split.mix_into_i16_stereo(&mut buf_ui_muted);
    assert!(buf_ui_muted.iter().all(|&s| s == 0), "Muted UI volume must mute UI voices");

    let pcm_path = std::env::temp_dir().join(format!(
        "anterio_test_spatial_split_{}.pcm",
        std::process::id()
    ));
    let mut pcm_bytes = Vec::with_capacity(256 * 4);
    for _ in 0..(256 * 2) {
        pcm_bytes.extend_from_slice(&16_000i16.to_le_bytes());
    }
    std::fs::write(&pcm_path, &pcm_bytes).unwrap();

    let mut mixer_world = AudioMixer::new();
    mixer_world.sync_spatial_video_cmds(vec![anterio::audio::SpatialVideoCmd {
        key: "test_spatial.mp4".to_string(),
        pcm_path: pcm_path.clone(),
        left_gain: 0.8,
        right_gain: 0.8,
        sync_time_sec: None,
    }]);
    mixer_world.ui_volume = 1.0;
    mixer_world.world_volume = 0.0;
    let mut buf_world_mute = [0i16; 512];
    mixer_world.mix_into_i16_stereo(&mut buf_world_mute);
    assert!(buf_world_mute.iter().all(|&s| s == 0), "Muted world volume must mute world audio streams");

    mixer_world.world_volume = 1.0;
    let mut buf_world_play = [0i16; 512];
    mixer_world.mix_into_i16_stereo(&mut buf_world_play);
    assert!(buf_world_play.iter().any(|&s| s != 0), "Active world volume must output sound");
    let _ = std::fs::remove_file(&pcm_path);
}