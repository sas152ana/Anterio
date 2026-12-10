use anterio::app::{
    compute_cut_plane_cursor, compute_paste_move_delta, compute_resize_axis,
    compute_resize_axis_oriented, compute_smart_cursor_point_ex,
    compute_view_aligned_face_normal, dominant_axis_from_normal, raycast_surface_or_ground,
};
use anterio::controls::{ActionId, ControlsConfig, CTX_ADVENTURE};
use anterio::math::{snap_bounds_to_grid_3d, Ray};
use anterio::render::{apply_glass_filter_physical, BakedTextureSample, LightmapBaker, LIGHTMAP_ATLAS_SIZE};
use anterio::scene::{Entity, Scene};
use anterio::tools::{create_room_geometry, create_wall};
use glam::Vec3;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use winit::keyboard::KeyCode;

#[test]
fn test_left_and_right_shift_separation() {
    let cfg = ControlsConfig::default();
    let mut keys = HashSet::new();
    assert!(!cfg.is_movement_held(ActionId::MoveDownCrouch, CTX_ADVENTURE, &keys, false, false, false));
    assert!(!cfg.is_modifier_held(ActionId::ModLargeStep, &keys));

    // Только правый Shift: НЕ опускает / НЕ приседает, но работает как модификатор
    keys.insert(KeyCode::ShiftRight);
    assert!(!cfg.is_movement_held(ActionId::MoveDownCrouch, CTX_ADVENTURE, &keys, false, true, false));
    assert!(cfg.is_modifier_held(ActionId::ModLargeStep, &keys));

    // Только левый Shift: и опускает / приседает, и работает как модификатор
    keys.clear();
    keys.insert(KeyCode::ShiftLeft);
    assert!(cfg.is_movement_held(ActionId::MoveDownCrouch, CTX_ADVENTURE, &keys, false, true, false));
    assert!(cfg.is_modifier_held(ActionId::ModLargeStep, &keys));
}

