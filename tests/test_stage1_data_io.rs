use anterio::camera::CameraManager;
use anterio::io::{ProjectFile, ProjectSceneData};
use anterio::render::TextureManager;
use anterio::scene::{Entity, Scene};
use anterio::ui::ColorHistoryEntry;
use glam::Vec3;

#[test]
fn test_python_json_compatibility() {
    let python_json = r#"{
      "version": "2",
      "player": {
        "pos": [1.5, 2.0, -3.5],
        "yaw": -90.0,
        "pitch": 15.0,
        "lantern_radius": 20.0,
        "creative_mode": true,
        "fly_speed": 7.5
      },
      "environment": {
        "sun_time": 120.0,
        "sun_rotation": 45.0,
        "sun_speed": 0.5
      },
      "entities": [
        {
          "uid": "test-uid-123",
          "position": [0.0, 0.5, 0.0],
          "scale": [2.0, 1.0, 2.0],
          "group_id": null,
          "group_history": [],
          "faces_colors": [
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 1.0, 1.0, 0.0, 0.0],
            [0.0, 1.0, 1.0, 1.0, 0.0, 0.0]
          ],
          "faces_textures": [null, null, null, null, null, null],
          "faces_uv_data": [
            { "off": [0.0, 0.0], "scl": [1.0, 1.0], "rot": 0, "fliph": 0, "flipv": 0 },
            { "off": [0.1, 0.2], "scl": [2.0, 2.0], "rot": 1, "fliph": 1, "flipv": 0 },
            { "off": [0.0, 0.0], "scl": [1.0, 1.0], "rot": 0, "fliph": 0, "flipv": 1 },
            { "off": [0.0, 0.0], "scl": [1.0, 1.0], "rot": 0, "fliph": 0, "flipv": 0 },
            { "off": [0.0, 0.0], "scl": [1.0, 1.0], "rot": 0, "fliph": 0, "flipv": 0 },
            { "off": [0.0, 0.0], "scl": [1.0, 1.0], "rot": 0, "fliph": 0, "flipv": 0 }
          ],
          "faces_tiling": [false, true, false, false, false, false],
          "faces_reflectivity": [0.0, 0.5, 0.0, 0.0, 0.0, 0.0],
          "density": 0.8,
          "is_door": false,
          "door_open": false,
          "hinge_edge": -1,
          "is_hole": false
        }
      ],
      "color_history": [
        [1.0, 0.5, 0.25, 1.0, 0.0, 0.0, null, false, 1.0, 0.0],
        [0.0, 1.0, 0.5, 0.8, 0.3, 0.1, "textures/tex_0.png", true, 0.5, 0.8]
      ],
      "cine_cam": {
        "paths": [
          {
            "keyframes": [
              { "pos": [0.0, 1.0, 0.0], "yaw": -90.0, "pitch": 0.0, "time": 0.0, "tension": 0.5, "continuity": 1.0 },
              { "pos": [5.0, 2.0, 5.0], "yaw": -45.0, "pitch": 10.0, "time": 2.5, "tension": 0.5, "continuity": 1.0 }
            ],
            "is_looped": true,
            "loop_duration": 1.5
          }
        ],
        "active_slot": 0
      },
      "settings": {
        "default_thickness": 0.1,
        "fog_distance": 120.0,
        "limit_fps": true
      }
    }"#;

    let data: Result<ProjectSceneData, _> = serde_json::from_str(python_json);
    assert!(data.is_ok(), "Failed to parse Python JSON format: {:?}", data.err());
    let data = data.unwrap();

    assert_eq!(data.player.pos, [1.5, 2.0, -3.5]);
    assert_eq!(data.entities.len(), 1);

    let ent = &data.entities[0];
    assert_eq!(ent.pos, [0.0, 0.5, 0.0]);
    assert_eq!(ent.scale, [2.0, 1.0, 2.0]);
    assert_eq!(ent.faces_uv_data[1].fliph, true);
    assert_eq!(ent.faces_uv_data[1].flipv, false);
    assert_eq!(ent.faces_uv_data[2].flipv, true);
    assert_eq!(ent.faces_reflectivity[1], 0.5);
    assert_eq!(ent.density, 0.8);

    assert_eq!(data.color_history.len(), 2);
    assert_eq!(data.color_history[0].color, [1.0, 0.5, 0.25, 1.0, 0.0, 0.0]);
    assert_eq!(data.color_history[1].tex_path, Some("textures/tex_0.png".to_string()));
    assert_eq!(data.color_history[1].is_tiling, true);
    assert_eq!(data.color_history[1].reflectivity, 0.8);

    assert!(data.cine_cam.is_some());
    let cine = data.cine_cam.unwrap();
    assert_eq!(cine.active_slot, 0);
    assert_eq!(cine.paths[0].keyframes.len(), 2);
    assert_eq!(cine.paths[0].is_looped, true);
    assert_eq!(cine.paths[0].loop_duration, 1.5);
}

