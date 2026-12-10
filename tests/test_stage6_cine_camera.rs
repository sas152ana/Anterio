use anterio::camera::{CameraManager, CameraPath, CineCamData};
use glam::Vec3;

#[test]
fn test_camera_path_keyframes_and_duration() {
    let mut path = CameraPath::new();
    assert_eq!(path.get_total_duration(), 0.0);

    path.add_keyframe_in_subspace(Vec3::new(0.0, 1.0, 0.0), -90.0, 0.0, 0.0, 0);
    path.add_keyframe_in_subspace(Vec3::new(10.0, 2.0, 0.0), -45.0, 10.0, 3.0, 0);
    path.add_keyframe_in_subspace(Vec3::new(20.0, 3.0, 10.0), 0.0, 0.0, 6.0, 0);

    assert_eq!(path.keyframes.len(), 3);
    assert!((path.get_total_duration() - 6.0).abs() < 1e-4);

    // Включаем зацикливание с длительностью смыкающей петли 2.0 сек
    path.is_looped = true;
    path.loop_duration = 2.0;
    assert!((path.get_total_duration() - 8.0).abs() < 1e-4);
}

#[test]
fn test_camera_spline_interpolation_and_angles() {
    let mut path = CameraPath::new();
    let p0 = Vec3::new(0.0, 1.0, 0.0);
    let p1 = Vec3::new(10.0, 2.0, 0.0);
    let p2 = Vec3::new(20.0, 3.0, 0.0);

    path.add_keyframe_in_subspace(p0, 350.0, -10.0, 0.0, 0);
    path.add_keyframe_in_subspace(p1, 10.0, 10.0, 2.0, 0);
    path.add_keyframe_in_subspace(p2, 30.0, 0.0, 4.0, 0);

    // В t = 0 точно попадаем в начальный кадр
    let (pos_start, yaw_start, pitch_start) = path.get_interpolated_state(0.0);
    assert!((pos_start - p0).length() < 1e-4);
    assert!((yaw_start - 350.0).abs() < 1e-3);
    assert!((pitch_start - -10.0).abs() < 1e-3);

    // В середине между 350 и 10 градусами интерполяция через 360/0 дает ~358.75 градусов (отклонение от 360 всего 1.25 градуса)
    let (_pos_mid, yaw_mid, pitch_mid) = path.get_interpolated_state(1.0);
    let yaw_diff_from_zero = (yaw_mid + 180.0).rem_euclid(360.0) - 180.0;
    assert!(yaw_diff_from_zero.abs() < 3.0, "Expected yaw near 0/360 deg, got {}", yaw_mid);
    assert!((pitch_mid - 0.0).abs() < 2.0);

    // В t = 4 точно попадаем в конечный кадр
    let (pos_end, yaw_end, pitch_end) = path.get_interpolated_state(4.0);
    assert!((pos_end - p2).length() < 1e-4);
    assert!((yaw_end - 30.0).abs() < 1e-3);
    assert!((pitch_end - 0.0).abs() < 1e-3);
}

#[test]
fn test_camera_velocity_visualization_baking() {
    let mut path = CameraPath::new();
    path.add_keyframe_in_subspace(Vec3::new(0.0, 0.0, 0.0), 0.0, 0.0, 0.0, 0);
    // Короткий быстрый отрезок (пролет 100 метров за 1 секунду)
    path.add_keyframe_in_subspace(Vec3::new(100.0, 0.0, 0.0), 0.0, 0.0, 1.0, 0);
    // Длинный медленный отрезок (пролет 10 метров за 5 секунд)
    path.add_keyframe_in_subspace(Vec3::new(110.0, 0.0, 0.0), 0.0, 0.0, 6.0, 0);

    path.bake_visualization();

    assert!(!path.baked_lines.is_empty());
    // На скоростном отрезке цвет близок к COLOR_VELOCITY_MAX, на медленном - к COLOR_VELOCITY_MIN
    let first_color = path.baked_lines.first().unwrap().2;
    let last_color = path.baked_lines.last().unwrap().2;

    assert!(first_color.x > last_color.x || first_color.y > last_color.y);
}