#[test]
fn test_smart_cursor_and_wall_room_sit_on_top_of_surface() {
    let mut scene = Scene::new();
    // Платформа с высотой 0.04 м (не кратной шагу сетки 0.1 м), как стартовая площадка в scene.json
    let platform = Entity::new(Vec3::new(0.0, 0.02, 0.0), Vec3::new(8.0, 0.04, 8.0));
    scene.add_entity(platform, false);

    // Смотрим сверху вниз на центр платформы (0, 0.04, 0)
    let ray1 = Ray::new(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y);
    let start_opt = compute_smart_cursor_point_ex(&scene, &ray1, None, 1, 0.1, false, false);
    assert!(start_opt.is_some());
    let start = start_opt.unwrap();
    assert!(
        (start.y - 0.04).abs() < 1e-4,
        "Start point sank into 0.04m platform! y={}",
        start.y
    );

    // Второй клик в плоскости построения при build_start = Some(start) не должен округлить Y вниз до 0.0
    let ray2 = Ray::new(Vec3::new(2.0, 5.0, 2.0), Vec3::NEG_Y);
    let end = compute_smart_cursor_point_ex(&scene, &ray2, Some(start), 1, 0.1, false, false).unwrap();
    assert!(
        (end.y - 0.04).abs() < 1e-4,
        "Second point sank into 0.04m platform! y={}",
        end.y
    );

    // Стена / плита на платформе 0.04 м должна лечь строго сверху [0.04 .. 0.14]
    let wall = create_wall(
        &mut scene,
        start,
        end,
        0.1,
        Some(Vec3::Y),
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    let (w_min, _) = wall.get_aabb();
    assert!(w_min.y >= 0.04 - 1e-4, "Wall bottom went into platform: {}", w_min.y);

    // Комната на глобальной земле y = 0.0 не уходит под землю
    let room = create_room_geometry(
        &mut scene,
        Vec3::new(15.0, 1.5, 0.0),
        Vec3::new(4.0, 3.0, 4.0),
        0.1,
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    for ent in &room {
        let (mn, _) = ent.get_aabb();
        assert!(mn.y >= -1e-4, "Room piece went underground: {}", mn.y);
    }
}

#[test]
fn test_paste_non_multiple_height_lamp_sits_on_surface() {
    // Лампочка высотой 0.35 м (half = 0.175), стоявшая раньше на высоте 1.63 м
    let lamp = Entity::new(Vec3::new(0.0, 1.63, 0.0), Vec3::new(0.35, 0.35, 0.35));
    let snap = lamp.to_snapshot();

    // Вставляем на пол высотой 0.10 м и на платформу высотой 0.04 м
    for surf_y in [0.0f32, 0.04, 0.10, 0.15] {
        let delta = compute_paste_move_delta(
            &[snap.clone()],
            Some((Vec3::new(1.0, surf_y, 1.0), Vec3::Y)),
            Vec3::ZERO,
            0.1,
        );
        let (clean_p, clean_s) =
            snap_bounds_to_grid_3d(Vec3::from_array(snap.pos) + delta, Vec3::from_array(snap.scale), 0.01);
        let new_min_y = clean_p.y - clean_s.y * 0.5;
        assert!(
            new_min_y >= surf_y - 1e-3,
            "Pasted lamp sank into surface y={} (lamp bottom={})",
            surf_y,
            new_min_y
        );
    }
}

#[test]
fn test_beer_lambert_thickness_opacity_and_color_mixing() {
    let white = Vec3::ONE;

    // 1. Толстый полупрозрачный блок гасит свет сильнее тонкого (без искусственного пола 20%)
    let block_col = Vec3::splat(0.85);
    let thin = apply_glass_filter_physical(white, 0.85, block_col, 0.05);
    let thick = apply_glass_filter_physical(white, 0.85, block_col, 2.50);
    assert!(thin.x > thick.x * 10.0, "Thick block must strongly attenuate light: thin={:?}, thick={:?}", thin, thick);
    assert!(thick.x < 0.01, "2.5m 85%-opaque block leaked too much light: {:?}", thick);

    // 2. Желтый + Голубой витраж подряд дают чистый зеленый цвет
    let yellow_lin = Vec3::new(1.0, 0.70, 0.008);
    let cyan_lin = Vec3::new(0.01, 0.52, 1.0);
    let after_yellow = apply_glass_filter_physical(white, 0.48, yellow_lin, 0.06);
    let after_both = apply_glass_filter_physical(after_yellow, 0.48, cyan_lin, 0.06);
    assert!(
        after_both.y > after_both.x * 3.0 && after_both.y > after_both.z * 3.0,
        "Yellow + Cyan stained glass did not produce pure green! got {:?}",
        after_both
    );
}

#[test]
fn test_textured_stained_glass_casts_colored_light_in_lightmap() {
    // Белый пол (приемник света)
    let floor = Entity::new(Vec3::new(0.0, -0.1, 0.0), Vec3::new(4.0, 0.2, 4.0));
    let floor_uid = floor.uid.clone();

    // Белый витраж с красной текстурой над полом
    let mut glass = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(2.0, 0.06, 2.0));
    glass.faces_colors = [[1.0, 1.0, 1.0, 0.50, 0.0, 0.0]; 6];
    glass.faces_textures = [
        Some("red_stained.png".to_string()),
        Some("red_stained.png".to_string()),
        Some("red_stained.png".to_string()),
        Some("red_stained.png".to_string()),
        Some("red_stained.png".to_string()),
        Some("red_stained.png".to_string()),
    ];

    // Белая лампа над витражом
    let mut lamp = Entity::new(Vec3::new(0.0, 3.0, 0.0), Vec3::splat(0.3));
    lamp.faces_colors = [[1.0, 1.0, 1.0, 1.0, 1.0, 0.0]; 6];

    let mut tex_map = HashMap::new();
    let red_sample = Arc::new(BakedTextureSample {
        width: 1,
        height: 1,
        has_alpha: false,
        rgba_srgb: vec![255, 16, 16, 255],
    });
    tex_map.insert("red_stained.png".to_string(), red_sample);

    let payload = LightmapBaker::bake_scene_with_settings(
        &[floor, glass, lamp],
        1,
        &tex_map,
        &anterio::render::BakeSettings::default(),
    );
    let rect = payload.layout.face_rects.get(&(floor_uid, 2)).expect("Top face of floor missing");

    let aw = LIGHTMAP_ATLAS_SIZE as usize;
    let layer_offset = rect.layer as usize * aw * aw * 4;
    let cx = (rect.ax + 1 + rect.inner_w / 2) as usize;
    let cy = (rect.ay + 1 + rect.inner_h / 2) as usize;
    let idx = layer_offset + (cy * aw + cx) * 4;
    let r = payload.direct_rgba[idx];
    let g = payload.direct_rgba[idx + 1];
    let b = payload.direct_rgba[idx + 2];

    assert!(r > g * 3.0 && r > b * 3.0, "Textured red stained glass did not tint light red! rgb=({}, {}, {})", r, g, b);
}

#[test]
fn test_closed_room_sun_sky_and_lamp_isolation_thin_walls() {
    let aw = LIGHTMAP_ATLAS_SIZE as usize;

    for thickness in [0.01f32, 0.10f32] {
        let mut scene = Scene::new();
        // Полностью замкнутая комната (пол, потолок, 4 стены заданной толщины)
        let room_ents = create_room_geometry(
            &mut scene,
            Vec3::new(0.0, 1.5, 0.0),
            Vec3::new(4.0, 3.0, 4.0),
            thickness,
            [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
            None,
            false,
            1.0,
            0.0,
        );

        // Яркая уличная лампа прямо снаружи вплотную к южной стене
        let mut outside_lamp = Entity::new(Vec3::new(0.0, 1.5, 2.5), Vec3::splat(0.3));
        outside_lamp.faces_colors = [[1.0, 0.9, 0.8, 1.0, 1.0, 0.0]; 6];
        scene.add_entity(outside_lamp, false);

        let payload = LightmapBaker::bake_scene_with_settings(
            &scene.entities,
            1,
            &HashMap::new(),
            &anterio::render::BakeSettings::default(),
        );

        // Проверяем все внутренние грани (пол верх +Y=2, потолок низ -Y=3, стены внутрь)
        // Внутренняя сторона южной стены (z = +2 - thickness, смотрит на -Z=5) и северной (z = -2 + thickness, +Z=4),
        // западной (+X=0), восточной (-X=1)
        let floor_ent = &room_ents[0];
        let ceil_ent = &room_ents[1];

        // 1. Пол внутри комнаты: во всех текселях должна быть полная темнота от улицы и неба (0.0)
        let f_rect = payload.layout.face_rects.get(&(floor_ent.uid.clone(), 2)).unwrap();
        let f_base = f_rect.layer as usize * aw * aw * 4;
        for iy in 0..f_rect.inner_h {
            for ix in 0..f_rect.inner_w {
                let idx = f_base + ((f_rect.ay as usize + 1 + iy as usize) * aw + (f_rect.ax as usize + 1 + ix as usize)) * 4;
                assert!(
                    payload.direct_rgba[idx] < 1e-4 && payload.direct_rgba[idx + 1] < 1e-4 && payload.direct_rgba[idx + 2] < 1e-4,
                    "Outside lamp leaked onto floor inside {}m-thick closed room at ({},{}): {:?}",
                    thickness, ix, iy, &payload.direct_rgba[idx..idx + 3]
                );
                assert_eq!(
                    payload.sky_rgba[idx + 3], 0,
                    "Sunlight openness leaked onto floor inside {}m-thick closed room at ({},{})! sky={:?}",
                    thickness, ix, iy, &payload.sky_rgba[idx..idx + 4]
                );
                assert!(
                    payload.sky_rgba[idx] == 0 && payload.sky_rgba[idx + 1] == 0 && payload.sky_rgba[idx + 2] == 0,
                    "Sky ambient leaked onto floor inside {}m-thick closed room at ({},{}): {:?}",
                    thickness, ix, iy, &payload.sky_rgba[idx..idx + 3]
                );
            }
        }

        // 2. Нижняя грань потолка внутри комнаты тоже абсолютно темная
        let c_rect = payload.layout.face_rects.get(&(ceil_ent.uid.clone(), 3)).unwrap();
        let c_base = c_rect.layer as usize * aw * aw * 4;
        for iy in 0..c_rect.inner_h {
            for ix in 0..c_rect.inner_w {
                let idx = c_base + ((c_rect.ay as usize + 1 + iy as usize) * aw + (c_rect.ax as usize + 1 + ix as usize)) * 4;
                assert_eq!(
                    payload.sky_rgba[idx + 3], 0,
                    "Sun/sky leaked onto ceiling inside {}m closed room!", thickness
                );
                assert!(payload.direct_rgba[idx] < 1e-4, "Outside light leaked onto ceiling inside {}m closed room!", thickness);
            }
        }
    }
}

#[test]
fn test_door_blocks_and_admits_baked_light_incrementally() {
    let mut scene = Scene::new();
    let thickness = 0.10f32;
    // Пол и крыша
    let floor = Entity::new(Vec3::new(0.0, 0.05, 0.0), Vec3::new(4.0, thickness, 4.0));
    let floor_uid = floor.uid.clone();
    let ceil = Entity::new(Vec3::new(0.0, 2.95, 0.0), Vec3::new(4.0, thickness, 4.0));
    // Задняя, левая, правая стены
    let w_back = Entity::new(Vec3::new(0.0, 1.5, -1.95), Vec3::new(4.0, 3.0, thickness));
    let w_left = Entity::new(Vec3::new(-1.95, 1.5, 0.0), Vec3::new(thickness, 3.0, 4.0));
    let w_right = Entity::new(Vec3::new(1.95, 1.5, 0.0), Vec3::new(thickness, 3.0, 4.0));
    // Передняя стена с проемом x in [-0.6, +0.6], y in [0.1, 2.2]
    let w_f_left = Entity::new(Vec3::new(-1.3, 1.5, 1.95), Vec3::new(1.4, 3.0, thickness));
    let w_f_right = Entity::new(Vec3::new(1.3, 1.5, 1.95), Vec3::new(1.4, 3.0, thickness));
    let w_f_top = Entity::new(Vec3::new(0.0, 2.6, 1.95), Vec3::new(1.2, 0.8, thickness));

    // Дверь закрывает проем
    let mut door = Entity::new(Vec3::new(0.0, 1.15, 1.95), Vec3::new(1.2, 2.1, thickness));
    door.is_door = true;
    let door_uid = door.uid.clone();

    // Лампа снаружи прямо перед дверью
    let mut lamp = Entity::new(Vec3::new(0.0, 1.5, 2.8), Vec3::splat(0.3));
    lamp.faces_colors = [[1.0, 0.95, 0.9, 1.0, 1.0, 0.0]; 6];

    for e in [floor, ceil, w_back, w_left, w_right, w_f_left, w_f_right, w_f_top, door, lamp] {
        scene.add_entity(e, false);
    }

    let tex_empty = HashMap::new();
    let payload_closed = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &tex_empty,
        &anterio::render::BakeSettings::default(),
    );
    let aw = LIGHTMAP_ATLAS_SIZE as usize;
    let f_rect = payload_closed.layout.face_rects.get(&(floor_uid.clone(), 2)).unwrap();
    let f_base = f_rect.layer as usize * aw * aw * 4;
    let cx = (f_rect.ax + 1 + f_rect.inner_w / 2) as usize;
    let cy = (f_rect.ay + 1 + f_rect.inner_h / 2) as usize;
    let idx = f_base + (cy * aw + cx) * 4;
    let light_closed = payload_closed.direct_rgba[idx];
    assert!(light_closed < 1e-4, "Closed door leaked light into room! got {}", light_closed);

    // Сдвигаем (открываем) дверь в сторону
    if let Some(d) = scene.get_entity_by_uid_mut(&door_uid) {
        d.pos.x = 1.4;
    }
    let focus_c = Vec3::new(0.0, 1.15, 1.95);
    let payload_open = LightmapBaker::rebake_regions_in_subspace(
        &payload_closed,
        &scene.entities,
        0,
        &[(focus_c - Vec3::splat(0.25), focus_c + Vec3::splat(0.25))],
        20.0,
        2,
        &tex_empty,
    );
    let light_open = payload_open.direct_rgba[idx];
    assert!(light_open > 0.05, "Open door did not admit outside light into room! got {}", light_open);
}

#[test]
fn test_shader_optical_and_reflection_uniforms() {
    let frag = anterio::render::build_default_frag_shader();
    assert!(frag.contains("sampler2DArray uLightmapDirect"));
    assert!(frag.contains("sampler2DArray uLightmapSky"));
    assert!(frag.contains("sampler3D uLightProbeTex"));
    assert!(frag.contains("FragTransmittance"));
    assert!(frag.contains("uNumCamMedia"));
    assert!(frag.contains("uCamMedParams"));
    assert!(frag.contains("envSkyFactor"));
    assert!(frag.contains("snellMask"));
    assert!(frag.contains("creativeMinAmb"));
}

#[test]
fn test_lightmap_baker_complex_scene_speed_and_probes() {
    let mut scene = Scene::new();
    // 60 комнат/стен + витражи + лампы
    for i in 0..20 {
        let x = (i as f32 - 10.0) * 5.0;
        let wall = Entity::new(Vec3::new(x, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.2));
        scene.add_entity(wall, false);
        let mut glass = Entity::new(Vec3::new(x, 1.5, 2.0), Vec3::new(2.0, 2.0, 0.06));
        glass.faces_colors = [[0.9, 0.2, 0.2, 0.48, 0.0, 0.8]; 6];
        scene.add_entity(glass, false);
        let mut lamp = Entity::new(Vec3::new(x, 2.5, 1.0), Vec3::splat(0.3));
        lamp.faces_colors = [[1.0, 0.9, 0.7, 1.0, 1.0, 0.0]; 6];
        scene.add_entity(lamp, false);
    }

    let t0 = std::time::Instant::now();
    let payload = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &HashMap::new(),
        &anterio::render::BakeSettings::default(),
    );
    let elapsed_ms = t0.elapsed().as_secs_f32() * 1000.0;

    assert!(payload.layers >= 1);
    assert!(payload.probe_dims[0] >= 4);
    assert!(!payload.probe_rgba.is_empty());
    assert!(
        elapsed_ms < 6000.0,
        "Complex scene bake in debug mode took too long: {:.2} ms",
        elapsed_ms
    );
}

