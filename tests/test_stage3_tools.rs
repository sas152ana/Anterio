use anterio::scene::{Entity, Scene};
use anterio::tools::*;
use glam::Vec3;

#[test]
fn test_cube_cut_decomposition() {
    let mut scene = Scene::new();
    // Исходный блок 2x2x2 в центре (0, 0, 0) с объёмом 8.0
    let ent = Entity::new(Vec3::ZERO, Vec3::splat(2.0));
    scene.add_entity(ent, false);

    // Вырезаем в центре куб 1x1x1 (объём 1.0)
    let (added, removed) = perform_cube_cut_ex_oriented(
        &mut scene,
        Vec3::ZERO,
        Vec3::splat(1.0),
        glam::Quat::IDENTITY,
        None,
    );
    assert_eq!(removed.len(), 1);
    assert!(!added.is_empty());

    // Суммарный объём оставшихся фрагментов должен составлять ровно 8.0 - 1.0 = 7.0
    let mut total_vol = 0.0f32;
    for frag in &scene.entities {
        total_vol += frag.scale.x * frag.scale.y * frag.scale.z;
    }
    assert!((total_vol - 7.0).abs() < 1e-4, "Expected volume 7.0, got {}", total_vol);
}

#[test]
fn test_slice_decomposition() {
    let mut scene = Scene::new();
    // Стена размером 4м по X, от X=-2 до X=2
    let ent = Entity::new(Vec3::ZERO, Vec3::new(4.0, 2.0, 0.2));
    scene.add_entity(ent.clone(), false);

    // Режем по X = 0.5 вертикальной плоскостью с нормалью X
    let (added, removed) = perform_slice_ex(&mut scene, Vec3::new(0.5, 0.0, 0.0), Vec3::X, &[ent]);
    assert_eq!(removed.len(), 1);
    assert_eq!(added.len(), 2);
    assert_eq!(scene.entities.len(), 2);

    let mut x_scales: Vec<f32> = scene.entities.iter().map(|e| e.scale.x).collect();
    x_scales.sort_by(|a, b| a.partial_cmp(b).unwrap());

    // Левая часть от -2.0 до 0.5 имеет длину 2.5, правая от 0.5 до 2.0 имеет длину 1.5
    assert!((x_scales[0] - 1.5).abs() < 1e-4);
    assert!((x_scales[1] - 2.5).abs() < 1e-4);
}

#[test]
fn test_multi_cut_door_opening() {
    let mut scene = Scene::new();
    // Стена 4x3x0.2
    let ent = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    scene.add_entity(ent.clone(), false);

    // Вырезаем прямоугольный проём от (-0.5, 0.0) до (0.5, 2.0)
    let p1 = Vec3::new(-0.5, 0.0, 0.0);
    let p2 = Vec3::new(0.5, 2.0, 0.0);
    let (added, removed) = perform_multi_cut_ex(&mut scene, p1, p2, Vec3::Z, &[ent]);

    assert_eq!(removed.len(), 1);
    // Проём внутри стены делит её на фрагменты (слева, справа, сверху)
    assert!(added.len() >= 3);
}

#[test]
fn test_room_geometry_creation() {
    let mut scene = Scene::new();
    let center = Vec3::new(0.0, 1.5, 0.0);
    let size = Vec3::new(4.0, 3.0, 4.0);
    let thick = 0.1;

    let room_ents = create_room_geometry(
        &mut scene,
        center,
        size,
        thick,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );

    // Полная комната состоит ровно из 6 кубоидов (пол, потолок, 4 стены)
    assert_eq!(room_ents.len(), 6);
    assert_eq!(scene.entities.len(), 6);
}

#[test]
fn test_find_connected_entities() {
    let mut scene = Scene::new();
    // Две соприкасающиеся стены
    let wall1 = Entity::new(Vec3::new(1.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 0.2));
    let wall2 = Entity::new(Vec3::new(3.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 0.2));
    // Отдельно стоящий блок вдалеке
    let wall_isolated = Entity::new(Vec3::new(20.0, 1.0, 0.0), Vec3::splat(1.0));

    let uid1 = wall1.uid.clone();
    let uid2 = wall2.uid.clone();

    scene.add_entity(wall1, false);
    scene.add_entity(wall2, false);
    scene.add_entity(wall_isolated, false);

    let connected = scene.find_connected_entities(&uid1);
    assert_eq!(connected.len(), 2);
    assert!(connected.iter().any(|e| e.uid == uid1));
    assert!(connected.iter().any(|e| e.uid == uid2));
}

