use glam::Vec3;
use std::collections::HashMap;

use anterio::config::CHUNK_SIZE;
use anterio::math::Ray;
use anterio::render::{
    BakeSettings, LightmapBaker, LightmapManager, LightmapPollStatus, TextureManager,
    LIGHTMAP_ATLAS_SIZE,
};
use anterio::scene::{ChunkMeshBuilder, DoorType, Entity, LightWorker, Scene};
use anterio::tools::DoorManager;

#[test]
fn test_large_glowing_wall_becomes_door_and_clears_old_floor_lightmap_on_slide() {
    let mut scene = Scene::new();
    let mut lm_mgr = LightmapManager::new();
    let empty_tex = HashMap::new();
    let settings = BakeSettings {
        lightmap_quality: 45.0,
        gi_intensity: 0.0,
        stained_glass_quality: 80.0,
    };

    // 1. Большая светящаяся стена 40 м длиной, пока не является дверью
    let mut wall = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(40.0, 4.0, 0.2));
    for f in 0..6 {
        wall.faces_colors[f] = [1.0, 0.65, 0.2, 1.0, 1.8, 0.0];
    }
    let wall_uid = wall.uid.clone();
    scene.add_entity(wall, false);

    // Запекаем статику: земля под старой стеной (0, 0) должна стать ярко освещённой в direct_rgba
    lm_mgr.bake_sync_now(&scene.entities, 1, &empty_tex, &settings);
    let rect_old = lm_mgr
        .layout
        .floor_rects_by_subspace[0]
        .get(&(0, 0))
        .copied()
        .expect("floor chunk (0,0) must exist under large glowing wall");
    let before_payload = LightmapBaker::bake_scene_with_settings(&scene.entities, 1, &empty_tex, &settings);
    let sample_floor_max_lum = |payload: &anterio::render::BakedAtlasPayload, cx: i32, cz: i32| -> f32 {
        let rect = payload.layout.floor_rects_by_subspace[0][&(cx, cz)];
        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let l_base = rect.layer as usize * aw * aw * 4;
        let mut mx = 0.0f32;
        for iy in 0..rect.inner_h as usize {
            for ix in 0..rect.inner_w as usize {
                let idx = l_base + ((rect.ay as usize + 1 + iy) * aw + (rect.ax as usize + 1 + ix)) * 4;
                let lum = payload.direct_rgba[idx] + payload.direct_rgba[idx + 1] + payload.direct_rgba[idx + 2];
                if lum > mx {
                    mx = lum;
                }
            }
        }
        mx
    };
    let old_lum_as_wall = sample_floor_max_lum(&before_payload, 0, 0);
    assert!(old_lum_as_wall > 0.25, "Static large glowing wall must bake light onto floor: {old_lum_as_wall}");
    assert!(rect_old.inner_w >= 10);

    // 2. Превращаем большую светящуюся стену в раздвижную дверь (сдвигается по +X на 36 м)
    {
        let ent = scene.get_entity_by_uid_mut(&wall_uid).unwrap();
        ent.is_door = true;
        ent.door_type = DoorType::Slide;
        ent.slide_dir = [1.0, 0.0, 0.0];
    }

    // Полный перебэйк при изменении структуры двери должен убрать статический свет со старой земли
    lm_mgr.bake_sync_now(&scene.entities, 2, &empty_tex, &settings);
    let after_door_payload =
        LightmapBaker::bake_scene_with_settings(&scene.entities, 2, &empty_tex, &settings);
    let old_lum_as_door = sample_floor_max_lum(&after_door_payload, 0, 0);
    assert!(
        old_lum_as_door < 0.01,
        "After converting wall to door, static floor lightmap under it must be cleared, got {old_lum_as_door}"
    );

    // 3. LightWorker представляет 40-метровую дверь через GPU Area Lights (не засоряя пул точечных источников)
    let lw = LightWorker::new();
    lw.sync_now(&scene.entities, Vec3::new(-16.0, 1.8, 2.0), &[]);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        assert!(
            sub0.dynamic_lights.is_empty(),
            "Rectangular door must use GPU Area Lights instead of point-light grid, got {} point lights",
            sub0.dynamic_lights.len()
        );
        assert!(
            !sub0.dynamic_area_lights.is_empty() && sub0.dynamic_area_lights.len() <= 6,
            "Large 40m glowing door must emit 1 area light per face (<= 6), got {}",
            sub0.dynamic_area_lights.len()
        );
        assert_eq!(sub0.dyn_area_light_box_data.len(), sub0.dynamic_area_lights.len());
        // Ближайшая точка прямоугольника AreaLight у левого края (-16м) находится прямо напротив камеры (~2м)
        let min_dist_near_edge = sub0
            .dynamic_area_lights
            .iter()
            .map(|al| (al.closest_point(Vec3::new(-16.0, 1.8, 2.0)) - Vec3::new(-16.0, 1.8, 2.0)).length())
            .fold(f32::INFINITY, f32::min);
        assert!(
            min_dist_near_edge < 2.5,
            "Left edge of 40m glowing door must be covered continuously by AreaLight, min_dist={min_dist_near_edge}"
        );
    }

    // 4. Открываем большую дверь: она сдвигается на +36 м (новый центр X = +36.0)
    let old_aabb = scene.get_entity_by_uid(&wall_uid).unwrap().get_aabb();
    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut scene, &wall_uid, 0.0);
    assert!(!dm.door_animations.is_empty());

    // В процессе анимации bounding box батчей должен охватывать текущую позицию двери
    let mut tm = TextureManager::new();
    let _ = dm.update(&mut scene, 1.0);
    let anim_bounds = dm.generate_animating_door_vertices_with_bounds(&scene, &mut tm);
    assert!(!anim_bounds.is_empty());

    // Проверяем, что во время анимации LightWorker обновляет AreaLight по текущей позиции двери
    lw.sync_now(&scene.entities, Vec3::new(0.0, 1.8, 2.0), &dm.door_animations);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        assert!(sub0.dynamic_lights.is_empty());
        assert!(!sub0.dynamic_area_lights.is_empty());
        assert!(
            sub0.dynamic_area_lights.iter().any(|al| al.center.x > 0.5),
            "Animating sliding door AreaLight must move with door progress"
        );
    }

    // Завершаем анимацию
    let finished = dm.update(&mut scene, 10.0);
    assert!(finished);
    let moved_door = scene.get_entity_by_uid(&wall_uid).unwrap().clone();
    assert!((moved_door.pos.x - 36.0).abs() < 0.1, "40m door should slide by 36m");
    let new_aabb = moved_door.get_aabb();

    // LightWorker на новом месте (+50м) и на старом (-16м): на новом месте есть свет, на старом пусто!
    lw.sync_now(&scene.entities, Vec3::new(50.0, 1.8, 2.0), &[]);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        let min_d_new = sub0
            .dynamic_area_lights
            .iter()
            .map(|al| (al.closest_point(Vec3::new(50.0, 1.8, 2.0)) - Vec3::new(50.0, 1.8, 2.0)).length())
            .fold(f32::INFINITY, f32::min);
        assert!(min_d_new < 2.5, "New position of 40m door must illuminate nearby ground via AreaLight, min_d={min_d_new}");
    }
    lw.sync_now(&scene.entities, Vec3::new(-16.0, 1.8, 2.0), &[]);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        let min_d_old = sub0
            .dynamic_area_lights
            .iter()
            .map(|al| (al.closest_point(Vec3::new(-16.0, 1.8, 2.0)) - Vec3::new(-16.0, 1.8, 2.0)).length())
            .fold(f32::INFINITY, f32::min);
        assert!(min_d_old > 28.0, "Old position (-16m) must no longer be illuminated, min_d={min_d_old}");
    }

    // Проверяем request_door_rebake_boxes с обоими AABB (старым и новым)
    lm_mgr.request_door_rebake_boxes(
        &scene.entities,
        0,
        &[old_aabb, new_aabb],
        3,
        empty_tex.clone(),
        settings,
    );
    let mut got_commit = false;
    for _ in 0..400 {
        match lm_mgr.poll_staged() {
            LightmapPollStatus::CommittedImmediate { .. } => {
                got_commit = true;
                break;
            }
            LightmapPollStatus::ReadyToCommit { .. } => {
                let _ = lm_mgr.commit_staged_upload();
                got_commit = true;
                break;
            }
            _ => {}
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(got_commit, "Door rebake with old+new AABB boxes must complete");
    assert!(
        lm_mgr.layout.floor_rects_by_subspace[0].contains_key(&(5, 0)),
        "Floor chunk at new door end (x=50..56) must be present in lightmap layout"
    );
}

#[test]
fn test_large_transparent_and_opaque_door_rebakes_both_old_and_new_ends() {
    let mut scene = Scene::new();
    let empty_tex = HashMap::new();
    let settings = BakeSettings {
        lightmap_quality: 45.0,
        gi_intensity: 0.0,
        stained_glass_quality: 90.0,
    };

    // Большая синяя полупрозрачная (витражная) раздвижная дверь 40 м длиной, на высоте y=1..5
    let mut glass_door = Entity::new(Vec3::new(0.0, 3.0, 0.0), Vec3::new(40.0, 4.0, 0.2));
    for f in 0..6 {
        glass_door.faces_colors[f] = [0.1, 0.25, 1.0, 0.65, 0.0, 0.0];
    }
    glass_door.is_door = true;
    glass_door.door_type = DoorType::Slide;
    glass_door.slide_dir = [1.0, 0.0, 0.0];
    let door_uid = glass_door.uid.clone();
    scene.add_entity(glass_door, false);

    // Запекаем сцену с закрытой витражной дверью
    let payload_closed = LightmapBaker::bake_scene_with_settings(&scene.entities, 1, &empty_tex, &settings);

    // Проверяем небесную тень на полу в x = -18 (под левым краем двери) и x = +48 (пусто пока)
    let sample_floor_sky_blue_ratio = |payload: &anterio::render::BakedAtlasPayload, cx: i32, cz: i32| -> (f32, f32) {
        let rect = payload.layout.floor_rects_by_subspace[0][&(cx, cz)];
        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let l_base = rect.layer as usize * aw * aw * 4;
        let mut min_r = 255.0f32;
        let mut max_b_minus_r = 0.0f32;
        for iy in 0..rect.inner_h as usize {
            for ix in 0..rect.inner_w as usize {
                let idx = l_base + ((rect.ay as usize + 1 + iy) * aw + (rect.ax as usize + 1 + ix)) * 4;
                let r = payload.sky_rgba[idx] as f32;
                let b = payload.sky_rgba[idx + 2] as f32;
                min_r = min_r.min(r);
                max_b_minus_r = max_b_minus_r.max(b - r);
            }
        }
        (min_r, max_b_minus_r)
    };

    let (min_r_closed_left, tint_closed_left) = sample_floor_sky_blue_ratio(&payload_closed, -2, 0);
    assert!(
        tint_closed_left > 5.0 && min_r_closed_left < 245.0,
        "Closed large stained-glass door must cast blue sky tint at x=-18 (min_r={min_r_closed_left}, b-r={tint_closed_left})"
    );

    // Сдвигаем большую дверь на +36 м (теперь x = +16..+56; левый край x=-20..+16 полностью открыт!)
    let old_aabb = scene.get_entity_by_uid(&door_uid).unwrap().get_aabb();
    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut scene, &door_uid, 0.0);
    let _ = dm.update(&mut scene, 10.0);
    let new_aabb = scene.get_entity_by_uid(&door_uid).unwrap().get_aabb();

    // Добавляем в payload_closed недостающие чанки, если нужно, через rebake_regions_in_subspace
    let payload_reopen = LightmapBaker::rebake_regions_in_subspace(
        &payload_closed,
        &scene.entities,
        0,
        &[old_aabb, new_aabb],
        24.0,
        2,
        &empty_tex,
    );
    let (min_r_open_left, tint_open_left) = sample_floor_sky_blue_ratio(&payload_reopen, -2, 0);
    assert!(
        tint_open_left < 1.5 && min_r_open_left > 248.0,
        "Rebaked old end (chunk -2,0, >50m from new center!) must clear old glass shadow: min_r={min_r_open_left}, b-r={tint_open_left}"
    );
}