#[test]
fn test_intersecting_wall_and_ceiling_no_light_leak() {
    for t in [0.01f32, 0.02, 0.05, 0.10] {
        let mut scene = Scene::new();
        let floor = Entity::new(Vec3::new(0.0, t * 0.5, 0.0), Vec3::new(4.0, t, 4.0));
        let ceil = Entity::new(Vec3::new(0.0, 3.0 - t * 0.5, 0.0), Vec3::new(4.0, t, 4.0));
        let w_back = Entity::new(Vec3::new(0.0, 1.5, -2.0 + t * 0.5), Vec3::new(4.0, 3.0, t));
        let w_left = Entity::new(Vec3::new(-2.0 + t * 0.5, 1.5, 0.0), Vec3::new(t, 3.0, 4.0));
        let w_right = Entity::new(Vec3::new(2.0 - t * 0.5, 1.5, 0.0), Vec3::new(t, 3.0, 4.0));
        // Передняя стена поднята на 0.20 м вверх: внизу щель, а верх протыкает потолок [3.0-t..3.0] и торчит до 3.20
        let w_raised = Entity::new(Vec3::new(0.0, 1.70, 2.0 - t * 0.5), Vec3::new(4.0, 3.0, t));
        let raised_uid = w_raised.uid.clone();

        for e in [floor, ceil, w_back, w_left, w_right, w_raised] {
            scene.add_entity(e, false);
        }

        let payload = LightmapBaker::bake_scene_with_settings(
            &scene.entities,
            1,
            &HashMap::new(),
            &anterio::render::BakeSettings::default(),
        );
        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let r = payload.layout.face_rects.get(&(raised_uid, 5)).unwrap();
        let base = r.layer as usize * aw * aw * 4;

        // Проверяем все тексели верхней зоны внутри комнаты (от y=1.50 до y=3.0 - t, что соответствует v от 0.43 до (3.0-t-0.2)/3.0)
        // При линейной фильтрации на GPU любой тексель, чья Y-координата лежит <= 3.0 + texel_h, не должен пускать уличный свет внутрь под потолок
        let v_ceil_bottom = (3.0 - t - 0.20) / 3.0;
        let iy_max = ((r.inner_h - 1) as f32 * v_ceil_bottom).ceil() as usize;
        let iy_min = ((r.inner_h - 1) as f32 * 0.45).floor() as usize;
        let ix_mid = (r.inner_w / 2) as usize;
        for iy in iy_min..=iy_max.min(r.inner_h as usize - 1) {
            let idx = base + ((r.ay as usize + 1 + iy) * aw + (r.ax as usize + 1 + ix_mid)) * 4;
            assert!(
                payload.sky_rgba[idx] < 15 && payload.sky_rgba[idx + 3] < 15,
                "Outside sky light leaked down through {}m intersecting wall & ceiling at iy={}/{}! sky={:?}",
                t,
                iy,
                r.inner_h,
                &payload.sky_rgba[idx..idx + 4]
            );
        }
    }
}

#[test]
fn test_six_color_cube_lights_each_direction_with_its_own_color() {
    let mut scene = Scene::new();
    let room = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(6.0, 4.0, 6.0),
        0.1,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    let mut cube = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::splat(0.6));
    cube.faces_colors = [
        [0.0, 0.0, 1.0, 1.0, 1.0, 0.0], // +X право: синий
        [1.0, 0.0, 0.0, 1.0, 1.0, 0.0], // -X лево: красный
        [0.7, 0.0, 1.0, 1.0, 1.0, 0.0], // +Y верх: фиолетовый
        [0.0, 1.0, 1.0, 1.0, 1.0, 0.0], // -Y низ: бирюзовый
        [0.0, 1.0, 0.0, 1.0, 1.0, 0.0], // +Z перед: зеленый
        [1.0, 1.0, 0.0, 1.0, 1.0, 0.0], // -Z зад: желтый
    ];
    scene.add_entity(cube, false);

    let payload = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &HashMap::new(),
        &anterio::render::BakeSettings::default(),
    );
    let aw = LIGHTMAP_ATLAS_SIZE as usize;

    let sample_center = |uid: &str, f_idx: usize| -> [f32; 3] {
        let r = payload.layout.face_rects.get(&(uid.to_string(), f_idx)).unwrap();
        let base = r.layer as usize * aw * aw * 4;
        let cx = (r.ax + 1 + r.inner_w / 2) as usize;
        let cy = (r.ay + 1 + r.inner_h / 2) as usize;
        let idx = base + (cy * aw + cx) * 4;
        [payload.direct_rgba[idx], payload.direct_rgba[idx + 1], payload.direct_rgba[idx + 2]]
    };

    let left_wall = sample_center(&room[4].uid, 0);
    let right_wall = sample_center(&room[5].uid, 1);
    let front_wall = sample_center(&room[3].uid, 5);
    let back_wall = sample_center(&room[2].uid, 4);
    let ceil_face = sample_center(&room[1].uid, 3);
    let floor_face = sample_center(&room[0].uid, 2);

    assert!(left_wall[0] > left_wall[2] * 3.0, "Left wall must be RED, got {:?}", left_wall);
    assert!(right_wall[2] > right_wall[0] * 3.0, "Right wall must be BLUE, got {:?}", right_wall);
    assert!(front_wall[1] > front_wall[0] * 2.5 && front_wall[1] > front_wall[2] * 2.5, "Front wall must be GREEN, got {:?}", front_wall);
    assert!(back_wall[0] > back_wall[2] * 3.0 && back_wall[1] > back_wall[2] * 3.0, "Back wall must be YELLOW, got {:?}", back_wall);
    assert!(ceil_face[2] > ceil_face[1] * 3.0 && ceil_face[0] > ceil_face[1] * 2.0, "Ceiling must be PURPLE, got {:?}", ceil_face);
    assert!(floor_face[1] > floor_face[0] * 3.0 && floor_face[2] > floor_face[0] * 3.0, "Floor must be CYAN, got {:?}", floor_face);
}