#[test]
fn test_strip_segments_corners_clean_junction() {
    let points = vec![
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(4.0, 0.0, 0.0),
        Vec3::new(4.0, 0.0, 3.0),
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::new(0.0, 0.0, 0.0),
    ];
    let thick = 0.1;
    let height = 2.5;
    let segments = build_strip_segments(&points, Vec3::Y, height, thick);
    assert_eq!(segments.len(), 4, "A closed rectangle of 4 vertices must produce 4 wall segments");

    // Все сегменты должны находиться строго в пределах внешнего периметра без вылетов
    let half_t = thick * 0.5;
    let min_x = 0.0 - half_t;
    let max_x = 4.0 + half_t;
    let min_z = 0.0 - half_t;
    let max_z = 3.0 + half_t;

    for (center, size) in &segments {
        let seg_min = *center - *size * 0.5;
        let seg_max = *center + *size * 0.5;
        assert!(seg_min.x >= min_x - 1e-4);
        assert!(seg_max.x <= max_x + 1e-4);
        assert!(seg_min.z >= min_z - 1e-4);
        assert!(seg_max.z <= max_z + 1e-4);
        assert!((size.y - height).abs() < 1e-4);
    }
}

#[test]
fn test_strip_closure_and_merging() {
    let mut scene = Scene::new();
    // Замкнутый квадратный контур из 4 вершин (5 точек с возвратом в начало)
    let points = vec![
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(3.0, 0.0, 0.0),
        Vec3::new(3.0, 0.0, 3.0),
        Vec3::new(0.0, 0.0, 3.0),
        Vec3::new(0.0, 0.0, 0.0),
    ];

    let created = finalize_strip(
        &mut scene,
        &points,
        Vec3::Y,
        2.0,
        0.1,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );

    assert!(!created.is_empty());
    // Сегменты построены и добавлены в сцену
    assert_eq!(scene.entities.len(), created.len());
}

#[test]
fn test_sliding_door_quadrant_direction_and_animation() {
    let mut scene = Scene::new();
    // Дверь 1.0м по X (ширина), 2.1м по Y (высота), 0.1м по Z (толщина)
    let mut door = Entity::new(Vec3::new(0.0, 1.05, 0.0), Vec3::new(1.0, 2.1, 0.1));
    door.door_type = anterio::scene::DoorType::Slide;
    door.is_door = true;

    // 1. Тест квадрантов (сдвиг на 90% размера полотна):
    // Наведение на правую половину (+X = 0.3) должно задать направление сдвига Вправо (+X) на 0.9м
    let (u_dir_right, disp_right) = DoorManager::get_slide_direction_info(&door, Vec3::new(0.3, 1.05, 0.05));
    assert_eq!(u_dir_right, Vec3::X);
    assert!((disp_right.x - 0.9).abs() < 1e-4);

    // Наведение на левую половину (-X = -0.3) должно задать сдвиг Влево (-X) на -0.9м
    let (u_dir_left, disp_left) = DoorManager::get_slide_direction_info(&door, Vec3::new(-0.3, 1.05, 0.05));
    assert_eq!(u_dir_left, Vec3::NEG_X);
    assert!((disp_left.x - -0.9).abs() < 1e-4);

    // Наведение в верхнюю зону (+Y = 1.8) должно задать сдвиг Вверх (+Y, роллеты/ворота) на 1.89м (90% от 2.1)
    let (u_dir_up, disp_up) = DoorManager::get_slide_direction_info(&door, Vec3::new(0.0, 1.8, 0.05));
    assert_eq!(u_dir_up, Vec3::Y);
    assert!((disp_up.y - 1.89).abs() < 1e-4);

    // 2. Тест анимации сдвига:
    door.slide_dir = u_dir_right.to_array();
    let uid = door.uid.clone();
    scene.add_entity(door, false);

    let mut door_manager = DoorManager::new();
    door_manager.trigger_door_animation_with_smoothness(&mut scene, &uid, 0.8);
    assert_eq!(door_manager.door_animations.len(), 1);

    // Обновляем анимацию на несколько шагов вперед до завершения
    for _ in 0..10 {
        let _ = door_manager.update(&mut scene, 0.05);
    }

    // Дверь завершила анимацию: её центр сместился на 0.9м вправо (90%), статус door_open = true
    let updated_door = scene.get_entity_by_uid(&uid).unwrap();
    assert!(!updated_door.is_animating);
    assert!(updated_door.door_open);
    assert!((updated_door.pos.x - 0.9).abs() < 0.02);

    // Повторный клик закрывает дверь обратно на исходную позицию (X = 0.0)
    door_manager.trigger_door_animation_with_smoothness(&mut scene, &uid, 0.8);
    for _ in 0..10 {
        let _ = door_manager.update(&mut scene, 0.05);
    }
    let closed_door = scene.get_entity_by_uid(&uid).unwrap();
    assert!(!closed_door.door_open);
    assert!((closed_door.pos.x - 0.0).abs() < 0.02);
}