#[test]
fn test_camera_manager_slots_and_undo() {
    let mut manager = CameraManager::new();
    assert_eq!(manager.paths.len(), 1);
    assert_eq!(manager.active_slot, 0);

    // Добавляем кадр в первую камеру
    manager.push_undo();
    let path = manager.get_active_path_mut();
    path.add_keyframe_in_subspace(Vec3::new(1.0, 2.0, 3.0), 0.0, 0.0, 0.0, 0);
    assert_eq!(manager.get_active_path().keyframes.len(), 1);

    // Откатываем назад через snapshot
    let prev_snap = manager.get_active_path_mut().undo_stack.pop().unwrap();
    manager.get_active_path_mut().restore_snapshot(prev_snap);
    assert_eq!(manager.get_active_path().keyframes.len(), 0);

    // Проверка безлимитного добавления и удаления камер (>10)
    for i in 1..=14 {
        let idx = manager.add_camera_path();
        assert_eq!(idx, i);
        assert_eq!(manager.active_slot, i);
        manager
            .get_active_path_mut()
            .add_keyframe_in_subspace(Vec3::new(i as f32, 1.0, 0.0), 0.0, 0.0, 0.0, 0);
    }
    assert_eq!(manager.paths.len(), 15);

    manager.select_camera_path(5);
    assert_eq!(manager.active_slot, 5);
    manager.remove_camera_path(2);
    assert_eq!(manager.paths.len(), 14);
    assert_eq!(manager.active_slot, 4);
}

#[test]
fn test_cine_cam_data_serialization_roundtrip() {
    let mut manager = CameraManager::new();
    for _ in 0..12 {
        manager.add_camera_path();
    }
    manager.select_camera_path(11);
    let path = manager.get_active_path_mut();
    path.add_keyframe_in_subspace(Vec3::new(5.0, 10.0, -15.0), 45.0, -20.0, 1.5, 0);
    path.is_looped = true;
    path.loop_duration = 3.5;

    let data = manager.to_data();
    let json_str = serde_json::to_string(&data).expect("Failed to serialize CineCamData");

    let loaded_data: CineCamData = serde_json::from_str(&json_str).expect("Failed to deserialize CineCamData");
    assert_eq!(loaded_data.active_slot, 11);
    assert_eq!(loaded_data.paths.len(), 13);
    assert_eq!(loaded_data.paths[11].keyframes.len(), 1);
    assert_eq!(loaded_data.paths[11].is_looped, true);
    assert_eq!(loaded_data.paths[11].loop_duration, 3.5);
    assert_eq!(loaded_data.paths[11].keyframes[0].pos, [5.0, 10.0, -15.0]);

    let mut restored = CameraManager::new();
    restored.from_data(loaded_data);
    assert_eq!(restored.paths.len(), 13);
    assert_eq!(restored.active_slot, 11);
}

#[test]
fn test_cine_cam_continuous_controls_and_duration_adjust() {
    let mut manager = CameraManager::new();
    let path = manager.get_active_path_mut();
    path.add_keyframe_in_subspace(Vec3::new(0.0, 1.0, 0.0), 0.0, 0.0, 0.0, 0);
    path.add_keyframe_in_subspace(Vec3::new(5.0, 1.0, 0.0), 0.0, 0.0, 2.0, 0);
    path.add_keyframe_in_subspace(Vec3::new(10.0, 1.0, 0.0), 0.0, 0.0, 5.0, 0);

    // Выделяем второй кадр (индекс 1, время 2.0, длительность 2.0 - 0.0 = 2.0)
    manager.selected_keyframes.insert(1);

    // Увеличиваем длительность кадра 1 на 1.5 секунды
    let changed = manager.update_continuous_axes(
        1.5,   // dt
        true,  // dur_up
        false, // dur_down
        false, false,
        false, false,
    );
    assert!(changed);

    let path = manager.get_active_path();
    // Время кадра 1 должно стать 2.0 + 1.5 = 3.5
    assert!((path.keyframes[1].time - 3.5).abs() < 1e-4);
    // Последующий кадр 2 тоже должен сдвинуться на 1.5: 5.0 + 1.5 = 6.5
    assert!((path.keyframes[2].time - 6.5).abs() < 1e-4);

    // Настраиваем кривизну (tension)
    let initial_tension = path.keyframes[1].tension;
    let changed_tension = manager.update_continuous_axes(
        1.0,
        false, false,
        true,  // tens_inc
        false,
        false, false,
    );
    assert!(changed_tension);
    assert!(manager.get_active_path().keyframes[1].tension > initial_tension);
}