#[test]
fn test_project_save_load_roundtrip() {
    let mut scene = Scene::new();
    let mut ent = Entity::new(Vec3::new(1.0, 2.0, 3.0), Vec3::new(2.0, 4.0, 1.0));
    ent.faces_reflectivity[2] = 0.8;
    ent.density = 0.5;
    scene.add_entity(ent, false);

    let mut cine_cam = CameraManager::new();
    let path = cine_cam.get_active_path_mut();
    path.add_keyframe_in_subspace(Vec3::new(0.0, 1.0, 0.0), -90.0, 0.0, 0.0, 0);
    path.add_keyframe_in_subspace(Vec3::new(5.0, 2.0, 5.0), 0.0, 10.0, 3.0, 0);
    path.is_looped = true;
    path.loop_duration = 2.0;

    let history = vec![
        ColorHistoryEntry::new([0.8, 0.2, 0.1, 1.0, 0.5, 0.0], None, false, 1.0, 0.0),
    ];

    let temp_dir = std::env::temp_dir();
    let test_file = temp_dir.join("test_stage1_roundtrip.ant");
    let test_file_str = test_file.to_string_lossy().to_string();
    let mut tex_mgr = TextureManager::new();

    let envs = [anterio::config::SubspaceEnv {
        sun_time: 90.0,
        sun_tilt: 20.0,
        sun_rotation: 0.0,
        sun_speed: 0.25,
    }; 10];
    let save_res = ProjectFile::save_project_with_subspaces_ex(
        &test_file_str,
        &mut scene,
        Vec3::new(0.0, 1.8, 0.0),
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
        &cine_cam,
        &history,
        &tex_mgr,
        None,
        None,
    );
    assert!(save_res.is_ok(), "Save failed: {:?}", save_res.err());

    let mut loaded_scene = Scene::new();
    let mut loaded_cine = CameraManager::new();

    let load_res = ProjectFile::load_project(&test_file_str, &mut loaded_scene, &mut tex_mgr, &mut loaded_cine);
    assert!(load_res.is_ok(), "Load failed: {:?}", load_res.err());
    let data = load_res.unwrap();

    assert_eq!(loaded_scene.entities.len(), 1);
    assert_eq!(loaded_scene.entities[0].scale, Vec3::new(2.0, 4.0, 1.0));
    assert_eq!(loaded_scene.entities[0].faces_reflectivity[2], 0.8);
    assert_eq!(loaded_scene.entities[0].density, 0.5);

    assert_eq!(data.color_history.len(), 1);
    assert_eq!(data.color_history[0].color, [0.8, 0.2, 0.1, 1.0, 0.5, 0.0]);

    assert_eq!(loaded_cine.get_active_path().keyframes.len(), 2);
    assert_eq!(loaded_cine.get_active_path().is_looped, true);
    assert_eq!(loaded_cine.get_active_path().loop_duration, 2.0);

    let _ = std::fs::remove_file(test_file);
}