#[test]
fn test_compound_door_with_handle_and_window() {
    let mut scene = Scene::new();
    let gid = "compound-door-group".to_string();

    // 1. Маленькая ручка (объем 0.05 * 0.1 * 0.05 = 0.00025)
    let mut handle = Entity::new(Vec3::new(0.4, 1.0, 0.08), Vec3::new(0.05, 0.1, 0.05));
    handle.group_id = Some(gid.clone());

    // 2. Дверное полотно (объем 1.0 * 2.1 * 0.1 = 0.21)
    let mut slab = Entity::new(Vec3::new(0.0, 1.05, 0.0), Vec3::new(1.0, 2.1, 0.1));
    slab.group_id = Some(gid.clone());
    slab.is_door = true;
    slab.door_type = anterio::scene::DoorType::Slide;
    slab.slide_dir = [1.0, 0.0, 0.0]; // Сдвиг вправо

    // 3. Стеклянная вставка (объем 0.4 * 0.8 * 0.05 = 0.016)
    let mut glass = Entity::new(Vec3::new(-0.2, 1.4, 0.0), Vec3::new(0.4, 0.8, 0.05));
    glass.group_id = Some(gid.clone());

    let handle_uid = handle.uid.clone();
    let slab_uid = slab.uid.clone();
    let glass_uid = glass.uid.clone();

    // Добавляем ручку ПЕРВОЙ, чтобы проверить, что система не выберет её мастером по ошибке
    scene.add_entity(handle, false);
    scene.add_entity(slab, false);
    scene.add_entity(glass, false);

    let mut door_manager = DoorManager::new();
    // Кликаем по ручке!
    door_manager.trigger_door_animation_with_smoothness(&mut scene, &handle_uid, 0.8);

    // Должны анимироваться все 3 элемента составной двери
    assert_eq!(door_manager.door_animations.len(), 3);

    // Обновляем анимацию до завершения
    for _ in 0..10 {
        let _ = door_manager.update(&mut scene, 0.05);
    }

    // Проверяем, что ВСЕ три объекта сдвинулись на 0.9м вправо (90% ширины полотна)
    let moved_slab = scene.get_entity_by_uid(&slab_uid).unwrap();
    let moved_handle = scene.get_entity_by_uid(&handle_uid).unwrap();
    let moved_glass = scene.get_entity_by_uid(&glass_uid).unwrap();

    assert!((moved_slab.pos.x - 0.9).abs() < 0.02);
    assert!((moved_handle.pos.x - 1.3).abs() < 0.02); // 0.4 + 0.9 = 1.3
    assert!((moved_glass.pos.x - 0.7).abs() < 0.02);  // -0.2 + 0.9 = 0.7
}

#[test]
fn test_double_sliding_doors_synchronized() {
    let mut scene = Scene::new();
    let gid = "double-doors-group".to_string();

    // Левая створка двери (сдвиг влево: -X)
    let mut left_door = Entity::new(Vec3::new(-0.5, 1.05, 0.0), Vec3::new(1.0, 2.1, 0.1));
    left_door.group_id = Some(gid.clone());
    left_door.is_door = true;
    left_door.door_type = anterio::scene::DoorType::Slide;
    left_door.slide_dir = [-1.0, 0.0, 0.0];

    // Ручка левой створки
    let mut left_handle = Entity::new(Vec3::new(-0.1, 1.0, 0.08), Vec3::new(0.05, 0.1, 0.05));
    left_handle.group_id = Some(gid.clone());

    // Правая створка двери (сдвиг вправо: +X)
    let mut right_door = Entity::new(Vec3::new(0.5, 1.05, 0.0), Vec3::new(1.0, 2.1, 0.1));
    right_door.group_id = Some(gid.clone());
    right_door.is_door = true;
    right_door.door_type = anterio::scene::DoorType::Slide;
    right_door.slide_dir = [1.0, 0.0, 0.0];

    // Ручка правой створки
    let mut right_handle = Entity::new(Vec3::new(0.1, 1.0, 0.08), Vec3::new(0.05, 0.1, 0.05));
    right_handle.group_id = Some(gid.clone());

    let left_uid = left_door.uid.clone();
    let right_uid = right_door.uid.clone();
    let left_h_uid = left_handle.uid.clone();
    let right_h_uid = right_handle.uid.clone();

    scene.add_entity(left_door, false);
    scene.add_entity(left_handle, false);
    scene.add_entity(right_door, false);
    scene.add_entity(right_handle, false);

    let mut door_manager = DoorManager::new();
    // Кликаем по левой двери!
    door_manager.trigger_door_animation_with_smoothness(&mut scene, &left_uid, 0.8);

    // Должны синхронно анимироваться ВСЕ 4 объекта обеих створок
    assert_eq!(door_manager.door_animations.len(), 4);

    // Обновляем до завершения
    for _ in 0..10 {
        let _ = door_manager.update(&mut scene, 0.05);
    }

    // Проверяем (90% от 1.0м = 0.9м):
    // Левая створка уехала на 0.9м влево (-0.5 - 0.9 = -1.4)
    let m_left = scene.get_entity_by_uid(&left_uid).unwrap();
    let m_left_h = scene.get_entity_by_uid(&left_h_uid).unwrap();
    assert!((m_left.pos.x - -1.4).abs() < 0.02);
    assert!((m_left_h.pos.x - -1.0).abs() < 0.02);

    // Правая створка уехала на 0.9м вправо (0.5 + 0.9 = 1.4)
    let m_right = scene.get_entity_by_uid(&right_uid).unwrap();
    let m_right_h = scene.get_entity_by_uid(&right_h_uid).unwrap();
    assert!((m_right.pos.x - 1.4).abs() < 0.02);
    assert!((m_right_h.pos.x - 1.0).abs() < 0.02);
}