#[test]
fn test_floor_chunks_seamless_boundary_and_emitter_coverage() {
    let mut scene = Scene::new();
    let mut lamp = Entity::new(Vec3::new(9.5, 1.0, 5.0), Vec3::splat(0.5));
    lamp.faces_colors = [[0.2, 1.0, 0.3, 1.0, 1.0, 0.0]; 6];
    scene.add_entity(lamp, false);

    let payload = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &HashMap::new(),
        &anterio::render::BakeSettings::default(),
    );
    let aw = LIGHTMAP_ATLAS_SIZE as usize;

    let r_left = payload.layout.floor_rects.get(&(0, 0)).expect("Left floor chunk missing");
    let r_right = payload.layout.floor_rects.get(&(1, 0)).expect("Right floor chunk missing");

    let mid_y = (r_left.inner_h / 2) as usize;
    let idx_l = r_left.layer as usize * aw * aw * 4
        + ((r_left.ay as usize + 1 + mid_y) * aw + (r_left.ax as usize + r_left.inner_w as usize)) * 4;
    let idx_r = r_right.layer as usize * aw * aw * 4
        + ((r_right.ay as usize + 1 + mid_y) * aw + (r_right.ax as usize + 1)) * 4;

    let g_l = payload.direct_rgba[idx_l + 1];
    let g_r = payload.direct_rgba[idx_r + 1];
    assert!(g_l > 0.1 && g_r > 0.1, "Neighboring floor chunk was not lit: g_l={}, g_r={}", g_l, g_r);
    assert!(
        (g_l - g_r).abs() < 1e-4,
        "Floor chunk boundary seam mismatch: g_l={}, g_r={}",
        g_l,
        g_r
    );
}

#[test]
fn test_cubic_lamp_near_ceiling_and_wall_no_black_square() {
    use anterio::render::BakeSettings;

    let mut scene = Scene::new();
    let room = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(6.0, 3.0, 6.0),
        0.1,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    // Большой белый светящийся куб 1.5 x 1.0 x 1.5 в 0.02 м под потолком (потолок снизу y = 2.90, верх куба = 2.88)
    // и близко к правой стене (правая стена x = +2.90, край куба = +2.85)
    let mut lamp = Entity::new(Vec3::new(2.10, 2.38, 0.0), Vec3::new(1.5, 1.0, 1.5));
    lamp.faces_colors = [[1.0, 1.0, 1.0, 1.0, 1.0, 0.0]; 6];
    scene.add_entity(lamp, false);

    let settings = BakeSettings {
        lightmap_quality: 80.0,
        gi_intensity: 60.0,
        stained_glass_quality: 75.0,
    };
    let tex_empty = HashMap::new();
    let payload = LightmapBaker::bake_scene_with_settings(&scene.entities, 1, &tex_empty, &settings);
    let aw = LIGHTMAP_ATLAS_SIZE as usize;

    // 1. На нижней грани потолка (-Y = 3) в области прямо над кубом не должно быть тёмных провалов / чёрной рамки
    let ceil_rect = payload.layout.face_rects.get(&(room[1].uid.clone(), 3)).unwrap();
    let c_base = ceil_rect.layer as usize * aw * aw * 4;
    // Центр куба на x=2.10 из [-3..+3] -> u = (2.10+3)/6 = 0.85, центр z=0 -> v=0.5
    for du in [-0.08f32, 0.0, 0.08] {
        let u = (0.85 + du).clamp(0.0, 1.0);
        let ix = ((ceil_rect.inner_w - 1) as f32 * u).round() as usize;
        let iy = (ceil_rect.inner_h / 2) as usize;
        let idx = c_base + ((ceil_rect.ay as usize + 1 + iy) * aw + (ceil_rect.ax as usize + 1 + ix)) * 4;
        assert!(
            payload.direct_rgba[idx] > 0.35,
            "Dark square / black spot on ceiling above lamp at du={}! direct={:?}",
            du,
            &payload.direct_rgba[idx..idx + 4]
        );
    }

    // 2. На внутренней грани правой стены (-X = 1) прямо напротив куба (в 5 см) свет должен быть равномерно ярким
    let wall_rect = payload.layout.face_rects.get(&(room[5].uid.clone(), 1)).unwrap();
    let w_base = wall_rect.layer as usize * aw * aw * 4;
    // Куб по y in [1.88..2.88] из [0..3] -> v ~ 0.79, z in [-0.75..+0.75] -> u in [0.375..0.625]
    for u in [0.40f32, 0.50, 0.60] {
        let ix = ((wall_rect.inner_w - 1) as f32 * u).round() as usize;
        let iy = ((wall_rect.inner_h - 1) as f32 * 0.79).round() as usize;
        let idx = w_base + ((wall_rect.ay as usize + 1 + iy) * aw + (wall_rect.ax as usize + 1 + ix)) * 4;
        assert!(
            payload.direct_rgba[idx] > 0.35,
            "Black perpendicular shadow on wall next to lamp at u={}! direct={:?}",
            u,
            &payload.direct_rgba[idx..idx + 4]
        );
    }
}