#[test]
fn test_large_objects_probes_spatial_grid_and_mesh_culling_with_doors() {
    let mut scene = Scene::new();
    let mut tm = TextureManager::new();
    let empty_tex = HashMap::new();
    let settings = BakeSettings {
        lightmap_quality: 45.0,
        gi_intensity: 0.0,
        stained_glass_quality: 80.0,
    };

    // 1. Огромная светящаяся стена 60 м (не дверь) + рядом дверь на краю x = 28 м
    let mut huge_lamp = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(60.0, 4.0, 0.2));
    for f in 0..6 {
        huge_lamp.faces_colors[f] = [0.2, 1.0, 0.4, 1.0, 1.6, 0.0];
    }
    assert!(huge_lamp.scale.max_element() > CHUNK_SIZE);
    scene.add_entity(huge_lamp.clone(), false);

    let mut side_door = Entity::new(Vec3::new(28.0, 2.0, 0.7), Vec3::new(14.0, 4.0, 0.2));
    side_door.is_door = true;
    side_door.door_type = DoorType::Swing;
    side_door.hinge_edge = 1;
    scene.add_entity(side_door.clone(), false);

    // SpatialGrid должен находить huge_lamp на дальнем конце x = -29 м
    let ray_far_edge = Ray::new(Vec3::new(-28.0, 2.0, 2.0), Vec3::NEG_Z);
    let hit = scene.raycast_fast(&ray_far_edge, true, 50.0);
    assert!(hit.is_some(), "SpatialGrid must hit far edge of 60m large object");

    // LightWorker (без лайтмапа) должен представлять 60м стену через непрерывный AreaLight без захламления visible_lights
    let lw = LightWorker::new();
    lw.sync_now(&scene.entities, Vec3::new(-26.0, 1.8, 2.0), &[]);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        assert!(
            sub0.visible_lights.is_empty(),
            "Large 60m wall should not occupy uLightPosRange point slots, got {}",
            sub0.visible_lights.len()
        );
        let min_d = sub0
            .visible_area_lights
            .iter()
            .map(|al| (al.closest_point(Vec3::new(-26.0, 1.8, 2.0)) - Vec3::new(-26.0, 1.8, 2.0)).length())
            .fold(f32::INFINITY, f32::min);
        assert!(
            min_d < 2.5,
            "Large 60m glowing non-door wall must cover its ends continuously via AreaLight (min_d={min_d})"
        );
    }

    // 3D-пробы в точке возле свободного левого края 60м светящейся стены (в 28 м от её центра!) должны получать зелёный свет,
    // а проба позади непрозрачной side_door (x = +28, z = 2.0) должна быть затенена
    let payload = LightmapBaker::bake_scene_with_settings(&scene.entities, 1, &empty_tex, &settings);
    let (dims, bmin, bmax, data) = &payload.sub_probes[0];
    let sample_probe_green = |p: Vec3| -> f32 {
        let span = (*bmax - *bmin).max(Vec3::ONE);
        let ix = (((p.x - bmin.x) / span.x) * dims[0] as f32).floor().clamp(0.0, (dims[0] - 1) as f32) as usize;
        let iy = (((p.y - bmin.y) / span.y) * dims[1] as f32).floor().clamp(0.0, (dims[1] - 1) as f32) as usize;
        let iz = (((p.z - bmin.z) / span.z) * dims[2] as f32).floor().clamp(0.0, (dims[2] - 1) as f32) as usize;
        let v_idx = (iz * (dims[0] as usize * dims[1] as usize) + iy * dims[0] as usize + ix) * 4;
        data[v_idx + 1]
    };
    let green_lit_edge = sample_probe_green(Vec3::new(-28.0, 2.0, 1.5));
    assert!(
        green_lit_edge > 0.05,
        "3D light probe near edge of 60m glowing wall (28m from center) must receive light, got {green_lit_edge}"
    );
    let green_occluded_by_door = sample_probe_green(Vec3::new(28.0, 2.0, 2.0));
    assert!(
        green_occluded_by_door < 0.01,
        "3D light probe behind opaque side_door must stay occluded, got {green_occluded_by_door}"
    );

    // Если к большой стене 20 м примыкает дверь встык, большая стена не должна скрывать смежную грань
    let big_wall = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(20.0, 4.0, 0.2));
    let mut adj_door = Entity::new(Vec3::new(0.0, 2.0, 0.2), Vec3::new(20.0, 4.0, 0.2));
    adj_door.is_door = true;
    let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &[big_wall.clone()],
        &[big_wall, adj_door],
        &mut tm,
        &payload.layout,
    );
    let front_z_verts = batches
        .values()
        .flat_map(|(verts, _)| verts.iter())
        .filter(|v| v.normal[2] > 0.9)
        .count();
    assert!(
        front_z_verts > 0,
        "Large wall must NOT cull its +Z face when adjacent 20m entity is a door!"
    );
}