#[test]
fn test_undo_merge_and_separate_transactions() {
    let mut scene = Scene::new();
    let ent = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::splat(1.0));
    let uid = ent.uid.clone();
    scene.add_entity(ent, false);

    let s0 = scene.entities[0].to_snapshot();
    scene.entities[0].pos.x = 1.0;
    let s1 = scene.entities[0].to_snapshot();

    let mut before1 = std::collections::HashMap::new();
    before1.insert(uid.clone(), s0.clone());
    let mut after1 = std::collections::HashMap::new();
    after1.insert(uid.clone(), s1.clone());
    scene.push_modification(&before1, &after1);

    // Слияние повторного сдвига той же сущности
    scene.entities[0].pos.x = 2.0;
    let s2 = scene.entities[0].to_snapshot();
    let mut after2 = std::collections::HashMap::new();
    after2.insert(uid.clone(), s2.clone());
    assert!(scene.undo_stack.merge_last_modification(&after2));
    assert_eq!(scene.undo_stack.undo_stack.len(), 1);

    // Новая отдельная модификация без merge остаётся отдельным шагом Undo
    scene.entities[0].scale.y = 3.0;
    let s3 = scene.entities[0].to_snapshot();
    let mut before3 = std::collections::HashMap::new();
    before3.insert(uid.clone(), s2);
    let mut after3 = std::collections::HashMap::new();
    after3.insert(uid.clone(), s3);
    scene.push_modification(&before3, &after3);
    assert_eq!(scene.undo_stack.undo_stack.len(), 2);

    // Первый Undo откатывает только scale.y обратно к 1.0, сохраняя pos.x = 2.0
    scene.undo();
    assert!((scene.entities[0].scale.y - 1.0).abs() < 1e-4);
    assert!((scene.entities[0].pos.x - 2.0).abs() < 1e-4);

    // Второй Undo откатывает pos.x к 0.0
    scene.undo();
    assert!((scene.entities[0].pos.x - 0.0).abs() < 1e-4);
}

#[test]
fn test_multi_cut_through_connected_layers_and_hole_protection() {
    let mut scene = Scene::new();
    // Две соприкасающиеся параллельные стены (бутерброд толщиной 0.2 + 0.2)
    let w1 = Entity::new(Vec3::new(0.0, 1.5, -0.1), Vec3::new(4.0, 3.0, 0.2));
    let w2 = Entity::new(Vec3::new(0.0, 1.5, 0.1), Vec3::new(4.0, 3.0, 0.2));
    let w1_uid = w1.uid.clone();

    // Дыра в полу: при передаче в perform_multi_cut она не должна превращаться в твердые стены
    let mut hole = Entity::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 0.05, 2.0));
    hole.is_hole = true;
    let hole_uid = hole.uid.clone();

    scene.add_entity(w1, false);
    scene.add_entity(w2, false);
    scene.add_entity(hole.clone(), false);

    let mut targets = scene.find_connected_entities(&w1_uid);
    targets.push(hole);

    let (added, removed) = perform_multi_cut_ex(
        &mut scene,
        Vec3::new(-0.5, 0.5, 0.2),
        Vec3::new(0.5, 2.0, 0.2),
        Vec3::Z,
        &targets,
    );

    assert_eq!(removed.len(), 2, "Both connected walls must be cut through");
    assert!(added.len() >= 6, "Both walls should split around opening");
    // Дыра осталась нетронутой с флагом is_hole = true
    let hole_after = scene.get_entity_by_uid(&hole_uid).unwrap();
    assert!(hole_after.is_hole);
}

#[test]
fn test_slice_preserves_hole_flag() {
    let mut scene = Scene::new();
    let mut hole = Entity::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 0.05, 2.0));
    hole.is_hole = true;
    scene.add_entity(hole.clone(), false);

    let (added, removed) = perform_slice_ex(&mut scene, Vec3::ZERO, Vec3::X, &[hole]);
    assert_eq!(removed.len(), 1);
    assert_eq!(added.len(), 2);
    assert!(scene.entities.iter().all(|e| e.is_hole));
}