#[test]
fn test_re_saving_project_with_in_memory_textures() {
    let mut scene = Scene::new();
    let mut tex_mgr = TextureManager::new();

    // 1. Создаем сущность с текстурой из памяти (как если бы она распаковалась из архива)
    let fake_png_bytes = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 0];
    tex_mgr.load_from_memory("textures/tex_0.png", &fake_png_bytes);

    let mut ent = Entity::new(Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));
    ent.faces_textures[4] = Some("textures/tex_0.png".to_string());
    scene.add_entity(ent, false);

    let temp_dir = std::env::temp_dir();
    let file_1 = temp_dir.join("test_memory_tex_1.ant");
    let file_1_str = file_1.to_string_lossy().to_string();

    let cine_cam = CameraManager::new();
    let history = Vec::new();

    let envs = [anterio::config::SubspaceEnv {
        sun_time: 90.0,
        sun_tilt: 20.0,
        sun_rotation: 0.0,
        sun_speed: 0.25,
    }; 10];
    // Сохраняем файл 1
    let res1 = ProjectFile::save_project_with_subspaces_ex(
        &file_1_str,
        &mut scene,
        Vec3::ZERO,
        0.0,
        0.0,
        true,
        5.0,
        15.0,
        envs,
        [false; 10],
        0.1,
        100.0,
        true,
        &cine_cam,
        &history,
        &tex_mgr,
        None,
        None,
    );
    assert!(res1.is_ok(), "First save failed: {:?}", res1.err());

    // Загружаем проект в чистые структуры
    let mut loaded_scene = Scene::new();
    let mut loaded_tex_mgr = TextureManager::new();
    let mut loaded_cine = CameraManager::new();

    let load_res = ProjectFile::load_project(&file_1_str, &mut loaded_scene, &mut loaded_tex_mgr, &mut loaded_cine);
    assert!(load_res.is_ok(), "Load failed: {:?}", load_res.err());

    // Проверяем, что текстура оказалась в кэше памяти
    assert!(loaded_tex_mgr.get_raw_data("textures/tex_0.png").is_some());

    // Пересохраняем во второй файл (проверка сохранения без наличия файла на физическом диске)
    let file_2 = temp_dir.join("test_memory_tex_2.ant");
    let file_2_str = file_2.to_string_lossy().to_string();

    let res2 = ProjectFile::save_project_with_subspaces_ex(
        &file_2_str,
        &mut loaded_scene,
        Vec3::ZERO,
        0.0,
        0.0,
        true,
        5.0,
        15.0,
        envs,
        [false; 10],
        0.1,
        100.0,
        true,
        &loaded_cine,
        &history,
        &loaded_tex_mgr,
        None,
        None,
    );
    assert!(res2.is_ok(), "Second save failed: {:?}", res2.err());

    // Проверяем, что во втором zip-архиве текстура на месте!
    let file_reader = std::fs::File::open(&file_2).unwrap();
    let mut zip_check = zip::ZipArchive::new(file_reader).unwrap();
    assert!(zip_check.by_name("textures/tex_0.png").is_ok(), "Texture was lost during re-save!");

    let _ = std::fs::remove_file(file_1);
    let _ = std::fs::remove_file(file_2);
}

#[test]
fn test_plain_json_loading() {
    let plain_json = r#"{
      "version": "2",
      "player": {
        "pos": [0.0, 1.8, 0.0],
        "yaw": -90.0,
        "pitch": 0.0,
        "lantern_radius": 15.0,
        "creative_mode": true,
        "fly_speed": 5.0
      },
      "environment": {
        "sun_time": 90.0,
        "sun_rotation": 0.0,
        "sun_speed": 0.25
      },
      "entities": [
        {
          "uid": "plain-json-ent",
          "position": [5.0, 1.0, 5.0],
          "scale": [1.0, 2.0, 1.0]
        }
      ],
      "settings": {
        "default_thickness": 0.1,
        "fog_distance": 100.0,
        "limit_fps": true
      }
    }"#;

    let temp_dir = std::env::temp_dir();
    let test_json_file = temp_dir.join("test_plain_scene.json");
    std::fs::write(&test_json_file, plain_json).unwrap();

    let mut scene = Scene::new();
    let mut tex_mgr = TextureManager::new();
    let mut cine_cam = CameraManager::new();

    let load_res = ProjectFile::load_project(
        &test_json_file.to_string_lossy(),
        &mut scene,
        &mut tex_mgr,
        &mut cine_cam,
    );
    assert!(load_res.is_ok(), "Failed to load plain JSON: {:?}", load_res.err());
    assert_eq!(scene.entities.len(), 1);
    assert_eq!(scene.entities[0].uid, "plain-json-ent");
    assert_eq!(scene.entities[0].pos, Vec3::new(5.0, 1.0, 5.0));

    let _ = std::fs::remove_file(test_json_file);
}