#[test]
fn test_cine_cam_empty_paths_and_legacy_none_load_safety() {
    use anterio::io::ProjectFile;
    use anterio::render::TextureManager;
    use anterio::scene::Scene;

    // 1. Загрузка CineCamData с пустым массивом paths не должна вызывать панику
    let mut mgr = CameraManager::new();
    mgr.selected_keyframes.insert(0);
    mgr.from_data(CineCamData {
        paths: Vec::new(),
        active_slot: 5,
    });
    assert_eq!(mgr.paths.len(), 1);
    assert_eq!(mgr.active_slot, 0);
    assert!(mgr.selected_keyframes.is_empty());
    assert_eq!(mgr.get_active_path().keyframes.len(), 0);

    // 2. Загрузка старого проекта с cine_cam: null поверх предыдущего мира с выделенным кадром
    let legacy_json = r#"{
      "version": "1",
      "player": { "pos": [0, 1.8, 0], "yaw": -90, "pitch": 0, "lantern_radius": 15, "creative_mode": true, "fly_speed": 5 },
      "environment": { "sun_time": 90, "sun_rotation": 0, "sun_speed": 0.25 },
      "entities": [],
      "cine_cam": null,
      "settings": { "default_thickness": 0.1, "fog_distance": 100, "limit_fps": true }
    }"#;
    let tmp = std::env::temp_dir().join("test_stage6_legacy_null_cine.json");
    std::fs::write(&tmp, legacy_json).unwrap();

    let mut scene = Scene::new();
    let mut tex_mgr = TextureManager::new();
    let mut prev_cine = CameraManager::new();
    prev_cine
        .get_active_path_mut()
        .add_keyframe_in_subspace(Vec3::ZERO, 0.0, 0.0, 0.0, 0);
    prev_cine.selected_keyframes.insert(0);

    let res = ProjectFile::load_project(&tmp.to_string_lossy(), &mut scene, &mut tex_mgr, &mut prev_cine);
    assert!(res.is_ok());
    assert!(prev_cine.selected_keyframes.is_empty());
    assert!(prev_cine.get_active_path().keyframes.is_empty());

    let _ = std::fs::remove_file(tmp);
}

#[test]
fn test_cine_cam_remove_first_keyframe_normalizes_start_time_and_60fps_timing() {
    let mut path = CameraPath::new();
    path.add_keyframe_in_subspace(Vec3::new(0.0, 1.0, 0.0), -90.0, 0.0, 0.0, 0);
    path.add_keyframe_in_subspace(Vec3::new(10.0, 1.0, 0.0), -90.0, 0.0, 2.0, 0);
    path.add_keyframe_in_subspace(Vec3::new(20.0, 1.0, 0.0), -90.0, 0.0, 5.0, 0);

    // Плавность по умолчанию равна 1.0 (50% Ease)
    assert!((path.keyframes[1].continuity - 1.0).abs() < 1e-4);

    // Удаление первого кадра должно сдвинуть время оставшихся к t = 0.0
    path.keyframes.remove(0);
    path.normalize_start_time();
    assert_eq!(path.keyframes.len(), 2);
    assert!((path.keyframes[0].time - 0.0).abs() < 1e-4);
    assert!((path.keyframes[1].time - 3.0).abs() < 1e-4);
    assert!((path.get_total_duration() - 3.0).abs() < 1e-4);

    // При фиксированном шаге 60 FPS ровно 180 кадров покрывают 3.0с от (10,1,0) до (20,1,0)
    let fps = 60u32;
    let total_frames = (path.get_total_duration() * fps as f32).round() as u32;
    assert_eq!(total_frames, 180);
    let (p_start, _, _) = path.get_interpolated_state(0.0);
    let (p_end, _, _) = path.get_interpolated_state((total_frames - 1) as f32 / fps as f32);
    assert!((p_start - Vec3::new(10.0, 1.0, 0.0)).length() < 1e-3);
    assert!((p_end.x - 20.0).abs() < 0.2);
}