#[test]
fn test_selection_only_cut_slice_cube_and_alt_cut_all() {
    let mut scene = Scene::new();
    // Выделенная стенка A (x in [-2..2], z = -1) и невыделенная стенка B (x in [-2..2], z = 0)
    let wall_a = Entity::new(Vec3::new(0.0, 1.5, -1.0), Vec3::new(4.0, 3.0, 0.2));
    let wall_b = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
    let a_uid = wall_a.uid.clone();
    let b_uid = wall_b.uid.clone();

    scene.add_entity(wall_a.clone(), false);
    scene.add_entity(wall_b.clone(), false);

    // 1. SLICE с передачей только выделенной A, прицеливаясь по точке на B (z = 0.0):
    // B остаётся нетронутой, а A разрезается пополам!
    let (slice_added, slice_removed) = perform_slice_ex(&mut scene, Vec3::new(0.0, 1.5, 0.0), Vec3::X, &[wall_a]);
    assert_eq!(slice_removed.len(), 1);
    assert_eq!(slice_removed[0].uid, a_uid);
    assert_eq!(slice_added.len(), 2);
    assert!(slice_added.iter().all(|(_, p)| p == &a_uid));
    assert!(scene.get_entity_by_uid(&b_uid).is_some(), "Unselected wall B must remain intact on SLICE");

    // 2. MULTI-CUT по выделенным половинкам A (целясь по B): B остаётся целой!
    let selected_a_parts: Vec<Entity> = slice_added.into_iter().map(|(e, _)| e).collect();
    let (cut_added, cut_removed) = perform_multi_cut_ex(
        &mut scene,
        Vec3::new(-1.0, 0.5, 0.1),
        Vec3::new(1.0, 2.0, 0.1),
        Vec3::Z,
        &selected_a_parts,
    );
    assert_eq!(cut_removed.len(), 2);
    assert!(!cut_added.is_empty());
    assert!(scene.get_entity_by_uid(&b_uid).is_some(), "Unselected wall B must remain intact on CUT");

    // 3. CUBE без фильтра (как с Alt при наличии выделения): режутся все задетые объекты,
    // и у каждого осколка сохраняется точный parent_uid для корректного обновления выделения
    let (cube_added, cube_removed) = perform_cube_cut_ex_oriented(
        &mut scene,
        Vec3::new(1.5, 1.5, -0.5),
        Vec3::splat(1.4),
        glam::Quat::IDENTITY,
        None,
    );
    assert!(cube_removed.iter().any(|r| r.uid == b_uid), "Alt-mode cube cut must also cut wall B");
    assert!(cube_added.iter().any(|(_, p)| p == &b_uid));
}

#[test]
fn test_sliding_door_zero_zfighting_same_thickness_static_and_animated() {
    use anterio::render::TextureManager;
    use anterio::scene::{ChunkMeshBuilder, DoorType};

    let mut scene = Scene::new();
    // Составная стена справа (x in [1.0..4.0], толщина Z=0.20), разбитая на 2 невысоких сегмента,
    // каждый из которых по площади меньше самой двери (проверка приоритета стена > дверь!)
    let wall_bot = Entity::new(Vec3::new(2.5, 0.55, 0.0), Vec3::new(3.0, 1.1, 0.20));
    let wall_top = Entity::new(Vec3::new(2.5, 1.65, 0.0), Vec3::new(3.0, 1.1, 0.20));
    // Дверь в проеме (x in [-1.0..+1.0], толщина Z=0.20, совпадает с плоскостью стены!)
    let mut door = Entity::new(Vec3::new(0.0, 1.1, 0.0), Vec3::new(2.0, 2.2, 0.20));
    door.is_door = true;
    door.door_type = DoorType::Slide;
    door.slide_dir = [1.0, 0.0, 0.0];
    let door_uid = door.uid.clone();

    scene.add_entity(wall_bot, false);
    scene.add_entity(wall_top, false);
    scene.add_entity(door, false);

    let mut tex_mgr = TextureManager::new();

    // 1. В закрытом положении (в проёме, за пределами стен) обе лицевые грани +Z/-Z двери присутствуют полностью (от -1.0 до +1.0)
    let door_slice = std::slice::from_ref(scene.get_entity_by_uid(&door_uid).unwrap());
    let closed_batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        door_slice,
        door_slice,
        &mut tex_mgr,
        &anterio::render::LightmapLayout::empty(),
    );
    let closed_front_max_x = closed_batches
        .values()
        .flat_map(|(verts, _)| verts.iter())
        .filter(|v| v.normal[2] > 0.9)
        .map(|v| v.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!((closed_front_max_x - 1.0).abs() < 1e-4);

    // 2. Анимация: дверь уехала на 50% (сдвиг на +0.9м -> x in [-0.1..+1.9], зашла внутрь стены x >= 1.0)
    let mut door_mgr = DoorManager::new();
    door_mgr.trigger_door_animation_with_smoothness(&mut scene, &door_uid, 0.0);
    let _ = door_mgr.update(&mut scene, 0.145); // ~50% прогресса

    let anim_batches = door_mgr.generate_animating_door_vertices_with_bounds(&scene, &mut tex_mgr);
    let anim_front_max_x = anim_batches
        .values()
        .flat_map(|(verts, _, _)| verts.iter())
        .filter(|v| v.normal[2] > 0.9)
        .map(|v| v.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        anim_front_max_x <= 1.0005,
        "Animating sliding door leaked past wall edge x=1.0 into Z-fighting! max_x={}",
        anim_front_max_x
    );

    // 3. После завершения анимации (90% двери внутри стены -> x in [0.8..2.8]):
    // статический чанк должен обрезать лицевые/задние грани двери по x = 1.0!
    for _ in 0..10 {
        let _ = door_mgr.update(&mut scene, 0.05);
    }
    let open_door = scene.get_entity_by_uid(&door_uid).unwrap().clone();
    assert!(open_door.door_open && !open_door.is_animating);

    let static_door_batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &[open_door],
        &scene.entities,
        &mut tex_mgr,
        &anterio::render::LightmapLayout::empty(),
    );
    let static_front_max_x = static_door_batches
        .values()
        .flat_map(|(verts, _)| verts.iter())
        .filter(|v| v.normal[2] > 0.9)
        .map(|v| v.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        static_front_max_x <= 1.0005,
        "Static open sliding door overlapped wall face at x > 1.0! max_x={}",
        static_front_max_x
    );
}