#[test]
fn test_graphics_settings_mirror_limit_100_and_gi_bounce() {
    use anterio::config::{GraphicsPreset, GraphicsSettings, MAX_MIRRORS};
    use anterio::render::BakeSettings;

    // 1. Снятый потолок зеркал (>100, до MAX_MIRRORS) и наличие затухания зеркал
    let mut ultra = GraphicsSettings::from_preset(GraphicsPreset::Ultra);
    assert_eq!(ultra.max_mirrors, 100);
    assert!(ultra.mirror_fade > 0.0 && ultra.mirror_fade < 100.0);
    ultra.max_mirrors = 999;
    ultra.mirror_fade = 250.0;
    ultra.clamp_fields();
    assert!(ultra.max_mirrors > 100);
    assert_eq!(ultra.max_mirrors, MAX_MIRRORS as u32);
    assert_eq!(ultra.mirror_fade, 100.0);

    let frag = anterio::render::build_default_frag_shader();
    assert!(frag.contains("uMirrorAtten"));
    assert!(frag.contains("uGiFactor"));
    assert!(frag.contains("contactMinT"));

    // 2. GI подсвечивает полностью закрытый от прямого луча угол за перегородкой
    let mut scene = Scene::new();
    let room = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(6.0, 3.0, 6.0),
        0.1,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );
    // Глухая перегородка по центру x=0 (перекрывает прямой луч от лампы на левый дальний угол пола)
    let divider = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.2, 2.0, 5.8));
    scene.add_entity(divider, false);
    // Лампа в правой половине комнаты
    let mut lamp = Entity::new(Vec3::new(1.8, 1.5, 0.0), Vec3::splat(0.5));
    lamp.faces_colors = [[1.0, 1.0, 1.0, 1.0, 1.0, 0.0]; 6];
    scene.add_entity(lamp, false);

    let tex_empty = HashMap::new();
    let no_gi = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &tex_empty,
        &BakeSettings { lightmap_quality: 50.0, gi_intensity: 0.0, stained_glass_quality: 50.0 },
    );
    let with_gi = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        2,
        &tex_empty,
        &BakeSettings { lightmap_quality: 50.0, gi_intensity: 90.0, stained_glass_quality: 50.0 },
    );

    let aw = LIGHTMAP_ATLAS_SIZE as usize;
    let f_rect_no = no_gi.layout.face_rects.get(&(room[0].uid.clone(), 2)).unwrap();
    let f_rect_gi = with_gi.layout.face_rects.get(&(room[0].uid.clone(), 2)).unwrap();
    // Сэмплируем левый затенённый угол пола (x = -2.2 -> u = 0.13)
    let ix_no = ((f_rect_no.inner_w - 1) as f32 * 0.13).round() as usize;
    let iy_no = (f_rect_no.inner_h / 2) as usize;
    let idx_no = f_rect_no.layer as usize * aw * aw * 4
        + ((f_rect_no.ay as usize + 1 + iy_no) * aw + (f_rect_no.ax as usize + 1 + ix_no)) * 4;

    let ix_gi = ((f_rect_gi.inner_w - 1) as f32 * 0.13).round() as usize;
    let iy_gi = (f_rect_gi.inner_h / 2) as usize;
    let idx_gi = f_rect_gi.layer as usize * aw * aw * 4
        + ((f_rect_gi.ay as usize + 1 + iy_gi) * aw + (f_rect_gi.ax as usize + 1 + ix_gi)) * 4;

    assert!(no_gi.direct_rgba[idx_no] < 1e-4, "Shadowed corner without GI should be dark");
    assert!(with_gi.direct_rgba[idx_gi] > 0.01, "GI bounce should illuminate shadowed corner! got {}", with_gi.direct_rgba[idx_gi]);
}

#[test]
fn test_open_thin_room_seam_and_smooth_sky_occlusion() {
    use anterio::render::BakeSettings;

    // 1. Тонкостенная комната (0.01 м) без передней стены + яркий уличный свет за правой и задней стеной
    let thickness = 0.01f32;
    let mut scene = Scene::new();
    let floor = Entity::new(Vec3::new(0.0, thickness * 0.5, 0.0), Vec3::new(4.0, thickness, 4.0));
    let floor_uid = floor.uid.clone();
    let ceil = Entity::new(Vec3::new(0.0, 3.0 - thickness * 0.5, 0.0), Vec3::new(4.0, thickness, 4.0));
    let w_back = Entity::new(Vec3::new(0.0, 1.5, -2.0 + thickness * 0.5), Vec3::new(4.0, 3.0, thickness));
    let w_left = Entity::new(Vec3::new(-2.0 + thickness * 0.5, 1.5, 0.0), Vec3::new(thickness, 3.0, 4.0));
    let w_right = Entity::new(Vec3::new(2.0 - thickness * 0.5, 1.5, 0.0), Vec3::new(thickness, 3.0, 4.0));
    let back_uid = w_back.uid.clone();

    // Лампа снаружи прямо напротив угла задней и правой стены
    let mut out_lamp = Entity::new(Vec3::new(2.5, 1.0, -2.5), Vec3::splat(0.4));
    out_lamp.faces_colors = [[1.0, 0.8, 0.5, 1.0, 1.0, 0.0]; 6];
    for e in [floor, ceil, w_back, w_left, w_right, out_lamp] {
        scene.add_entity(e, false);
    }

    let settings = BakeSettings {
        lightmap_quality: 85.0,
        gi_intensity: 75.0,
        stained_glass_quality: 75.0,
    };
    let tex_empty = HashMap::new();
    let payload = LightmapBaker::bake_scene_with_settings(&scene.entities, 1, &tex_empty, &settings);
    let aw = LIGHTMAP_ATLAS_SIZE as usize;

    // Угловые и пристенные тексели внутри открытой тонкостенной комнаты не должны протекать от уличной лампы
    let f_rect = payload.layout.face_rects.get(&(floor_uid, 2)).unwrap();
    let f_base = f_rect.layer as usize * aw * aw * 4;
    for iy in 0..3 {
        for ix in (f_rect.inner_w as usize - 3)..f_rect.inner_w as usize {
            let idx = f_base + ((f_rect.ay as usize + 1 + iy) * aw + (f_rect.ax as usize + 1 + ix)) * 4;
            assert!(
                payload.direct_rgba[idx] < 0.05,
                "Seam leaked outside lamp light on floor corner ({}, {}): {:?}",
                ix,
                iy,
                &payload.direct_rgba[idx..idx + 3]
            );
        }
    }

    let b_rect = payload.layout.face_rects.get(&(back_uid, 4)).unwrap();
    let b_base = b_rect.layer as usize * aw * aw * 4;
    let iy_mid = (b_rect.inner_h / 2) as usize;
    let ix_corner = (b_rect.inner_w as usize) - 1;
    let idx_b = b_base + ((b_rect.ay as usize + 1 + iy_mid) * aw + (b_rect.ax as usize + 1 + ix_corner)) * 4;
    assert!(
        payload.direct_rgba[idx_b] < 0.05,
        "Vertical corner leaked outside lamp light: {:?}",
        &payload.direct_rgba[idx_b..idx_b + 3]
    );
}

#[test]
fn test_sliding_door_expanded_hitbox_inside_wall() {
    use anterio::scene::DoorType;

    let mut scene = Scene::new();
    // Стенка толщиной 0.20 м (z in [-0.10..+0.10]), в которую уехала раздвижная дверь
    let wall = Entity::new(Vec3::new(1.5, 1.05, 0.0), Vec3::new(2.0, 2.1, 0.20));
    let wall_uid = wall.uid.clone();

    // Раздвижная дверь толщиной 0.10 м (z in [-0.05..+0.05]), полностью утопленная внутри стены
    let mut door = Entity::new(Vec3::new(0.9, 1.05, 0.0), Vec3::new(1.0, 2.1, 0.10));
    door.is_door = true;
    door.door_type = DoorType::Slide;
    door.slide_dir = [1.0, 0.0, 0.0];
    let door_uid = door.uid.clone();

    scene.add_entity(wall, false);
    scene.add_entity(door, false);

    // Смотрим прямо на утопленную часть двери (x = 1.0, y = 1.05) спереди (+Z -> -Z)
    let ray = Ray::new(Vec3::new(1.0, 1.05, 2.0), Vec3::NEG_Z);

    // Обычный строительный raycast попадает в стену (0.20м закрывает 0.10м дверь)
    let normal_hit = scene.raycast_fast(&ray, true, 100.0).unwrap();
    assert_eq!(scene.entities[normal_hit.0].uid, wall_uid);

    // Хитбокс взаимодействия со сдвижной дверью увеличен 2x по нормали (0.10 -> 0.20),
    // поэтому клик по двери внутри стены уверенно находит саму дверь!
    let door_hit = scene.raycast_door_interaction(&ray, 100.0).unwrap();
    assert_eq!(scene.entities[door_hit.0].uid, door_uid);

    // А на расстоянии сбоку от двери (x = 2.2) клик попадает в стену, а не в дверь
    let side_ray = Ray::new(Vec3::new(2.2, 1.05, 2.0), Vec3::NEG_Z);
    let side_hit = scene.raycast_door_interaction(&side_ray, 100.0).unwrap();
    assert_eq!(scene.entities[side_hit.0].uid, wall_uid);
}