#[test]
fn test_legacy_python_entity_format() {
    // В старых проектах Python:
    // 1) faces_colors состоял из 4 элементов [r, g, b, a]
    // 2) is_tiling было одиночным boolean вместо массива faces_tiling
    // 3) is_ghost было boolean вместо density
    let legacy_json = r#"{
      "version": "1",
      "player": { "pos": [0,0,0], "yaw": 0, "pitch": 0, "lantern_radius": 10, "creative_mode": true, "fly_speed": 5 },
      "environment": { "sun_time": 90, "sun_rotation": 0, "sun_speed": 0.25 },
      "entities": [
        {
          "uid": "legacy-box",
          "position": [0, 0, 0],
          "scale": [1, 1, 1],
          "faces_colors": [
            [1.0, 0.0, 0.0, 0.8],
            [0.0, 1.0, 0.0, 0.8],
            [0.0, 0.0, 1.0, 0.8],
            [1.0, 1.0, 0.0, 0.8],
            [1.0, 0.0, 1.0, 0.8],
            [0.0, 1.0, 1.0, 0.8]
          ],
          "is_tiling": true,
          "is_ghost": true
        }
      ],
      "settings": { "default_thickness": 0.1, "fog_distance": 100, "limit_fps": true }
    }"#;

    let data: Result<ProjectSceneData, _> = serde_json::from_str(legacy_json);
    assert!(data.is_ok(), "Failed to deserialize legacy Python JSON: {:?}", data.err());
    let data = data.unwrap();

    let ent = &data.entities[0];
    // 4-элементный цвет должен быть автоматически дополнен emission=0.0 и gloss=0.0
    assert_eq!(ent.faces_colors[0], [1.0, 0.0, 0.0, 0.8, 0.0, 0.0]);
    // is_tiling: true должен развернуться в [true; 6]
    assert_eq!(ent.faces_tiling, [true; 6]);
    // is_ghost: true должен преобразоваться в density: 0.0
    assert_eq!(ent.density, 0.0);
}

#[test]
fn test_3d_export_with_ground_and_hole_cutout() {
    let mut scene = Scene::new();
    // Стена на земле
    let wall = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    scene.add_entity(wall, false);

    // Отверстие в полу подвала
    let mut hole = Entity::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 0.05, 2.0));
    hole.is_hole = true;
    scene.add_entity(hole, false);

    let temp_dir = std::env::temp_dir();

    // 1. Экспорт в OBJ
    let obj_path = temp_dir.join("test_export.obj");
    let res_obj = anterio::io::ExportManager::export_obj_subspace(
        &obj_path.to_string_lossy(),
        &scene,
        scene.active_subspace,
    );
    assert!(res_obj.is_ok(), "OBJ export failed: {:?}", res_obj.err());
    let obj_content = std::fs::read_to_string(&obj_path).unwrap();
    assert!(obj_content.contains("v "), "OBJ file has no vertices");
    assert!(obj_content.contains("f "), "OBJ file has no faces");

    // 2. Экспорт в STL
    let stl_path = temp_dir.join("test_export.stl");
    let res_stl = anterio::io::ExportManager::export_stl_subspace(
        &stl_path.to_string_lossy(),
        &scene,
        scene.active_subspace,
    );
    assert!(res_stl.is_ok(), "STL export failed: {:?}", res_stl.err());
    assert!(std::fs::metadata(&stl_path).unwrap().len() > 84);

    // 3. Экспорт в бинарный GLB 2.0
    let glb_path = temp_dir.join("test_export.glb");
    let res_glb = anterio::io::ExportManager::export_glb_subspace(
        &glb_path.to_string_lossy(),
        &scene,
        scene.active_subspace,
    );
    assert!(res_glb.is_ok(), "GLB export failed: {:?}", res_glb.err());
    let glb_bytes = std::fs::read(&glb_path).unwrap();
    assert_eq!(&glb_bytes[0..4], b"glTF", "Invalid GLB magic header");

    let _ = std::fs::remove_file(obj_path);
    let _ = std::fs::remove_file(stl_path);
    let _ = std::fs::remove_file(glb_path);
}

#[test]
fn test_creative_and_adventure_mode_persistence_ant_and_json() {
    let temp_dir = std::env::temp_dir();
    let tex_mgr = TextureManager::new();
    let cine_cam = CameraManager::new();

    for (ext, mode_flag) in [("ant", true), ("ant", false), ("json", true), ("json", false)] {
        let mut scene = Scene::new();
        scene.add_entity(Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::splat(1.0)), false);

        let file_path = temp_dir.join(format!("test_mode_{}_{}.{}", ext, mode_flag, ext));
        let path_str = file_path.to_string_lossy().to_string();
        let envs = [anterio::config::SubspaceEnv {
            sun_time: 90.0,
            sun_tilt: 20.0,
            sun_rotation: 0.0,
            sun_speed: 0.25,
        }; 10];

        ProjectFile::save_project_with_subspaces_ex(
            &path_str,
            &mut scene,
            Vec3::new(1.0, 1.8, 2.0),
            -45.0,
            5.0,
            mode_flag,
            7.5,
            15.0,
            envs,
            [false; 10],
            0.1,
            100.0,
            true,
            &cine_cam,
            &[],
            &tex_mgr,
            None,
            None,
        )
        .expect("Failed to save project with game mode");

        assert!(
            file_path.exists(),
            "Expected saved file directly at {} (must not append .ant to .json)",
            path_str
        );

        let mut loaded_scene = Scene::new();
        let mut loaded_tex = TextureManager::new();
        let mut loaded_cine = CameraManager::new();
        let data = ProjectFile::load_project(&path_str, &mut loaded_scene, &mut loaded_tex, &mut loaded_cine)
            .expect("Failed to load project back");

        assert_eq!(
            data.player.creative_mode, mode_flag,
            "Loaded creative_mode mismatch for {} ({})",
            ext, mode_flag
        );

        let _ = std::fs::remove_file(file_path);
    }
}