#[test]
fn test_transparent_room_zero_coplanar_zfighting() {
    use anterio::render::TextureManager;
    use anterio::scene::ChunkMeshBuilder;

    let mut scene = Scene::new();
    let _room = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(4.0, 3.0, 4.0),
        0.1,
        [0.3, 0.7, 1.0, 0.45, 0.0, 0.2], // Все 6 стен полупрозрачные
        None,
        false,
        1.0,
        0.0,
    );

    let mut tex_mgr = TextureManager::new();
    let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &scene.entities,
        &scene.entities,
        &mut tex_mgr,
        &anterio::render::LightmapLayout::empty(),
    );
    let trans_verts: Vec<_> = batches
        .iter()
        .filter(|(k, _)| k.2) // is_transparent == true
        .flat_map(|(_, (v, _))| v.iter())
        .collect();

    // На каждой из 6 внешних плоскостей комнаты (z=-2, z=+2, x=-2, x=+2, y=0, y=3)
    // после вычитания торцов соседних плит должно остаться ровно по 1 грани (6 вершин = 2 треугольника)!
    let count_on_plane = |axis: usize, val: f32, norm_ax: usize, norm_sgn: f32| -> usize {
        trans_verts
            .chunks_exact(3)
            .filter(|tri| {
                tri[0].normal[norm_ax] * norm_sgn > 0.9
                    && (tri[0].pos[axis] - val).abs() < 1e-4
            })
            .count()
    };

    assert_eq!(count_on_plane(2, -2.0, 2, -1.0), 2, "Duplicate faces on -Z exterior of transparent room!");
    assert_eq!(count_on_plane(2, 2.0, 2, 1.0), 2, "Duplicate faces on +Z exterior of transparent room!");
    assert_eq!(count_on_plane(0, -2.0, 0, -1.0), 2, "Duplicate faces on -X exterior of transparent room!");
    assert_eq!(count_on_plane(0, 2.0, 0, 1.0), 2, "Duplicate faces on +X exterior of transparent room!");
    assert_eq!(count_on_plane(1, 0.0, 1, -1.0), 2, "Duplicate faces on -Y exterior of transparent room!");
    assert_eq!(count_on_plane(1, 3.0, 1, 1.0), 2, "Duplicate faces on +Y exterior of transparent room!");
}