#[test]
fn test_swinging_door_lighting_no_self_shadow_and_probes_open_sky() {
    use anterio::scene::{DoorType, LightWorker};
    use anterio::tools::DoorAnimation;

    // 1. В пустой сцене без статических окклюдеров (напр. при анимации единственной двери)
    // пробы должны давать открытое небо alpha = 1.0, а не 0.0 (чёрный цвет)
    let empty_payload = LightmapBaker::bake_scene_with_settings(
        &[],
        1,
        &HashMap::new(),
        &anterio::render::BakeSettings::default(),
    );
    for px in empty_payload.probe_rgba.chunks_exact(4) {
        assert!((px[3] - 1.0).abs() < 1e-4, "Empty scene probe sky visibility must be 1.0, got {}", px[3]);
    }

    // 2. Одинокая дверь в открытом пространстве: воксели вокруг полотна сохраняют естественную
    // видимость неба (> 0.65) и никогда не проваливаются в чёрный 0.0 из-за попадания внутрь полотна
    let mut door = Entity::new(Vec3::new(0.0, 1.05, 0.0), Vec3::new(1.0, 2.1, 0.1));
    door.is_door = true;
    door.door_type = DoorType::Swing;
    door.hinge_edge = 3;
    let door_payload = LightmapBaker::bake_scene_with_settings(
        &[door.clone()],
        1,
        &HashMap::new(),
        &anterio::render::BakeSettings::default(),
    );
    let mut max_sky = 0.0f32;
    for px in door_payload.probe_rgba.chunks_exact(4) {
        assert!(px[3] > 0.65, "Freestanding door probe sky visibility was darkened: {}", px[3]);
        max_sky = max_sky.max(px[3]);
    }
    assert!(max_sky > 0.99, "Upper probes above freestanding door must see full open sky: {}", max_sky);

    // 3. Вращающаяся распашная дверь НЕ добавляется в раздутый AABB LightWorker,
    // а передаётся в шейдер как точный OBB (uRotBoxInv), чтобы не затенять саму себя
    door.is_animating = true;
    let anim = DoorAnimation {
        ent_uid: door.uid.clone(),
        master_uid: door.uid.clone(),
        subspace: door.subspace,
        door_type: DoorType::Swing,
        pivot: Vec3::new(-0.5, 1.05, 0.05),
        axis: Vec3::Y,
        current_angle: 45.0,
        target_delta: 90.0,
        speed: 400.0,
        original_pos: door.pos,
        original_scale: door.scale,
        slide_displacement: Vec3::ZERO,
        current_progress: 0.5,
        smoothness: 0.0,
    };
    let lw = LightWorker::new();
    lw.sync_now(&[door], Vec3::new(0.0, 1.8, 3.0), &[anim]);
    let lw_state = lw.state.read();
    let occs = &lw_state.occluders;
    assert!(occs.is_empty(), "Rotating swing door must not emit bloated AABB occluder!");

    let frag = anterio::render::build_default_frag_shader();
    assert!(frag.contains("uNumRotBoxes"));
    assert!(frag.contains("uRotBoxInv"));
}

#[test]
fn test_smart_cursor_long_wall_corner_snap_and_cut_plane_lock() {
    let mut scene = Scene::new();
    // Длинная стена 40 м (центр в x=0, правый край в x=20)
    let long_wall = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(40.0, 3.0, 0.2));
    // Выступающий вперед на 0.15 м карниз (z_max = 0.25) рядом с углом стены
    let cornice = Entity::new(Vec3::new(19.95, 2.5, 0.175), Vec3::new(0.5, 0.2, 0.15));
    scene.add_entity(long_wall, false);
    scene.add_entity(cornice, false);

    // 1. Наводимся рядом с правым нижним углом 40-метровой стены (19.93, 0.08, 0.10):
    // несмотря на то, что центр стены в 20 м, привязка к углу (20.0, 0.0, 0.10) обязана сработать!
    let ray_corner = Ray::new(Vec3::new(19.93, 0.08, 5.0), Vec3::NEG_Z);
    let snapped = compute_smart_cursor_point_ex(&scene, &ray_corner, None, 1, 0.1, false, false).unwrap();
    assert!(
        (snapped - Vec3::new(20.0, 0.0, 0.10)).length() < 1e-4,
        "Smart cursor failed to snap to 40m wall corner! got {:?}",
        snapped
    );

    // 2. В инструменте CUT точка должна строго оставаться в плоскости грани (z = 0.10),
    // не улетая в воздух на выступ карниза (z = 0.25)
    let ray_near_cornice = Ray::new(Vec3::new(19.96, 2.55, 5.0), Vec3::NEG_Z);
    let cut_pt = compute_cut_plane_cursor(
        &scene,
        &ray_near_cornice,
        Vec3::new(19.96, 2.55, 0.10),
        Vec3::Z,
        0.1,
        false,
    )
    .unwrap();
    assert!(
        (cut_pt.z - 0.10).abs() < 1e-4,
        "CUT cursor shifted off wall plane onto cornice! z={}",
        cut_pt.z
    );
}

#[test]
fn test_adjacent_water_blocks_seamless_and_near_clip_media_shader() {
    use anterio::render::{LightmapLayout, TextureManager};
    use anterio::scene::ChunkMeshBuilder;

    let mut scene = Scene::new();
    let mut w1 = Entity::new(Vec3::new(-1.5, -1.0, 0.0), Vec3::new(3.0, 2.0, 3.0));
    w1.density = 0.72;
    w1.faces_colors = [[0.15, 0.68, 0.88, 0.56, 0.0, 0.85]; 6];

    let mut w2 = Entity::new(Vec3::new(1.5, -1.0, 0.0), Vec3::new(3.0, 2.0, 3.0));
    w2.density = 0.72;
    w2.faces_colors = [[0.15, 0.68, 0.88, 0.56, 0.0, 0.85]; 6];

    scene.add_entity(w1.clone(), false);
    scene.add_entity(w2.clone(), false);

    let mut tex_mgr = TextureManager::new();
    let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &scene.entities,
        &scene.entities,
        &mut tex_mgr,
        &LightmapLayout::empty(),
    );
    let seam_tris = batches
        .values()
        .flat_map(|(v, _)| v.iter())
        .filter(|v| v.pos[0].abs() < 1e-4 && v.normal[0].abs() > 0.9)
        .count();
    assert_eq!(seam_tris, 0, "Internal seam between two identical water blocks was not removed!");

    let per_face = ChunkMeshBuilder::build_single_entity_per_face_with_neighbors_and_lm(
        &w1,
        &scene.entities,
        &mut tex_mgr,
        &LightmapLayout::empty(),
    );
    assert!(per_face[0].1.is_empty(), "Container internal +X face touching identical water block must be culled!");
    assert!(!per_face[2].1.is_empty(), "Top water surface must remain intact!");

    let frag = anterio::render::build_default_frag_shader();
    assert!(frag.contains("uNumCamMedia"));
    assert!(frag.contains("uCamMedMin"));
    assert!(frag.contains("rayAABBExact"));
    assert!(frag.contains("uNearClip"));
}