#[test]
fn test_multi_subspace_3d_export_splits_files_and_cuts_ground_portals() {
    use anterio::io::ExportManager;
    use anterio::tools::create_4d_portal_pair_oriented;

    let temp_dir = std::env::temp_dir();

    // 1. Один мир -> ровно 1 файл по указанному пути
    let mut single_scene = Scene::new();
    single_scene.add_entity(Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::splat(2.0)), false);
    let single_obj = temp_dir.join("test_single_world.obj");
    let written_single = ExportManager::export_all_subspaces(&single_obj.to_string_lossy(), &single_scene)
        .expect("Single subspace export failed");
    assert_eq!(written_single.len(), 1);
    assert_eq!(written_single[0], single_obj.to_string_lossy().to_string());
    assert!(single_obj.exists());
    let _ = std::fs::remove_file(single_obj);

    // 2. Несколько подпространств (#0 и #3) -> по отдельному файлу для каждого подпространства
    let mut multi_scene = Scene::new();
    multi_scene.active_subspace = 0;
    let mut w0 = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(2.0, 3.0, 0.2));
    w0.subspace = 0;
    multi_scene.add_entity(w0, false);

    // Напольный портал в #0 вырезает землю на экспортированном полу (выходной переносим к x=100 в #3)
    let (_pa, pb) = create_4d_portal_pair_oriented(
        &mut multi_scene,
        Vec3::new(-1.0, 0.0, -1.0),
        Vec3::new(1.0, 0.0, 1.0),
        Vec3::Y,
        glam::Quat::IDENTITY,
        3,
    )
    .unwrap();
    if let Some(pb_ent) = multi_scene.get_entity_by_uid_mut(&pb.uid) {
        pb_ent.pos = Vec3::new(100.0, 0.0, 0.0);
    }
    multi_scene.rebuild_spatial_grid();

    let mut w3 = Entity::new(Vec3::new(100.0, 2.0, 0.0), Vec3::new(4.0, 4.0, 0.2));
    w3.subspace = 3;
    multi_scene.add_entity(w3, false);

    for ext in ["obj", "stl", "glb"] {
        let base = temp_dir.join(format!("test_multi_world.{}", ext));
        let files = ExportManager::export_all_subspaces(&base.to_string_lossy(), &multi_scene)
            .expect("Multi-subspace export failed");
        assert_eq!(files.len(), 2, "Expected 2 separate {} files for subspaces 0 and 3", ext);
        assert!(files[0].ends_with(&format!("_sub0.{}", ext)));
        assert!(files[1].ends_with(&format!("_sub3.{}", ext)));

        if ext == "obj" {
            let txt0 = std::fs::read_to_string(&files[0]).unwrap();
            let txt3 = std::fs::read_to_string(&files[1]).unwrap();
            assert!(!txt0.contains("102 "), "Subspace 3 geometry leaked into sub0.obj");
            assert!(txt3.contains("v 98 ") || txt3.contains("v 102 "), "Subspace 3 geometry missing from sub3.obj");
            assert!(!txt3.contains("v -1 0 "), "Subspace 0 geometry leaked into sub3.obj");
        } else if ext == "glb" {
            let b0 = std::fs::read(&files[0]).unwrap();
            let b3 = std::fs::read(&files[1]).unwrap();
            assert_eq!(&b0[0..4], b"glTF");
            assert_eq!(&b3[0..4], b"glTF");
        }

        for f in files {
            let _ = std::fs::remove_file(f);
        }
    }
}