#[test]
fn test_opaque_and_transparent_door_inside_glass_or_opaque_wall() {
    use anterio::render::TextureManager;
    use anterio::scene::{ChunkMeshBuilder, DoorType};

    let mut tex_mgr = TextureManager::new();

    // 1. Непрозрачная дверь внутри полупрозрачной стеклянной стены той же толщины:
    // дверь НЕ вырезается (должна быть видна сквозь стекло), но её перекрытая грань утоплена внутрь (-0.002 м)!
    let mut scene1 = Scene::new();
    let mut glass_wall = Entity::new(Vec3::new(1.5, 1.1, 0.0), Vec3::new(3.0, 2.2, 0.10));
    glass_wall.faces_colors = [[0.2, 0.8, 1.0, 0.45, 0.0, 0.5]; 6];
    let mut solid_door = Entity::new(Vec3::new(0.8, 1.1, 0.0), Vec3::new(1.2, 2.2, 0.10));
    solid_door.is_door = true;
    solid_door.door_type = DoorType::Slide;
    solid_door.door_open = true;
    let d1_uid = solid_door.uid.clone();

    scene1.add_entity(glass_wall, false);
    scene1.add_entity(solid_door, false);

    let door_b1 = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        std::slice::from_ref(scene1.get_entity_by_uid(&d1_uid).unwrap()),
        &scene1.entities,
        &mut tex_mgr,
        &anterio::render::LightmapLayout::empty(),
    );
    let front_z_under_glass: Vec<f32> = door_b1
        .values()
        .flat_map(|(verts, _)| verts.iter())
        .filter(|v| v.normal[2] > 0.9 && v.pos[0] > 0.25)
        .map(|v| v.pos[2])
        .collect();
    assert!(!front_z_under_glass.is_empty(), "Opaque door behind glass wall must remain visible!");
    assert!(
        front_z_under_glass.iter().all(|&z| (z - 0.048).abs() < 1e-4),
        "Opaque door behind glass wall must be recessed to 0.048 to avoid Z-fighting! got {:?}",
        front_z_under_glass
    );

    // 2. Полупрозрачная стеклянная дверь внутри непрозрачной стены той же толщины:
    // перекрытая стеной часть двери полностью вырезана (не мерцает и не просвечивает!).
    let mut scene2 = Scene::new();
    let solid_wall = Entity::new(Vec3::new(1.5, 1.1, 0.0), Vec3::new(3.0, 2.2, 0.10));
    let mut glass_door = Entity::new(Vec3::new(0.8, 1.1, 0.0), Vec3::new(1.2, 2.2, 0.10));
    glass_door.faces_colors = [[0.2, 0.8, 1.0, 0.45, 0.0, 0.5]; 6];
    glass_door.is_door = true;
    glass_door.door_type = DoorType::Slide;
    glass_door.door_open = true;
    let d2_uid = glass_door.uid.clone();

    scene2.add_entity(solid_wall, false);
    scene2.add_entity(glass_door, false);

    let door_b2 = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        std::slice::from_ref(scene2.get_entity_by_uid(&d2_uid).unwrap()),
        &scene2.entities,
        &mut tex_mgr,
        &anterio::render::LightmapLayout::empty(),
    );
    let max_x_glass = door_b2
        .values()
        .flat_map(|(verts, _)| verts.iter())
        .filter(|v| v.normal[2] > 0.9)
        .map(|v| v.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max_x_glass <= 0.0005,
        "Transparent door hidden in opaque wall leaked past x=0.0! max_x={}",
        max_x_glass
    );
}