#[test]
fn test_resize_axis_face_plane_and_q_switch_plus_fps_settings_persistence() {
    use anterio::config::GraphicsSettings;

    // 1. Кликнули по передней грани стены (+Z), смотрим прямо вперед на стену (-Z: right=+X)
    let cam_front = Vec3::NEG_Z;
    let cam_right = Vec3::X;
    let wall_normal = Vec3::Z;

    // В режиме грани (до нажатия Q / Ctrl+Q): Вверх/Вниз меняет Y (1), Вправо/Влево меняет X (0)
    assert_eq!(
        compute_resize_axis(true, false, true, 1, wall_normal, cam_front, cam_right, KeyCode::ArrowUp),
        1
    );
    assert_eq!(
        compute_resize_axis(true, false, true, 1, wall_normal, cam_front, cam_right, KeyCode::ArrowRight),
        0
    );

    // Кликнули по верхней грани пола (+Y), смотрим на север (-Z, right=+X): Вверх/Вниз меняет Z (2), Вправо/Влево меняет X (0)
    assert_eq!(
        compute_resize_axis(true, false, true, 1, Vec3::Y, cam_front, cam_right, KeyCode::ArrowUp),
        2
    );
    assert_eq!(
        compute_resize_axis(true, false, true, 1, Vec3::Y, cam_front, cam_right, KeyCode::ArrowLeft),
        0
    );

    // Повернулись на восток (+X, right=+Z) глядя на ту же верхнюю грань (+Y): Вверх/Вниз меняет X (0), Вправо/Влево меняет Z (2)
    assert_eq!(
        compute_resize_axis(true, false, true, 1, Vec3::Y, Vec3::X, Vec3::Z, KeyCode::ArrowUp),
        0
    );
    assert_eq!(
        compute_resize_axis(true, false, true, 1, Vec3::Y, Vec3::X, Vec3::Z, KeyCode::ArrowRight),
        2
    );

    // 2. После нажатия Q (переключились в Плоск XZ, resize_by_face=false): Вверх/Вниз меняет глубину по Z (перпендикулярно грани +Z!)
    assert_eq!(
        compute_resize_axis(false, false, false, 2, wall_normal, cam_front, cam_right, KeyCode::ArrowUp),
        2
    );
    assert_eq!(
        compute_resize_axis(false, false, false, 2, wall_normal, cam_front, cam_right, KeyCode::ArrowRight),
        0
    );

    // После нажатия Ctrl+Q (одиночная ось Z=2): любая стрелка масштабирует по Z
    assert_eq!(
        compute_resize_axis(false, true, false, 2, wall_normal, cam_front, cam_right, KeyCode::ArrowUp),
        2
    );
    assert_eq!(
        compute_resize_axis(false, true, false, 2, wall_normal, cam_front, cam_right, KeyCode::ArrowRight),
        2
    );

    // 3. Проверка сохранения и загрузки limit_fps в GraphicsSettings
    let temp_cfg = std::env::temp_dir().join("test_graphics_settings_fps.json");
    let path_str = temp_cfg.to_string_lossy().to_string();

    let mut gs = GraphicsSettings::default();
    assert!(gs.limit_fps);
    gs.limit_fps = false;
    gs.save_to_file(&path_str).expect("Failed to save graphics_settings");

    let loaded = GraphicsSettings::load_from_file(&path_str);
    assert!(!loaded.limit_fps, "limit_fps=false must persist across restart!");

    let _ = std::fs::remove_file(temp_cfg);
}

#[test]
fn test_underground_building_and_3d_two_point_box_room() {
    use anterio::tools::{create_box_by_2_points, finalize_strip};

    let mut scene = Scene::new();
    // 1. Вертикальная стена по плоскости z = 0 (от x=-5..+5, y=0..4, толщина 0.2 -> передняя грань z = +0.1)
    let wall = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(10.0, 4.0, 0.2));
    scene.add_entity(wall, false);

    // Ставим первую точку на полу (0, 0, 2.0) и наводимся с камеры (0, 1.8, 6.0) на стену в (3.0, 2.5, 0.1)
    let start_floor = Vec3::new(0.0, 0.0, 2.0);
    let cam_origin = Vec3::new(0.0, 1.8, 6.0);
    let wall_target = Vec3::new(3.0, 2.5, 0.1);
    let ray_to_wall = Ray::new(cam_origin, wall_target - cam_origin);

    // С allow_3d = true (как в Box и Room) курсор берет 3D-точку на стене (3.0, 2.5, 0.1)
    let hit_3d = compute_smart_cursor_point_ex(
        &scene,
        &ray_to_wall,
        Some(start_floor),
        1,
        0.1,
        false,
        true,
    )
    .expect("3D cursor must hit wall");
    assert!(
        (hit_3d - Vec3::new(3.0, 2.5, 0.1)).length() < 1e-3,
        "Expected 3D point on wall (3.0, 2.5, 0.1), got {:?}",
        hit_3d
    );

    // По этим двум 3D-точкам сразу строятся Box и Room без отдельного шага экструзии
    let bx = create_box_by_2_points(&mut scene, start_floor, hit_3d, [1.0; 6], None, false, 1.0, 0.0);
    let (b_min, b_max) = bx.get_aabb();
    assert!((b_min - Vec3::new(0.0, 0.0, 0.1)).length() < 1e-3);
    assert!((b_max - Vec3::new(3.0, 2.5, 2.0)).length() < 1e-3);

    // Обратный порядок: 1-я точка на стене (0, 2.5, 0.1), 2-я точка на полу перед стеной (-3.0, 0.0, 2.5)
    let start_wall = Vec3::new(0.0, 2.5, 0.1);
    let floor_target = Vec3::new(-3.0, 0.0, 2.5);
    let ray_to_floor = Ray::new(cam_origin, floor_target - cam_origin);
    let hit_floor_3d = compute_smart_cursor_point_ex(
        &scene,
        &ray_to_floor,
        Some(start_wall),
        2,
        0.1,
        false,
        true,
    )
    .expect("3D cursor must hit floor when starting from wall");
    assert!(
        (hit_floor_3d - floor_target).length() < 1e-3,
        "Expected 3D point on floor (-3.0, 0.0, 2.5), got {:?}",
        hit_floor_3d
    );

    // 2. Построение подземной комнаты и полосы под землей (ext_val = -3.0)
    let mut sub_scene = Scene::new();
    let room_ents = create_room_geometry(
        &mut sub_scene,
        Vec3::new(0.0, -1.5, 0.0),
        Vec3::new(4.0, 3.0, 4.0),
        0.1,
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for e in &room_ents {
        let (mn, mx) = e.get_aabb();
        min_y = min_y.min(mn.y);
        max_y = max_y.max(mx.y);
    }
    assert!((min_y - -3.0).abs() < 1e-4 && (max_y - 0.0).abs() < 1e-4);

    // При наличии подвала под землей клик сверху на голую траву y=0 выбирает землю, а не пол подвала (-3.0)
    let ray_down = Ray::new(Vec3::new(0.0, 2.0, 0.0), Vec3::NEG_Y);
    let (_, pt_g, norm_g, _) = raycast_surface_or_ground(&sub_scene, &ray_down).unwrap();
    assert!((pt_g.y - 0.0).abs() < 1e-4 && norm_g == Vec3::Y);

    // А после вырезания проема в потолке подвала и дыры is_hole в земле луч попадает прямо на пол подвала y = -2.9
    let ceil_ent = room_ents[1].clone();
    let _ = anterio::tools::perform_multi_cut_ex(
        &mut sub_scene,
        Vec3::new(-1.0, 0.0, -1.0),
        Vec3::new(1.0, 0.0, 1.0),
        Vec3::Y,
        &[ceil_ent],
    );
    let mut hole = Entity::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 0.05, 2.0));
    hole.is_hole = true;
    sub_scene.add_entity(hole, false);
    let (_, pt_b, _, _) = raycast_surface_or_ground(&sub_scene, &ray_down).unwrap();
    assert!(pt_b.y < -2.0, "Ray through hole must hit basement floor, got y={}", pt_b.y);

    // Полоса стен вниз (от y=0 до y=-2.5)
    let strip_pts = vec![Vec3::new(5.0, 0.0, 0.0), Vec3::new(8.0, 0.0, 0.0)];
    let strip_walls = finalize_strip(
        &mut sub_scene,
        &strip_pts,
        Vec3::Y,
        -2.5,
        0.1,
        [1.0; 6],
        None,
        false,
        1.0,
        0.0,
    );
    let (smn, smx) = strip_walls[0].get_aabb();
    assert!((smn.y - -2.5).abs() < 1e-4 && (smx.y - 0.0).abs() < 1e-4);
}