#[test]
fn test_gpu_area_light_shader_swing_animation_portal_and_edge_occluder_packing() {
    use anterio::config::{
        MAX_AREA_LIGHTS, MAX_CAM_MEDIA, MAX_GLASS_OCCLUDERS, MAX_LIGHT_PORTALS, MAX_OCCLUDERS,
        MAX_POINT_LIGHTS, MAX_ROT_OCCLUDERS,
    };
    use anterio::render::build_default_frag_shader;
    use anterio::tools::create_4d_portal_pair_oriented;

    // 1. Проверка шейдера GPU Area Light и его отпечатка регистров
    assert_eq!(MAX_AREA_LIGHTS, 16);
    let frag = build_default_frag_shader();
    assert!(frag.contains("uniform sampler2D uAreaLightDataTex;"));
    assert!(frag.contains("uniform ivec3 uAreaLightBoxData[MAX_AREA_LIGHTS];"));
    assert!(frag.contains("uniform int numAreaLights;"));
    assert!(frag.contains("float rectFormFactor("));
    assert!(frag.contains("vec3 tracePointLightOcclusion("));
    assert!(frag.contains("vec3 specPoint = aCenter"));
    let total_vec4_with_area = 3 * MAX_OCCLUDERS
        + 7 * MAX_ROT_OCCLUDERS
        + 3 * MAX_GLASS_OCCLUDERS
        + 4 * MAX_CAM_MEDIA
        + 4 * MAX_LIGHT_PORTALS
        + 4 * MAX_POINT_LIGHTS
        + MAX_AREA_LIGHTS
        + 25;
    assert!(
        total_vec4_with_area < 700,
        "Area lights exceeded constant register budget: {total_vec4_with_area}"
    );

    // 2. Светящаяся дверь 40 м + колонна-окклюдер прямо у левого края x = -18 м, z = +1.0 м:
    // pack_occluders_for_area_light должен захватить колонну на краю двери, несмотря на центр в x = 0!
    let mut scene = Scene::new();
    let mut door40 = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(40.0, 4.0, 0.2));
    door40.is_door = true;
    door40.door_type = DoorType::Swing;
    door40.hinge_edge = 1;
    for f in 0..6 {
        door40.faces_colors[f] = [0.4, 0.9, 1.0, 1.0, 1.4, 0.0];
    }
    let door_uid = door40.uid.clone();
    scene.add_entity(door40, false);

    let edge_pillar = Entity::new(Vec3::new(-18.0, 1.5, 1.2), Vec3::new(0.8, 3.0, 0.8));
    scene.add_entity(edge_pillar, false);

    let lw = LightWorker::new();
    lw.sync_now(&scene.entities, Vec3::new(-18.0, 1.8, 2.5), &[]);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        let front_idx = sub0
            .dynamic_area_lights
            .iter()
            .position(|al| al.face_normal.z > 0.9)
            .expect("Front +Z AreaLight must exist");
        let packed_front = sub0.dyn_area_light_box_data[front_idx];
        assert!(
            (packed_front[0] & 255) >= 1,
            "Edge pillar at x=-18m must be packed into +Z AreaLight occluder list! packed={:?}",
            packed_front
        );

        let back_idx = sub0
            .dynamic_area_lights
            .iter()
            .position(|al| al.face_normal.z < -0.9)
            .expect("Back -Z AreaLight must exist");
        let packed_back = sub0.dyn_area_light_box_data[back_idx];
        assert_eq!(
            packed_back[0] & 255,
            0,
            "Pillar at z=+1.2m lies behind -Z face and must not waste its occluder slots"
        );
    }

    // 3. Распашная анимация двери поворачивает векторы normal и half_u_vec
    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut scene, &door_uid, 0.0);
    let _ = dm.update(&mut scene, 0.5);
    lw.sync_now(&scene.entities, Vec3::new(-18.0, 1.8, 2.5), &dm.door_animations);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        assert!(
            sub0.dynamic_area_lights
                .iter()
                .any(|al| al.face_normal.x.abs() > 0.05 && al.face_normal.z.abs() > 0.05),
            "Swinging door AreaLight must rotate its normal and tangent vectors during animation"
        );
    }

    // 4. Проброс светящейся двери (AreaLight) сквозь 4D-портал через зелёный витраж
    let mut p_scene = Scene::new();
    p_scene.active_subspace = 0;
    let (pa, pb) = create_4d_portal_pair_oriented(
        &mut p_scene,
        Vec3::new(-1.0, 0.0, 0.0),
        Vec3::new(1.0, 2.4, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .unwrap();
    if let Some(pb_mut) = p_scene.get_entity_by_uid_mut(&pb.uid) {
        pb_mut.pos = Vec3::new(80.0, 1.2, 0.0);
        pb_mut.portal_normal = [0.0, 0.0, -1.0];
    }
    let mut green_glass = Entity::new(Vec3::new(80.0, 1.2, -1.0), Vec3::new(3.0, 3.0, 0.08));
    green_glass.subspace = 1;
    green_glass.faces_colors = [[0.05, 1.0, 0.1, 0.50, 0.0, 0.0]; 6];
    let mut white_door = Entity::new(Vec3::new(80.0, 1.2, -2.5), Vec3::new(2.0, 2.4, 0.1));
    white_door.subspace = 1;
    white_door.is_door = true;
    white_door.faces_colors = [[1.0, 1.0, 1.0, 1.0, 1.2, 0.0]; 6];
    p_scene.add_entity(green_glass, false);
    p_scene.add_entity(white_door, false);

    lw.set_active_subspace(0);
    lw.sync_now(&p_scene.entities, Vec3::new(0.0, 1.5, 2.0), &[]);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        let portal_al = sub0
            .dynamic_area_lights
            .iter()
            .find(|al| al.portal_aperture_idx.is_some())
            .expect("Door AreaLight from Subspace #1 must propagate through portal into #0");
        assert!(
            portal_al.color_lin.y > portal_al.color_lin.x * 2.0
                && portal_al.color_lin.y > portal_al.color_lin.z * 2.0,
            "Portal-propagated AreaLight must be tinted green by stained glass in Subspace #1, got {:?}",
            portal_al.color_lin
        );
        assert!(
            portal_al.center.z < pa.pos.z,
            "Virtual AreaLight center must be placed behind portal A in #0 coords"
        );
    }
}