#[test]
fn test_animating_swing_and_rotated_room_door_zero_zfighting() {
    use anterio::render::TextureManager;
    use anterio::scene::DoorType;
    use glam::Quat;

    let tri_area = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| -> f32 {
        let va = Vec3::from_array(a);
        let vb = Vec3::from_array(b);
        let vc = Vec3::from_array(c);
        0.5 * (vb - va).cross(vc - va).length()
    };

    // 1. Комната с пересекающимися в углах и у потолка/пола плитами (как при сборке комнаты вручную или перекрытии стен с потолком),
    // объединённая в группу и настроенная как РАСПАШНАЯ дверь!
    let mut scene = Scene::new();
    let gid = "swing-room-group".to_string();
    // Потолок 4x0.2x4 (верхняя плоскость y = 3.0, боковые на ±2.0)
    let mut ceiling = Entity::new(Vec3::new(0.0, 2.9, 0.0), Vec3::new(4.0, 0.2, 4.0));
    ceiling.group_id = Some(gid.clone());
    ceiling.is_door = true;
    ceiling.door_type = DoorType::Swing;
    ceiling.hinge_edge = 7;

    // Пол 4x0.2x4 (нижняя плоскость y = 0.0)
    let mut floor = Entity::new(Vec3::new(0.0, 0.1, 0.0), Vec3::new(4.0, 0.2, 4.0));
    floor.group_id = Some(gid.clone());
    floor.is_door = true;

    // 4 стены полной высоты 3.0м (пересекаются с потолком на y=3.0 и с полом на y=0.0!)
    let mut w_front = Entity::new(Vec3::new(0.0, 1.5, 1.9), Vec3::new(4.0, 3.0, 0.2));
    w_front.group_id = Some(gid.clone());
    w_front.is_door = true;
    let mut w_back = Entity::new(Vec3::new(0.0, 1.5, -1.9), Vec3::new(4.0, 3.0, 0.2));
    w_back.group_id = Some(gid.clone());
    w_back.is_door = true;
    let mut w_left = Entity::new(Vec3::new(-1.9, 1.5, 0.0), Vec3::new(0.2, 3.0, 4.0));
    w_left.group_id = Some(gid.clone());
    w_left.is_door = true;
    let mut w_right = Entity::new(Vec3::new(1.9, 1.5, 0.0), Vec3::new(0.2, 3.0, 4.0));
    w_right.group_id = Some(gid.clone());
    w_right.is_door = true;

    // Стеклянная вставка вплотную с рамой (Z-fighting проверка для прозрачной детали внутри двери)
    let mut glass_pane = Entity::new(Vec3::new(0.0, 1.5, 1.9), Vec3::new(1.0, 1.2, 0.2));
    glass_pane.faces_colors = [[0.2, 0.7, 1.0, 0.45, 0.0, 0.3]; 6];
    glass_pane.group_id = Some(gid.clone());
    glass_pane.is_door = true;

    let master_uid = ceiling.uid.clone();
    scene.add_entity(ceiling, false);
    scene.add_entity(floor, false);
    scene.add_entity(w_front, false);
    scene.add_entity(w_back, false);
    scene.add_entity(w_left, false);
    scene.add_entity(w_right, false);
    scene.add_entity(glass_pane, false);

    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut scene, &master_uid, 0.0);
    let mut tex_mgr = TextureManager::new();

    // Проверяем на 3 промежуточных углах (~25°, ~45°, ~70°)
    for step_dt in [0.13f32, 0.11, 0.12] {
        let finished = dm.update(&mut scene, step_dt);
        assert!(!finished);
        let anim = &dm.door_animations[0];
        let rot_q = Quat::from_axis_angle(anim.axis, anim.current_angle.to_radians());
        let top_n = (rot_q * Vec3::Y).normalize();
        let right_n = (rot_q * Vec3::X).normalize();

        let batches = dm.generate_animating_door_vertices_with_bounds(&scene, &mut tex_mgr);
        let all_verts: Vec<_> = batches.values().flat_map(|(v, _, _)| v.iter()).collect();

        // Суммарная площадь треугольников на верхней плоскости потолка (локальная +Y) должна быть ровно 16.0 м²
        // (если бы торцы 4 стен не вырезались во время анимации, площадь была бы 16.0 + ~3.04 = 19.04 м²!)
        let mut top_area = 0.0f32;
        let mut right_area = 0.0f32;
        for tri in all_verts.chunks_exact(3) {
            let n = Vec3::from_array(tri[0].normal);
            if n.dot(top_n) > 0.99 {
                let d_from_center = (Vec3::from_array(tri[0].pos) - (anim.pivot + rot_q * (Vec3::new(0.0, 2.9, 0.0) - anim.pivot))).dot(top_n);
                if (d_from_center - 0.1).abs() < 0.005 {
                    top_area += tri_area(tri[0].pos, tri[1].pos, tri[2].pos);
                }
            }
            if n.dot(right_n) > 0.99 {
                let d_from_center = (Vec3::from_array(tri[0].pos) - (anim.pivot + rot_q * (Vec3::new(1.9, 1.5, 0.0) - anim.pivot))).dot(right_n);
                if (d_from_center - 0.1).abs() < 0.005 {
                    right_area += tri_area(tri[0].pos, tri[1].pos, tri[2].pos);
                }
            }
        }
        assert!(
            (top_area - 16.0).abs() < 0.05,
            "Swinging room-door at angle {:.1}° has Z-fighting overlapping faces on top ceiling! area={}",
            anim.current_angle,
            top_area
        );
        assert!(
            (right_area - 12.0).abs() < 0.05,
            "Swinging room-door at angle {:.1}° has Z-fighting overlapping faces on right wall! area={}",
            anim.current_angle,
            right_area
        );
    }

    // 2. Повёрнутая под 37° комната-дверь (как сдвижная, так и распашная): ни одного наложения торцов в анимации!
    let mut rot_scene = Scene::new();
    let q37 = Quat::from_rotation_y(37.0f32.to_radians());
    let rot_gid = "rot37-room-door".to_string();
    let mut r_ceil = Entity::new(Vec3::ZERO, Vec3::new(4.0, 0.2, 4.0));
    r_ceil.pos = Vec3::new(0.0, 2.9, 0.0);
    r_ceil.scale = Vec3::new(4.0, 0.2, 4.0);
    r_ceil.set_rot_quat(q37);
    r_ceil.group_id = Some(rot_gid.clone());
    r_ceil.is_door = true;
    r_ceil.door_type = DoorType::Slide;
    r_ceil.slide_dir = (q37 * Vec3::X).to_array();

    let mut r_wall = Entity::new(Vec3::ZERO, Vec3::new(4.0, 3.0, 0.2));
    r_wall.pos = q37 * Vec3::new(0.0, 1.5, 1.9);
    r_wall.scale = Vec3::new(4.0, 3.0, 0.2);
    r_wall.set_rot_quat(q37);
    r_wall.group_id = Some(rot_gid);
    r_wall.is_door = true;

    let r_master_uid = r_ceil.uid.clone();
    rot_scene.add_entity(r_ceil, false);
    rot_scene.add_entity(r_wall, false);

    let mut dm_rot = DoorManager::new();
    dm_rot.trigger_door_animation_with_smoothness(&mut rot_scene, &r_master_uid, 0.0);
    let _ = dm_rot.update(&mut rot_scene, 0.15);
    let rot_batches = dm_rot.generate_animating_door_vertices_with_bounds(&rot_scene, &mut tex_mgr);
    let rot_verts: Vec<_> = rot_batches.values().flat_map(|(v, _, _)| v.iter()).collect();
    let top_37_area: f32 = rot_verts
        .chunks_exact(3)
        .filter(|tri| tri[0].normal[1] > 0.99 && (tri[0].pos[1] - 3.0).abs() < 0.005)
        .map(|tri| tri_area(tri[0].pos, tri[1].pos, tri[2].pos))
        .sum();
    assert!(
        (top_37_area - 16.0).abs() < 0.05,
        "37-deg rotated sliding room-door must suppress top wall/ceiling overlap! area={}",
        top_37_area
    );
}