#[test]
fn test_ground_crosshair_snap_modifiers_and_styles() {
    use anterio::ui::HudRenderer;

    let scene = Scene::new();
    let ray = Ray::new(Vec3::new(1.234, 4.0, -2.678), Vec3::NEG_Y);

    // 1. Ctrl (0.01 м — сантиметр)
    let p_cm = compute_smart_cursor_point_ex(&scene, &ray, None, 1, 0.01, true, false).unwrap();
    assert!((p_cm.x - 1.23).abs() < 1e-4 && (p_cm.z - -2.68).abs() < 1e-4 && p_cm.y.abs() < 1e-4);
    let (arm_cm, step_cm, box_cm, col_cm) = HudRenderer::ground_crosshair_style(0.01);
    assert!((step_cm - 0.05).abs() < 1e-5);
    assert!(arm_cm >= 0.8 && box_cm < 0.04);

    // 2. Без модификаторов (0.10 м — дециметр)
    let p_dm = compute_smart_cursor_point_ex(&scene, &ray, None, 1, 0.1, false, false).unwrap();
    assert!((p_dm.x - 1.2).abs() < 1e-4 && (p_dm.z - -2.7).abs() < 1e-4 && p_dm.y.abs() < 1e-4);
    let (arm_dm, step_dm, box_dm, col_dm) = HudRenderer::ground_crosshair_style(0.10);
    assert!((step_dm - 0.10).abs() < 1e-5);
    assert!(arm_dm > arm_cm && box_dm > box_cm);

    // 3. Shift (1.00 м — метр)
    let p_m = compute_smart_cursor_point_ex(&scene, &ray, None, 1, 1.0, false, false).unwrap();
    assert!((p_m.x - 1.0).abs() < 1e-4 && (p_m.z - -3.0).abs() < 1e-4 && p_m.y.abs() < 1e-4);
    let (arm_m, step_m, box_m, col_m) = HudRenderer::ground_crosshair_style(1.0);
    assert!((step_m - 1.0).abs() < 1e-5);
    assert!(arm_m > arm_dm && box_m > box_dm);

    // Все три режима визуально различимы по цвету и масштабу
    assert_ne!(col_cm, col_dm);
    assert_ne!(col_dm, col_m);
}

#[test]
fn test_smooth_water_reflect_encoding_and_shader_continuity() {
    use anterio::tools::door::encode_surface_reflect_ex;

    // 1. Нулевая зеркальность всегда остаётся 0.0
    assert_eq!(encode_surface_reflect_ex(0.0, 0.5, true), 0.0);
    assert_eq!(encode_surface_reflect_ex(0.0, 1.0, true), 0.0);

    // 2. Плавное нарастание waterFactor от 1.00 (0%) до 0.70 (100%)
    let decode_wf = |enc: f32| -> (f32, f32) {
        if enc >= -0.005 {
            (0.0, enc)
        } else {
            let abs_r = -enc;
            if abs_r >= 1.5 {
                let bucket = ((abs_r + 0.25) * 0.5).floor();
                let wf = ((bucket - 1.0) * 0.01).clamp(0.0, 1.0);
                let refl = (abs_r - bucket * 2.0).clamp(0.0, 1.0);
                (wf, refl)
            } else {
                (1.0, abs_r)
            }
        }
    };

    let (wf_100, r_100) = decode_wf(encode_surface_reflect_ex(0.8, 1.00, true));
    let (wf_99, r_99) = decode_wf(encode_surface_reflect_ex(0.8, 0.99, true));
    let (wf_95, r_95) = decode_wf(encode_surface_reflect_ex(0.8, 0.95, true));
    let (wf_85, r_85) = decode_wf(encode_surface_reflect_ex(0.8, 0.85, true));
    let (wf_70, r_70) = decode_wf(encode_surface_reflect_ex(0.8, 0.70, true));

    assert_eq!(wf_100, 0.0);
    assert!(wf_99 > 0.0 && wf_99 <= 0.02, "99% density must have tiny water factor, got {}", wf_99);
    assert!(wf_95 > wf_99 && wf_95 < wf_85);
    assert!((wf_85 - 0.50).abs() <= 0.02);
    assert_eq!(wf_70, 1.0);
    for r in [r_100, r_99, r_95, r_85, r_70] {
        assert!((r - 0.8).abs() < 1e-4);
    }

    // 3. В шейдере больше нет булевых скачков для sunDiff и подводного uFlipNormal
    let frag = anterio::render::build_default_frag_shader();
    assert!(!frag.contains("if (!isWater && baseColorRGBA.a < 0.95)"));
    assert!(frag.contains("mix(twoSidedSun, sunDiff, isWater ? waterFactor : 0.0)"));
    assert!(frag.contains("mix(baseReflCol, waterReflCol, waterFactor)"));
}

#[test]
fn test_view_aligned_axes_for_move_and_resize() {
    use glam::Quat;

    // 1. Одиночный выровненный куб
    let cube = Entity::new(Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0));

    // Смотрим на стену по -Z -> нормаль +Z -> ось Move = 2 (плоскость XY), Resize = (X, Y)
    let n_wall = compute_view_aligned_face_normal(&[&cube], Vec3::NEG_Z);
    assert_eq!(n_wall, Vec3::Z);
    assert_eq!(dominant_axis_from_normal(n_wall), 2);
    assert_eq!(
        compute_resize_axis_oriented(true, false, false, 2, n_wall, Vec3::NEG_Z, Vec3::X, cube.rot_quat(), KeyCode::ArrowUp),
        1
    );
    assert_eq!(
        compute_resize_axis_oriented(true, false, false, 2, n_wall, Vec3::NEG_Z, Vec3::X, cube.rot_quat(), KeyCode::ArrowRight),
        0
    );

    // Смотрим сверху вниз на крышу -> нормаль +Y -> ось Move = 1 (плоскость XZ по земле), Resize = (X, Z)
    let cam_down = Vec3::new(0.0, -0.88, -0.47).normalize();
    let n_top = compute_view_aligned_face_normal(&[&cube], cam_down);
    assert_eq!(n_top, Vec3::Y);
    assert_eq!(dominant_axis_from_normal(n_top), 1);
    assert_eq!(
        compute_resize_axis_oriented(true, false, false, 1, n_top, cam_down, Vec3::X, cube.rot_quat(), KeyCode::ArrowUp),
        2
    );
    assert_eq!(
        compute_resize_axis_oriented(true, false, false, 1, n_top, cam_down, Vec3::X, cube.rot_quat(), KeyCode::ArrowRight),
        0
    );

    // 2. Повёрнутый на 45° вокруг Y объект: взгляд на наклонную грань выбирает её реальную нормаль
    let mut rot_wall = Entity::new(Vec3::ZERO, Vec3::new(4.0, 3.0, 0.2));
    rot_wall.set_rot_quat(Quat::from_rotation_y(45.0f32.to_radians()));
    let cam_to_45 = Vec3::new(-1.0, 0.0, -1.0).normalize();
    let n_rot = compute_view_aligned_face_normal(&[&rot_wall], cam_to_45);
    assert!(n_rot.dot(-cam_to_45) > 0.99);

    // 3. Группа по-разному повёрнутых объектов -> выбор идёт строго по мировым осям X/Y/Z
    let n_group_x = compute_view_aligned_face_normal(&[&cube, &rot_wall], Vec3::new(-0.95, -0.1, 0.2));
    assert_eq!(n_group_x, Vec3::X);
    assert_eq!(dominant_axis_from_normal(n_group_x), 0);
}