#[test]
fn test_embedded_players_db_inside_ant_and_json_without_sidecars() {
    use anterio::net::auth_store::{ServerPlayerRecord, ServerPlayersDatabase};
    use anterio::net::crypto::derive_player_password_verifier;
    use anterio::net::PlayerRole;

    let tmp_dir = std::env::temp_dir().join("anterio_embedded_players_test");
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let ant_path = tmp_dir.join("world_with_players.ant");
    let ant_str = ant_path.to_string_lossy().to_string();

    let mut scene = Scene::new();
    let fake_png = vec![137, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3, 4];
    let mut tex_mgr = TextureManager::new();
    tex_mgr.load_from_memory("textures/tex_0.png", &fake_png);

    let mut ent = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::splat(2.0));
    ent.faces_textures[0] = Some("textures/tex_0.png".to_string());
    scene.add_entity(ent, false);

    let mut db = ServerPlayersDatabase::default();
    let mut rec = ServerPlayerRecord {
        nickname: "Alice".to_string(),
        password_verifier_hex: String::new(),
        role: PlayerRole::Admin,
        last_pos: [3.0, 1.8, -2.0],
        last_yaw: -45.0,
        last_pitch: 5.0,
        last_subspace: 2,
    };
    rec.set_verifier(&derive_player_password_verifier("alice_pw"));
    db.players.insert("alice".to_string(), rec);

    let envs = [anterio::config::SubspaceEnv {
        sun_time: 90.0,
        sun_tilt: 20.0,
        sun_rotation: 0.0,
        sun_speed: 0.25,
    }; 10];
    ProjectFile::save_project_with_subspaces_ex(
        &ant_str,
        &mut scene,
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
        &tex_mgr,
        Some(&db),
        None,
    )
    .unwrap();

    assert!(ant_path.exists());
    assert!(
        !tmp_dir.join("world_with_players.ant.players.json").exists(),
        "Must NOT create sidecar .players.json file!"
    );

    // Проверяем, что внутри ZIP-архива лежит players.json и загружается обратно
    {
        let f = std::fs::File::open(&ant_path).unwrap();
        let mut zip_check = zip::ZipArchive::new(f).unwrap();
        assert!(zip_check.by_name("players.json").is_ok());
        assert!(zip_check.by_name("scene.json").is_ok());
        assert!(zip_check.by_name("textures/tex_0.png").is_ok());
    }

    // Обновляем только базу игроков внутри .ant без потери геометрии и текстур
    let mut rec_bob = ServerPlayerRecord {
        nickname: "Bob".to_string(),
        password_verifier_hex: String::new(),
        role: PlayerRole::Player,
        last_pos: [1.0, 2.0, 3.0],
        last_yaw: 0.0,
        last_pitch: 0.0,
        last_subspace: 0,
    };
    rec_bob.set_verifier(&derive_player_password_verifier("bob_pw"));
    db.players.insert("bob".to_string(), rec_bob);
    ProjectFile::update_players_in_project(&ant_str, &db).unwrap();

    let mut loaded_scene = Scene::new();
    let mut loaded_tex = TextureManager::new();
    let mut loaded_cine = CameraManager::new();
    let loaded = ProjectFile::load_project(
        &ant_str,
        &mut loaded_scene,
        &mut loaded_tex,
        &mut loaded_cine,
    )
    .unwrap();

    assert_eq!(loaded_scene.entities.len(), 1);
    assert!(loaded_tex.get_raw_data("textures/tex_0.png").is_some());
    let loaded_db = loaded.server_players.expect("Embedded players DB missing");
    assert_eq!(loaded_db.players.len(), 2);
    assert_eq!(loaded_db.players["alice"].role, PlayerRole::Admin);
    assert_eq!(loaded_db.players["bob"].last_pos, [1.0, 2.0, 3.0]);

    // Проверяем plain .json формат с сохранением и атомарным обновлением игроков
    let json_path = tmp_dir.join("world_plain.json");
    let json_str = json_path.to_string_lossy().to_string();
    ProjectFile::save_project_with_subspaces_ex(
        &json_str,
        &mut scene,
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
        &tex_mgr,
        Some(&db),
        None,
    )
    .unwrap();
    db.players.get_mut("bob").unwrap().role = PlayerRole::Admin;
    ProjectFile::update_players_in_project(&json_str, &db).unwrap();

    let mut ls2 = Scene::new();
    let mut lt2 = TextureManager::new();
    let mut lc2 = CameraManager::new();
    let loaded_j = ProjectFile::load_project(&json_str, &mut ls2, &mut lt2, &mut lc2).unwrap();
    assert_eq!(loaded_j.server_players.unwrap().players["bob"].role, PlayerRole::Admin);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}