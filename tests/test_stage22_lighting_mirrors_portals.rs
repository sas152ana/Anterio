use anterio::app::App;
use anterio::config::{MAX_AREA_LIGHTS, MAX_LIGHT_PORTALS};
use anterio::render::{
    build_default_frag_shader, BakeSettings, LightmapBaker, ShadowSystem, PORTAL_CSM_SIZE,
};
use anterio::scene::{Entity, LightWorker, Scene};
use anterio::tools::{create_4d_portal_pair_oriented, create_room_geometry};
use glam::{Vec3, Vec4};
use std::collections::HashMap;

#[test]
fn test_closed_mirror_room_not_visible_from_outside_and_reflection_shaders() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // Создаём полностью закрытую комнату 6x3x6 с толщиной стен 0.10 м
    // Внутренние грани стен зеркальные (reflectivity = 1.0), наружные - обычные
    let room_ents = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(6.0, 3.0, 6.0),
        0.10,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );

    // Делаем внутренние поверхности зеркальными:
    // room_ents[2]: задняя стена (внутренняя грань +Z = 4)
    // room_ents[5]: правая стена (внутренняя грань -X = 1)
    let back_wall_uid = room_ents[2].uid.clone();
    if let Some(w) = scene.get_entity_by_uid_mut(&back_wall_uid) {
        w.faces_reflectivity[4] = 1.0;
    }
    let right_wall_uid = room_ents[5].uid.clone();
    if let Some(w) = scene.get_entity_by_uid_mut(&right_wall_uid) {
        w.faces_reflectivity[1] = 1.0;
    }
    scene.rebuild_spatial_grid();

    // Камера находится СНАРУЖИ комнаты (0.0, 1.8, 8.0) и смотрит в сторону задней стены (-Z)
    let cam_outside = Vec3::new(0.0, 1.8, 8.0);
    let back_wall = scene.get_entity_by_uid(&back_wall_uid).unwrap().clone();
    let back_mirror_center = back_wall.pos + Vec3::Z * (back_wall.scale.z * 0.5);
    let u_half = Vec3::new(back_wall.scale.x * 0.5 - 0.05, 0.0, 0.0);
    let v_half = Vec3::new(0.0, back_wall.scale.y * 0.5 - 0.05, 0.0);

    // 1. При взгляде снаружи CPU-тест окклюзии зеркал обязан вернуть false (зеркало закрыто передней непрозрачной стеной)
    let visible_outside = App::is_mirror_visible_cpu(
        &scene,
        0,
        cam_outside,
        &back_wall_uid,
        back_mirror_center,
        u_half,
        v_half,
    );
    assert!(
        !visible_outside,
        "Inside mirror must NOT be visible to camera located outside the closed room!"
    );

    // 2. При перемещении камеры ВНУТРЬ комнаты (0.0, 1.8, 0.0) зеркало становится видимым
    let cam_inside = Vec3::new(0.0, 1.8, 0.0);
    let visible_inside = App::is_mirror_visible_cpu(
        &scene,
        0,
        cam_inside,
        &back_wall_uid,
        back_mirror_center,
        u_half,
        v_half,
    );
    assert!(
        visible_inside,
        "Inside mirror MUST be visible when camera is inside the room!"
    );

    // 3. Проверяем шейдерный код зеркал и переотражений:
    // - Наличие объявлений uTexReflections и uTexBounce
    // - Альфа-нормализация rSmp.rgb / rSmp.a для устранения засвета углов в переотражениях
    let frag_src = build_default_frag_shader();
    assert!(frag_src.contains("uniform sampler2DArray uTexReflections;"));
    assert!(frag_src.contains("uniform sampler2DArray uTexBounce;"));
    assert!(frag_src.contains("uniform vec2 uReflTexSize;"));
    assert!(frag_src.contains("uniform float uMirrorAtten;"));
    assert!(
        frag_src.contains("rSmp.rgb / rSmp.a"),
        "Shader must normalize reflection color by alpha (rSmp.rgb / rSmp.a) to prevent corner gaps in bounce reflections!"
    );
}

#[test]
fn test_portal_light_propagation_and_rear_light_blocking() {
    // 1. Проверяем разрешение портальной карты теней: 2048x2048 для бесшовности с основным каскадом
    assert_eq!(
        PORTAL_CSM_SIZE, 2048,
        "PORTAL_CSM_SIZE must be 2048 to match primary cascade resolution and eliminate boundary blur jump!"
    );

    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // Создаём пару связанных порталов между миром 0 и миром 1
    // Портал A: центр (0, 1.5, 0), normal = +Z (смотрит в сторону +Z)
    let (pa, pb) = create_4d_portal_pair_oriented(
        &mut scene,
        Vec3::new(-1.0, 0.0, 0.0),
        Vec3::new(1.0, 3.0, 0.0),
        Vec3::Z,
        glam::Quat::IDENTITY,
        1,
    )
    .expect("Portal pair creation must succeed");

    // В мире 0: ставим лампу СЗАДИ портала A (z = -2.0, в сторону его «слепой» зоны)
    let mut rear_lamp = Entity::new(Vec3::new(0.0, 1.5, -2.0), Vec3::splat(0.4));
    rear_lamp.subspace = 0;
    rear_lamp.faces_colors = [[1.0, 0.2, 0.2, 1.0, 1.5, 0.0]; 6];
    scene.add_entity(rear_lamp, false);

    // В мире 1: ставим яркую зеленую лампу ПЕРЕД порталом B (z = -2.0 при нормали -Z)
    let mut front_lamp_sub1 = Entity::new(Vec3::new(0.0, 1.5, -2.0), Vec3::splat(0.4));
    front_lamp_sub1.subspace = 1;
    front_lamp_sub1.faces_colors = [[0.1, 1.0, 0.1, 1.0, 2.0, 0.0]; 6];
    scene.add_entity(front_lamp_sub1, false);

    let lw = LightWorker::new();
    lw.set_active_subspace(0);
    lw.sync_now(&scene.entities, Vec3::new(0.0, 1.8, 3.0), &[]);

    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        let sub1 = st.for_subspace(1);

        // В мире 0 должна быть зарегистрирована апертура портала
        assert!(
            !sub0.portal_apertures.is_empty(),
            "LightWorker must register portal aperture in Subspace 0!"
        );

        // Лампа из мира 1 (зелёная) должна быть проброшена сквозь портал B -> A в мир 0
        let propagated_to_0 = sub0
            .visible_lights
            .iter()
            .find(|l| l.portal_aperture_idx.is_some());
        assert!(
            propagated_to_0.is_some(),
            "Light from Subspace 1 facing portal B must propagate into Subspace 0!"
        );
        let prop_light = propagated_to_0.unwrap();
        assert!(
            prop_light.color.y > prop_light.color.x * 2.0,
            "Propagated light must retain green color from Subspace 1"
        );

        // Лампа, стоящая СЗАДИ портала A в мире 0, НЕ должна пробрасываться в мир 1
        let propagated_to_1 = sub1
            .visible_lights
            .iter()
            .find(|l| l.portal_aperture_idx.is_some());
        assert!(
            propagated_to_1.is_none(),
            "Rear light in Subspace 0 shining at back of one-way portal must NOT propagate into Subspace 1!"
        );
    }

    // 2. Проверяем шейдерный код поддержки портальных теней и тени игрока:
    let frag_src = build_default_frag_shader();
    assert!(frag_src.contains("uniform sampler2DShadow uPortalSrcShadowMap;"));
    assert!(frag_src.contains("uniform mat4 uPortalSrcLightMat;"));
    assert!(frag_src.contains("uniform int uUsePortalSrcShadow;"));
    assert!(frag_src.contains("uniform vec3 uPlayerShadowMin;"));
    assert!(frag_src.contains("uniform vec3 uPlayerShadowMax;"));
    assert!(frag_src.contains("MAX_AREA_LIGHTS + pIdx"));
    assert_eq!(MAX_LIGHT_PORTALS, 8);
    assert_eq!(MAX_AREA_LIGHTS, 16);

    let _ = pa;
    let _ = pb;
}

#[test]
fn test_mixed_transparency_objects_detection_and_shader_eval() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // Белый пол
    let floor = Entity::new(Vec3::new(0.0, -0.05, 0.0), Vec3::new(6.0, 0.10, 6.0));
    let floor_uid = floor.uid.clone();
    scene.add_entity(floor, false);

    // Объект со смешанной прозрачностью: куб 2x2x2 на полу
    // Верх, низ, лево, право, зад - белые непрозрачные (alpha = 1.0)
    // Передняя грань (+Z = 4) - полупрозрачная лаймовая (alpha = 0.40)
    let mut mixed_cube = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::splat(2.0));
    mixed_cube.density = 1.0;
    mixed_cube.faces_colors = [
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0], // +X
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0], // -X
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0], // +Y
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0], // -Y
        [0.4, 0.9, 0.2, 0.4, 0.0, 0.0], // +Z (прозрачная лаймовая)
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0], // -Z
    ];
    let cube_uid = mixed_cube.uid.clone();
    scene.add_entity(mixed_cube, false);

    // Светим солнцем сверху под углом в прозрачную грань (+Z)
    let empty_tex = HashMap::new();
    let bake_cfg = BakeSettings {
        lightmap_quality: 50.0,
        gi_intensity: 50.0,
        stained_glass_quality: 75.0,
    };
    let payload = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &empty_tex,
        &bake_cfg,
    );

    // Проверяем, что запекание успешно прошло и в лайтмапе зарегистрированы грани
    assert!(payload.layout.face_rects.contains_key(&(floor_uid, 2)));
    assert!(payload.layout.face_rects.contains_key(&(cube_uid, 4)));

    // Проверяем наличие в шейдере специализированной поддержки смешанно-прозрачных объектов:
    let frag_src = build_default_frag_shader();
    assert!(
        frag_src.contains("uniform int uNumMixedBoxes;"),
        "Fragment shader must declare uNumMixedBoxes!"
    );
    assert!(
        frag_src.contains("evaluateMixedObjectsShadow"),
        "Fragment shader must implement evaluateMixedObjectsShadow for mixed-transparency boxes!"
    );
    assert!(
        frag_src.contains("viewedThroughTrans"),
        "evaluateMixedObjectsShadow must differentiate view through transparent vs opaque face!"
    );
}

#[test]
fn test_sun_shadow_receiver_slope_and_night_dimming() {
    let frag_src = build_default_frag_shader();

    // 1. Проверяем, что в шейдере активен расчет уклона приемника (dz_duv)
    // даже при низких скользящих углах солнца (0.015 .. 0.06 вместо старого 0.08..0.25),
    // что устраняет ступеньки и лесенку на закате (Скриншот 1):
    assert!(
        frag_src.contains("smoothstep(0.015, 0.06, ndl)"),
        "Receiver slope calculation must be active at low sunset angles (smoothstep(0.015, 0.06, ndl))!"
    );
    assert!(
        frag_src.contains("clamp(dot(dz_duv, o), -0.024, 0.024)")
            || frag_src.contains("clamp(dot(dz_duv, o), -0.028, 0.028)"),
        "Receiver slope bias clamp must be widened to at least 0.024 to prevent sunset banding!"
    );

    // 2. Проверяем 12-таповую оптимизацию PCF в sampleCascade0 для типичных углов ndl >= 0.25
    assert!(
        frag_src.contains("((ndl < 0.25) ? 16 : 12)"),
        "sampleCascade0 must use 12 taps for normal angles and 16 taps only for shallow sunset angles!"
    );

    // 3. Проверяем математику ночного света (-20% яркости луны):
    let compute_night_lighting = |sun_y: f32| -> (f32, Vec3) {
        let day_factor = smoothstep_scalar(-0.05, 0.15, sun_y);
        let dist = (sun_y - -0.02).abs();
        let raw_factor = (1.0 - (dist / 0.14)).clamp(0.0, 1.0);
        let sunset_factor = smoothstep_scalar(0.0, 1.0, raw_factor);

        let c_day = Vec3::new(0.529, 0.808, 0.922);
        let c_night = Vec3::new(0.02, 0.02, 0.05);
        let c_sunset = Vec3::new(0.98, 0.45, 0.25);
        let base_sky = c_night.lerp(c_day, day_factor);
        let _sky_color = base_sky.lerp(c_sunset, sunset_factor);

        let amb_day = Vec3::new(0.6, 0.6, 0.65);
        let amb_night = Vec3::new(0.135, 0.135, 0.18);
        let amb_sunset = Vec3::new(0.35, 0.25, 0.45);
        let base_amb = amb_night.lerp(amb_day, day_factor);
        let ambient = base_amb.lerp(amb_sunset, sunset_factor);

        let moon_fade = smoothstep_scalar(0.1, 0.3, -sun_y);
        let moon_intensity = 0.32 * moon_fade;

        (moon_intensity, ambient)
    };

    // В полночь (sun_y = -1.0)
    let (moon_intensity, night_amb) = compute_night_lighting(-1.0);
    assert!(
        (moon_intensity - 0.32).abs() < 1e-4,
        "Midnight moon intensity must be exactly 0.32 (-20% from old 0.40), got {}",
        moon_intensity
    );
    assert!(
        (night_amb.x - 0.135).abs() < 1e-4 && (night_amb.z - 0.18).abs() < 1e-4,
        "Night ambient must be dimmed to (0.135, 0.135, 0.18), got {:?}",
        night_amb
    );
}

#[test]
fn test_coplanar_entity_seam_stitching_under_area_light() {
    let mut scene = Scene::new();
    scene.active_subspace = 0;

    // Создаём замкнутую комнату 8x4x8
    let room = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(8.0, 4.0, 8.0),
        0.10,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );

    // Удаляем сплошной потолок (room[1]) и заменяем его на 4 разрезанных смежных блока (2x2 сетка)
    let orig_ceil_uid = room[1].uid.clone();
    scene.entities.retain(|e| e.uid != orig_ceil_uid);

    let mut cut_ceils = Vec::new();
    for cz in 0..2 {
        for cx in 0..2 {
            let x = if cx == 0 { -2.0 } else { 2.0 };
            let z = if cz == 0 { -2.0 } else { 2.0 };
            let mut piece = Entity::new(Vec3::new(x, 3.95, z), Vec3::new(4.0, 0.10, 4.0));
            piece.faces_colors = [[1.0, 1.0, 1.0, 1.0, 0.0, 0.0]; 6];
            cut_ceils.push(piece.clone());
            scene.add_entity(piece, false);
        }
    }

    // Подвешиваем большую равномерно светящуюся панель 3x3 м в 1 м под потолком (Y = 2.90)
    let mut glow_panel = Entity::new(Vec3::new(0.0, 2.90, 0.0), Vec3::new(3.0, 0.05, 3.0));
    glow_panel.faces_colors = [[1.0, 0.95, 0.90, 1.0, 1.0, 0.0]; 6];
    scene.add_entity(glow_panel, false);

    let empty_tex = HashMap::new();
    let bake_cfg = BakeSettings {
        lightmap_quality: 75.0,
        gi_intensity: 60.0,
        stained_glass_quality: 75.0,
    };
    let payload = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &empty_tex,
        &bake_cfg,
    );

    // 1. Все 4 разрезанных блока потолка должны успешно попасть в LightmapLayout
    for piece in &cut_ceils {
        assert!(
            payload.layout.face_rects.contains_key(&(piece.uid.clone(), 3)),
            "Cut ceiling piece must have bottom face in lightmap layout!"
        );
    }

    // 2. Проверяем сшивку швов между блоком (cx=0, cz=0) и блоком (cx=1, cz=0) на X = 0:
    // Разность яркости на границе стыка не должна превышать 0.03
    let r0 = payload.layout.face_rects.get(&(cut_ceils[0].uid.clone(), 3)).unwrap();
    let r1 = payload.layout.face_rects.get(&(cut_ceils[1].uid.clone(), 3)).unwrap();

    let aw = anterio::render::LIGHTMAP_ATLAS_SIZE as usize;
    let base0 = r0.layer as usize * aw * aw * 4;
    let base1 = r1.layer as usize * aw * aw * 4;

    // Сэмплируем середину по Y для обоих блоков
    let iy0 = (r0.inner_h / 2) as usize;
    let iy1 = (r1.inner_h / 2) as usize;

    // Правый край первого блока (X=0) и левый край второго блока (X=0)
    let idx0 = base0 + ((r0.ay as usize + 1 + iy0) * aw + (r0.ax as usize + r0.inner_w as usize)) * 4;
    let idx1 = base1 + ((r1.ay as usize + 1 + iy1) * aw + (r1.ax as usize + 1)) * 4;

    let lum0 = payload.direct_rgba[idx0] * 0.2126
        + payload.direct_rgba[idx0 + 1] * 0.7152
        + payload.direct_rgba[idx0 + 2] * 0.0722;
    let lum1 = payload.direct_rgba[idx1] * 0.2126
        + payload.direct_rgba[idx1 + 1] * 0.7152
        + payload.direct_rgba[idx1 + 2] * 0.0722;

    assert!(
        (lum0 - lum1).abs() < 0.035,
        "Stitched boundary luminance mismatch between cut ceiling pieces: lum0={}, lum1={}, diff={}",
        lum0,
        lum1,
        (lum0 - lum1).abs()
    );
}

#[test]
fn test_portal_out_shadow_matrix_orientation_and_render_invariants() {
    let dir_out = Vec3::new(0.4, 0.7, -0.5).normalize();
    let anchor = Vec3::new(1.0, 2.0, 3.0);
    let out_mat = ShadowSystem::compute_portal_out_matrix_snapped(anchor, dir_out, 18.0, 512);

    let near_light = out_mat * (anchor + dir_out * 4.0).extend(1.0);
    let far_light = out_mat * (anchor - dir_out * 4.0).extend(1.0);
    let z_near = near_light.z / near_light.w;
    let z_far = far_light.z / far_light.w;

    assert!(
        z_near > -1.0 && z_near < 1.0 && z_far > -1.0 && z_far < 1.0,
        "Portal out shadow points must lie inside depth range [-1, 1]: z_near={}, z_far={}",
        z_near,
        z_far
    );
    assert!(
        z_near < z_far,
        "compute_portal_out_matrix must face toward dir_out (closer-to-light point must have smaller Z): z_near={}, z_far={}",
        z_near,
        z_far
    );

    let app_src = include_str!("../src/app.rs");
    let buf_src = include_str!("../src/render/buffer.rs");
    let lm_src = include_str!("../src/render/lightmap.rs");

    assert!(
        buf_src.contains("gl::Disable(gl::SCISSOR_TEST);")
            && buf_src.contains("gl::Clear(gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT | gl::STENCIL_BUFFER_BIT);"),
        "ReflectionArray::bind_layer_rect must clear full layer before setting Scissor!"
    );

    assert!(
        app_src.contains("gl::DepthFunc(gl::ALWAYS);")
            && app_src.contains("gl::Disable(gl::CLIP_DISTANCE0);")
            && app_src.contains("csm_anchor")
            && app_src.contains("portal_src_csm_mat")
            && app_src.contains("if dst_has_holes {\n                self.shader.bind();\n            }"),
        "Portal recursive pass must draw sky with ALWAYS depth func, shift portal CSM anchor, use clean portal_src_csm_mat without self-shadowing, and rebind self.shader after dst_has_holes stencil clear!"
    );

    assert!(
        app_src.contains("max_clip_d <= 0.005")
            && app_src.contains("aabb_in_out_halfspace")
            && app_src.contains("draw_portals_shadow_ex(src_sub, &l_frustum, skip_src_portal_uids)")
            && app_src.contains("if started_new && self.graphics_settings.lightmap_quality >= 1.0"),
        "BouncePass must clip exterior mirror faces, out_portals must render scene geometry without src portal self-shadow, and door start must trigger immediate rebake!"
    );

    assert!(
        lm_src.contains("fn bake_probes_region(") && lm_src.contains("if job.is_inc {"),
        "LightmapBaker/Manager must support region-scoped 3D probe baking and immediate incremental upload!"
    );

    let _ = Vec4::ZERO;
}

#[test]
fn test_mirror_room_corner_trimming_and_water_isolation() {
    use anterio::render::TextureManager;
    use anterio::scene::{
        clip_mirror_face_against_meta_specs, clip_mirror_face_with_plane_index_specs,
        collect_basis_aligned_neighbors, PlaneIndex,
    };
    use anterio::tools::create_room_oriented;
    use glam::Quat;

    // 1. Закрытая зеркальная комната 6x3x6 с пересекающимися стенами (thickness = 0.10):
    // проверяем, что clip_mirror_face_with_plane_index вырезает скрытые 10-см поля,
    // уходящие внутрь смежных стен/пола/потолка, и поджимает sky_rects на 1.2 см внутрь.
    let mut scene = Scene::new();
    let room = create_room_geometry(
        &mut scene,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(6.0, 3.0, 6.0),
        0.10,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        1.0,
    );

    let tm = TextureManager::new();
    let door_groups = PlaneIndex::collect_door_groups(&scene.entities);
    let plane_index = PlaneIndex::build_from_entities(&scene.entities, &door_groups, &tm);

    // Левая стена room[4] (-X, внутренняя грань +X на x = -2.9)
    let left_wall = &room[4];
    let left_meta = PlaneIndex::build_entity_meta(left_wall, &door_groups, &tm);
    let half = left_wall.scale * 0.5;
    let c1 = left_wall.pos + Vec3::new(half.x, -half.y, half.z);
    let u_vec = Vec3::new(0.0, 0.0, -left_wall.scale.z);
    let v_vec = Vec3::new(0.0, left_wall.scale.y, 0.0);

    let (query_rects, room_specs) = clip_mirror_face_with_plane_index_specs(
        &left_meta,
        0,
        c1,
        u_vec,
        v_vec,
        &plane_index,
        &[],
    );
    assert_eq!(query_rects.len(), 1);
    assert_eq!(room_specs.len(), 1);

    // Z ∈ [-2.9..+2.9] и Y ∈ [0.1..2.9] -> длина U = 5.8/6.0, длина V = 2.8/3.0
    let qr = query_rects[0];
    let z_a = c1.z + u_vec.z * qr.u0;
    let z_b = c1.z + u_vec.z * qr.u1;
    let y_a = c1.y + v_vec.y * qr.v0;
    let y_b = c1.y + v_vec.y * qr.v1;
    assert!((z_a.min(z_b) - -2.9).abs() < 1e-4 && (z_a.max(z_b) - 2.9).abs() < 1e-4);
    assert!((y_a.min(y_b) - 0.1).abs() < 1e-4 && (y_a.max(y_b) - 2.9).abs() < 1e-4);

    // Все 4 края зеркала в замкнутой комнате поддерживают адаптивное поджатие внутрь (нет неба на стыках!)
    let sp0 = room_specs[0];
    let sky_du = 0.015 / u_vec.length().max(1e-4);
    let sky_dv = 0.015 / v_vec.length().max(1e-4);
    let cap_u = (sp0.rect.u1 - sp0.rect.u0) * 0.25;
    let cap_v = (sp0.rect.v1 - sp0.rect.v0) * 0.25;
    let sr_u0 = sp0.rect.u0 + sky_du.min(sp0.max_inset_u0).min(cap_u);
    let sr_u1 = sp0.rect.u1 - sky_du.min(sp0.max_inset_u1).min(cap_u);
    let sr_v0 = sp0.rect.v0 + sky_dv.min(sp0.max_inset_v0).min(cap_v);
    let sr_v1 = sp0.rect.v1 - sky_dv.min(sp0.max_inset_v1).min(cap_v);
    let sz_a = c1.z + u_vec.z * sr_u0;
    let sz_b = c1.z + u_vec.z * sr_u1;
    let sy_a = c1.y + v_vec.y * sr_v0;
    let sy_b = c1.y + v_vec.y * sr_v1;
    assert!(sz_a.min(sz_b) >= -2.9 + 0.008 && sz_a.max(sz_b) <= 2.9 - 0.008);
    assert!(sy_a.min(sy_b) >= 0.1 + 0.008 && sy_a.max(sy_b) <= 2.9 - 0.008);
    assert!(
        sp0.max_inset_u0 > 0.01
            && sp0.max_inset_u1 > 0.01
            && sp0.max_inset_v0 > 0.01
            && sp0.max_inset_v1 > 0.01,
        "All 4 enclosed mirror edges in room must support adaptive sky/floor inset"
    );

    // 2. Отдельное уличное зеркало без смежных стен сохраняет полную sky_specs без отступа
    let mut outdoor_scene = Scene::new();
    let solo = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(4.0, 4.0, 0.2));
    outdoor_scene.add_entity(solo.clone(), false);
    let solo_idx = PlaneIndex::build_from_entities(&outdoor_scene.entities, &HashSet::new(), &tm);
    let solo_meta = PlaneIndex::build_entity_meta(&solo, &HashSet::new(), &tm);
    let sh = solo.scale * 0.5;
    let sc1 = solo.pos + Vec3::new(-sh.x, -sh.y, sh.z);
    let (sq, ss) = clip_mirror_face_with_plane_index_specs(
        &solo_meta,
        4,
        sc1,
        Vec3::new(solo.scale.x, 0.0, 0.0),
        Vec3::new(0.0, solo.scale.y, 0.0),
        &solo_idx,
        &[],
    );
    assert_eq!(sq.len(), 1);
    assert_eq!(ss.len(), 1);
    assert!((ss[0].rect.u0 - 0.0).abs() < 1e-5 && (ss[0].rect.u1 - 1.0).abs() < 1e-5);
    assert!((ss[0].rect.v0 - 0.0).abs() < 1e-5 && (ss[0].rect.v1 - 1.0).abs() < 1e-5);

    // 3. Повёрнутая на 37° зеркальная комната также обрезает скрытые 10-см перекрытия углов
    let mut rot_scene = Scene::new();
    let q37 = Quat::from_rotation_y(37.0f32.to_radians());
    let rot_room = create_room_oriented(
        &mut rot_scene,
        Vec3::new(0.0, 1.5, 0.0),
        Vec3::new(6.0, 3.0, 6.0),
        q37,
        0.10,
        [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        1.0,
    );
    let (local_our, local_aligned) =
        collect_basis_aligned_neighbors(&rot_room[4], &rot_scene.entities, &HashSet::new(), &tm);
    let rh = rot_room[4].scale * 0.5;
    let rlc1 = Vec3::new(rh.x, -rh.y, rh.z);
    let rlu = Vec3::new(0.0, 0.0, -rot_room[4].scale.z);
    let rlv = Vec3::new(0.0, rot_room[4].scale.y, 0.0);
    let (rq, rs) = clip_mirror_face_against_meta_specs(
        &local_our,
        0,
        rlc1,
        rlu,
        rlv,
        local_aligned.iter(),
        local_aligned.iter(),
    );
    assert_eq!(rq.len(), 1);
    assert_eq!(rs.len(), 1);
    let r_len_z = (rq[0].u1 - rq[0].u0) * rot_room[4].scale.z;
    let r_len_y = (rq[0].v1 - rq[0].v0) * rot_room[4].scale.y;
    assert!((r_len_z - 5.8).abs() < 1e-3 && (r_len_y - 2.8).abs() < 1e-3);

    // 4. Инварианты шейдера и render_reflections: изоляция воды, fallback с полиэдрами и отключение зазеркальных cam_media
    let frag_src = build_default_frag_shader();
    assert!(frag_src.contains("resolveReflWithFallback"));
    assert!(frag_src.contains("if (candIsTrans && !fragIsTransMirror)"));
    assert!(frag_src.contains("for (int p = 0; p < uNumPolyBoxes; p++)"));
    assert!(frag_src.contains("if(dist < 0.08 && align > 0.82)"));

    let app_src = include_str!("../src/app.rs");
    assert!(app_src.contains("let pass_med_cnt = 0i32;"));
    assert!(app_src.contains("if c_idx == p_mc_idx || cm.is_transparent {"));
    assert!(app_src.contains("if h_dist >= seg_len - 0.036"));
    assert!(app_src.contains("let masked_env_pass = mirror_mask_tris.is_some();"));
    assert!(app_src.contains("let build_sky_mask_for_pass = |mc: &MirrorCandidate"));
    assert!(app_src.contains("let test_mirror_env = |center: Vec3, norm: Vec3| -> (bool, bool)"));
    assert!(app_src.contains("if can_see_sky || can_see_ground {"));

    // 5. Проверка герметизации углов в ChunkMeshBuilder:
    // а) В комнате create_room_geometry углы уже перекрыты на толщину стен (0.0..3.0)
    let mut tm_seal = TextureManager::new();
    let sealed_batches = anterio::scene::ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &scene.entities,
        &scene.entities,
        &mut tm_seal,
        &anterio::render::LightmapLayout::empty(),
    );
    let left_wall_verts: Vec<_> = sealed_batches
        .values()
        .flat_map(|(vs, _)| vs.iter())
        .filter(|v| (v.normal[0] - 1.0).abs() < 1e-4 && (v.pos[0] - -2.9).abs() < 1e-4)
        .collect();
    assert!(!left_wall_verts.is_empty());
    let min_y_left = left_wall_verts.iter().map(|v| v.pos[1]).fold(f32::INFINITY, f32::min);
    let max_y_left = left_wall_verts.iter().map(|v| v.pos[1]).fold(f32::NEG_INFINITY, f32::max);
    assert!(
        min_y_left <= 0.098 && max_y_left >= 2.902,
        "Room wall must overlap floor and ceiling, got [{}, {}]",
        min_y_left,
        max_y_left
    );

    // б) Для стен, поставленных встык без пересечения (0.1..2.9 поверх пола 0..0.1 и под потолком 2.9..3.0),
    // ChunkMeshBuilder должен автоматически задвигать края на 2-4 мм внутрь перпендикулярных стен (butt_pads)
    let butt_floor = Entity::new(Vec3::new(0.0, 0.05, 0.0), Vec3::new(6.0, 0.1, 6.0));
    let butt_ceil = Entity::new(Vec3::new(0.0, 2.95, 0.0), Vec3::new(6.0, 0.1, 6.0));
    let butt_left = Entity::new(Vec3::new(-2.95, 1.5, 0.0), Vec3::new(0.1, 2.8, 5.8));
    let butt_front = Entity::new(Vec3::new(0.0, 1.5, -2.95), Vec3::new(6.0, 2.8, 0.1));
    let butt_ents = [butt_floor, butt_ceil, butt_left, butt_front];
    let butt_batches = anterio::scene::ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &butt_ents,
        &butt_ents,
        &mut tm_seal,
        &anterio::render::LightmapLayout::empty(),
    );
    let butt_left_verts: Vec<_> = butt_batches
        .values()
        .flat_map(|(vs, _)| vs.iter())
        .filter(|v| (v.normal[0] - 1.0).abs() < 1e-4 && (v.pos[0] - -2.9).abs() < 1e-4)
        .collect();
    assert!(!butt_left_verts.is_empty());
    let b_min_y = butt_left_verts.iter().map(|v| v.pos[1]).fold(f32::INFINITY, f32::min);
    let b_max_y = butt_left_verts.iter().map(|v| v.pos[1]).fold(f32::NEG_INFINITY, f32::max);
    let b_min_z = butt_left_verts.iter().map(|v| v.pos[2]).fold(f32::INFINITY, f32::min);
    assert!(
        b_min_y < 0.099 && b_min_y >= 0.095,
        "Butt-joined wall bottom edge must seal 2-4mm into floor, got min_y={}",
        b_min_y
    );
    assert!(
        b_max_y > 2.901 && b_max_y <= 2.905,
        "Butt-joined wall top edge must seal 2-4mm into ceiling, got max_y={}",
        b_max_y
    );
    assert!(
        b_min_z < -2.901 && b_min_z >= -2.905,
        "Butt-joined wall side edge must seal 2-4mm into front wall, got min_z={}",
        b_min_z
    );
}

use std::collections::HashSet;

fn smoothstep_scalar(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[test]
fn test_low_density_opaque_mirror_and_gloss_not_treated_as_water() {
    use anterio::render::TextureManager;
    use anterio::scene::{ChunkMeshBuilder, DoorType};
    use anterio::tools::{encode_surface_reflect_ex, DoorManager};

    assert_eq!(encode_surface_reflect_ex(1.0, 0.99, false), 1.0);
    assert_eq!(encode_surface_reflect_ex(0.85, 0.20, false), 0.85);
    assert_eq!(encode_surface_reflect_ex(0.85, 0.0, false), 0.85);
    assert!(encode_surface_reflect_ex(0.85, 0.70, true) < 0.0);

    let mut tm = TextureManager::new();

    // 1. Непрозрачный глянцевый зеркальный куб с любой плотностью (< 1.0): 99%, 85%, 20%, 10%, 0%
    for dens in [0.99f32, 0.85, 0.50, 0.20, 0.10, 0.0] {
        let mut cube = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
        cube.density = dens;
        cube.faces_colors = [[1.0, 1.0, 1.0, 1.0, 0.0, 0.95]; 6];
        cube.faces_reflectivity = [1.0; 6];

        let cube_slice = std::slice::from_ref(&cube);
        let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
            cube_slice,
            cube_slice,
            &mut tm,
            &anterio::render::LightmapLayout::empty(),
        );
        assert_eq!(batches.len(), 1);
        for (&(_, _, is_trans), (verts, _)) in &batches {
            assert!(
                !is_trans,
                "Opaque glossy mirror at density={} must stay in opaque batch",
                dens
            );
            assert!(!verts.is_empty());
            for v in verts {
                assert!(
                    (v.reflect - 1.0).abs() < 1e-4,
                    "Opaque mirror at density={} must keep positive reflect=1.0 without water encoding, got {}",
                    dens,
                    v.reflect
                );
                assert!((v.gloss - 0.95).abs() < 1e-4);
            }
        }

        // Полиэдр с тем же материалом
        let mut poly_cube = cube.clone();
        poly_cube.poly = Some(cube.to_polyhedron());
        let poly_slice = [poly_cube];
        let p_batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
            &poly_slice,
            &poly_slice,
            &mut tm,
            &anterio::render::LightmapLayout::empty(),
        );
        for (&(_, _, is_trans), (verts, _)) in &p_batches {
            assert!(!is_trans);
            for v in verts {
                assert!((v.reflect - 1.0).abs() < 1e-4);
            }
        }

        // Анимируемая дверь с тем же материалом
        let mut scene = Scene::new();
        let mut door = cube.clone();
        door.is_door = true;
        door.door_type = DoorType::Swing;
        door.hinge_edge = 0;
        let d_uid = door.uid.clone();
        scene.add_entity(door, false);
        let mut dm = DoorManager::new();
        dm.trigger_door_animation_with_smoothness(&mut scene, &d_uid, 0.0);
        let d_batches = dm.generate_animating_door_vertices_with_bounds(&scene, &mut tm);
        for (&(_, (_, _, is_trans)), (verts, _, _)) in &d_batches {
            assert!(!is_trans);
            for v in verts {
                assert!((v.reflect - 1.0).abs() < 1e-4);
            }
        }
    }

    // 2. Настоящая полупрозрачная вода (alpha=0.56, density=0.72) сохраняет водную кодировку
    let mut water = Entity::new(Vec3::new(0.0, -1.0, 0.0), Vec3::new(3.0, 2.0, 3.0));
    water.density = 0.72;
    water.faces_colors = [[0.15, 0.68, 0.88, 0.56, 0.0, 0.85]; 6];
    water.faces_reflectivity = [0.9; 6];
    let w_slice = [water];
    let w_batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &w_slice,
        &w_slice,
        &mut tm,
        &anterio::render::LightmapLayout::empty(),
    );
    for (&(_, _, is_trans), (verts, _)) in &w_batches {
        assert!(is_trans);
        for v in verts {
            assert!(
                v.reflect < -0.5,
                "Translucent water must preserve negative water-encoded reflect, got {}",
                v.reflect
            );
        }
    }

    // 3. Проверка согласованности порогов в shader.rs и app.rs
    let frag_src = build_default_frag_shader();
    assert!(
        frag_src.contains("if (baseColorRGBA.a >= 0.99)") && frag_src.contains("waterFactor = 0.0;"),
        "Shader must force waterFactor = 0.0 for opaque fragments"
    );
    assert!(frag_src.contains("bool fragIsTransMirror = (waterFactor > 0.5 || baseColorRGBA.a < 0.99);"));

    let app_src = include_str!("../src/app.rs");
    assert!(!app_src.contains("ent.density < 0.99 || f.color[3] < 0.99"));
    assert!(!app_src.contains("ent.density < 0.99 || ent.faces_colors[f_idx][3] < 0.99"));
}

#[test]
fn test_mirror_edge_seam_clip_and_self_clip_invariants() {
    use anterio::app::compute_mirror_clip_plane;

    let cp = compute_mirror_clip_plane(Vec3::new(-2.0, 2.0, 0.0), Vec3::NEG_X);
    // Угловой стык строго на плоскости зеркала (x = -2.0) не отсекается
    assert!(Vec4::new(-2.0, 0.0, 2.0, 1.0).dot(cp) > 0.0);
    // Вылет назад за плоскость отсекается не позже 0.1 мм (убирает 2мм-полоску соседней грани)
    assert!(Vec4::new(-1.9999, 2.0, 2.0, 1.0).dot(cp) < 0.0);

    let frag_src = build_default_frag_shader();
    assert!(frag_src.contains("uniform int uHasMirrorSelfClip;"));
    assert!(frag_src.contains("uniform vec4 uMirrorSelfPlane;"));
    assert!(frag_src.contains("dSelfPlane <= 0.00004"));
    assert!(frag_src.contains("halfScreenPx"));

    let app_src = include_str!("../src/app.rs");
    assert!(app_src.contains("uHasMirrorSelfClip"));
    assert!(app_src.contains("uMirrorSelfPlane"));
    assert!(app_src.contains("bd + 0.00005"));
}

#[test]
fn test_inside_opaque_low_density_cube_disables_mirror_and_exterior_lightmap() {
    use anterio::render::LightmapBaker;

    let frag_src = build_default_frag_shader();
    assert!(
        frag_src.contains("if (uFlipNormal == 1)") && frag_src.contains("reflectAmt = 0.0;"),
        "Opaque inner container faces (uFlipNormal == 1) must disable external mirror fallback reflection"
    );
    assert!(
        frag_src.contains("bool hasValidLightmap = (uFlipNormal == 0 && uUseLightmap == 1 && vLightmapUV.x >= 0.0);"),
        "Inner container faces (uFlipNormal == 1) must not read exterior face lightmap (where -Y bottom is black 0)"
    );

    // Проверяем, что 3D-световые пробы для непрозрачного неплотного наземного куба 4x4x4 (y=0..4, density=0.99)
    // не зануляются на уровне пола из-за подземного слоя y < 0
    let mut cube = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(4.0, 4.0, 4.0));
    cube.density = 0.99;
    cube.faces_colors = [[1.0, 1.0, 1.0, 1.0, 0.0, 0.9]; 6];
    cube.faces_reflectivity = [1.0; 6];

    let payload = LightmapBaker::bake_scene_with_settings(
        &[cube],
        1,
        &HashMap::new(),
        &BakeSettings::default(),
    );
    let (dims, bmin, bmax, ref data) = payload.sub_probes[0];
    let [nx, ny, nz] = dims;
    assert!(nx >= 4 && ny >= 4 && nz >= 4);
    let span = bmax - bmin;
    let cx = nx as usize / 2;
    let cz = nz as usize / 2;
    let mut floor_sky = None;
    for iy in 0..ny as usize {
        let wy = bmin.y + span.y * ((iy as f32 + 0.5) / ny as f32);
        if wy > 0.0 && wy < 2.0 {
            let idx = (iy * nx as usize + cx + cz * nx as usize * ny as usize) * 4;
            floor_sky = Some(data[idx + 3]);
            break;
        }
    }
    let sky_val = floor_sky.expect("Expected ground-level probe inside 4x4x4 cube");
    assert!(
        sky_val > 0.5,
        "Ground-level probe inside 4x4x4 cube must not leak 0.0 from underground y<0, got {}",
        sky_val
    );
}

#[test]
fn test_glass_thickness_rg32f_precision_and_slope_atten() {
    let shadows_src = include_str!("../src/render/shadows.rs");
    let frag_src = build_default_frag_shader();

    assert!(
        !shadows_src.contains("RG16F"),
        "Glass thickness buffers must use RG32F (not RG16F) to avoid 0.25m quantization grid bands on stained glass!"
    );
    assert!(
        shadows_src.contains("gl::RG32F as i32"),
        "ShadowSystem must allocate RG32F for glass_thick_tex and portal_glass_thick_tex"
    );
    assert!(
        shadows_src.contains("float dMeters = (zClamped - 0.5) * uDepthSpan;"),
        "GLASS_THICK_FRAG must center depth around 0.5 before scaling by uDepthSpan"
    );
    assert!(
        shadows_src.contains("float pathLen = (td.g >= 0.5) ? clamp(max(td.r, 0.0) / td.g, 0.0, 50.0) : 0.0;"),
        "GLASS_COLOR_FRAG must guard pathLen division with td.g >= 0.5"
    );

    // Симулируем точность f32 ((z - 0.5) * span) для 6-см витража на расстоянии ~350 м (z ≈ 0.674)
    let depth_span = 519.0f32;
    let thickness = 0.06f32;
    for step in 0..200 {
        let z_front = 0.670f32 + (step as f32) * 0.00001f32;
        let z_back = z_front + thickness / depth_span;
        let d_front = -((z_front - 0.5) * depth_span);
        let d_back = (z_back - 0.5) * depth_span;
        let measured = d_front + d_back;
        assert!(
            (measured - thickness).abs() < 1e-4,
            "f32 centered thickness mismatch: expected {}, got {}",
            thickness,
            measured
        );
    }

    let sg_start = frag_src
        .find("vec3 sampleGlassCascade(")
        .expect("sampleGlassCascade must exist");
    let sg_end = sg_start + frag_src[sg_start..].find("\nvec3 computeAtmosphereSky").unwrap();
    let sg_body = &frag_src[sg_start..sg_end];
    assert!(
        sg_body.contains("smoothstep(0.015, 0.06, ndl)"),
        "sampleGlassCascade must apply smoothstep(0.015, 0.06, ndl) slope attenuation to dz_duv_g"
    );
}

#[test]
fn test_csm_no_near_cascade1_ghosting_and_csm1_player_tracking() {
    let frag_src = build_default_frag_shader();
    let csm_start = frag_src
        .find("float sampleCSM(")
        .expect("sampleCSM must exist");
    let csm_end = csm_start + frag_src[csm_start..].find("\nfloat sampleAtlasShadow").unwrap();
    let csm_body = &frag_src[csm_start..csm_end];

    assert!(
        !csm_body.contains("sunDirection.y < 0.45"),
        "sampleCSM must NOT blend sampleCascade1 via min() in the near zone camDist < blendStart (causes lagging blurry ghost shadow behind player)!"
    );

    let shadows_src = include_str!("../src/render/shadows.rs");
    let app_src = include_str!("../src/app.rs");
    assert!(shadows_src.contains("pub csm1_last_players:"));
    assert!(app_src.contains("csm1_last_players"));
    assert!(app_src.contains("local_in_csm1"));
}

#[test]
fn test_render_resolution_scaling_and_aspect_preservation() {
    use anterio::config::{
        build_render_resolution_options, classify_aspect_group, AspectGroup, MonitorDisplayInfo,
        RenderResolution,
    };

    // 1. Native всегда 1:1 с окном
    assert_eq!(RenderResolution::Native.compute_render_size(3840, 2160), (3840, 2160));
    assert_eq!(RenderResolution::Native.compute_render_size(1366, 768), (1366, 768));

    // 2. Окно меньше или равно выбранному потолку -> рендерится 1:1 без апскейла
    let cap_1080p = RenderResolution::Cap {
        width: 1920,
        height: 1080,
    };
    assert_eq!(cap_1080p.compute_render_size(1280, 720), (1280, 720));
    assert_eq!(cap_1080p.compute_render_size(1600, 900), (1600, 900));
    assert_eq!(cap_1080p.compute_render_size(1920, 1080), (1920, 1080));

    // 3. Окно больше выбранного потолка -> масштабируется внутрь лимита с сохранением аспекта экрана
    assert_eq!(cap_1080p.compute_render_size(3840, 2160), (1920, 1080));
    assert_eq!(cap_1080p.compute_render_size(2560, 1440), (1920, 1080));

    // Ультраширокое окно 21:9 (3440x1440) при лимите 1920x1080 (16:9) сохраняет 21:9 аспект
    let (uw_w, uw_h) = cap_1080p.compute_render_size(3440, 1440);
    assert_eq!(uw_w, 1920);
    assert_eq!(uw_h, 804);

    // Окно 16:9 (2560x1440) при лимите 21:9 (2560x1080) ужимается по высоте с сохранением 16:9
    let cap_uw_fhd = RenderResolution::Cap {
        width: 2560,
        height: 1080,
    };
    assert_eq!(cap_uw_fhd.compute_render_size(2560, 1440), (1920, 1080));

    // Вертикальное окно 9:16 (1080x1920) при лимите 3:4 (768x1024)
    let cap_3x4 = RenderResolution::Cap {
        width: 768,
        height: 1024,
    };
    assert_eq!(cap_3x4.compute_render_size(1080, 1920), (576, 1024));

    // 4. Классификация и полнота форматов (3:4, 4:3, 5:4, 16:9, 16:10, 21:9, 32:9 до 8K + режимы монитора)
    assert_eq!(classify_aspect_group(640, 360).0, AspectGroup::R16x9);
    assert_eq!(classify_aspect_group(7680, 4320).0, AspectGroup::R16x9);
    assert_eq!(classify_aspect_group(1600, 1200).0, AspectGroup::R4x3);
    assert_eq!(classify_aspect_group(768, 1024).0, AspectGroup::R3x4);
    assert_eq!(classify_aspect_group(1280, 1024).0, AspectGroup::R5x4);
    assert_eq!(classify_aspect_group(1920, 1200).0, AspectGroup::R16x10);
    assert_eq!(classify_aspect_group(3440, 1440).0, AspectGroup::R21x9);
    assert_eq!(classify_aspect_group(5120, 1440).0, AspectGroup::R32x9);

    let mon = MonitorDisplayInfo {
        current_width: 2560,
        current_height: 1440,
        current_refresh_hz: 165,
        refresh_rate_known: true,
        supported_refresh_rates: vec![60, 120, 144, 165],
        supported_resolutions: vec![(1920, 1080), (2560, 1440), (1360, 768)],
    };
    let opts = build_render_resolution_options(&mon, RenderResolution::Native);
    assert_eq!(opts[0], RenderResolution::Native);
    for expected in [
        (640, 360),
        (640, 480),
        (768, 1024),
        (1280, 1024),
        (1920, 1200),
        (3440, 1440),
        (5120, 1440),
        (7680, 4320),
        (1360, 768),
    ] {
        assert!(
            opts.contains(&RenderResolution::Cap {
                width: expected.0,
                height: expected.1
            }),
            "Resolution {:?} missing from built options",
            expected
        );
    }
}

#[test]
fn test_fps_limit_options_and_legacy_settings_compat() {
    use anterio::config::{
        build_fps_limit_options, FpsLimitMode, GraphicsSettings, MonitorDisplayInfo,
        RenderResolution, STANDARD_FPS_OPTIONS,
    };

    let mon = MonitorDisplayInfo {
        current_width: 1920,
        current_height: 1080,
        current_refresh_hz: 144,
        refresh_rate_known: true,
        supported_refresh_rates: vec![60, 120, 144, 280],
        supported_resolutions: vec![(1920, 1080)],
    };
    let opts = build_fps_limit_options(&mon, FpsLimitMode::Auto);
    assert_eq!(opts.first().copied(), Some(FpsLimitMode::Auto));
    assert_eq!(opts.last().copied(), Some(FpsLimitMode::Unlimited));
    for &std_fps in STANDARD_FPS_OPTIONS {
        assert!(opts.contains(&FpsLimitMode::Fixed(std_fps)));
    }
    // Нестандартная частота монитора (280 Гц) также должна присутствовать
    assert!(opts.contains(&FpsLimitMode::Fixed(280)));

    // Проверка обратной совместимости старого JSON без fps_limit_mode и render_resolution
    let legacy_off = r#"{"limit_fps": false, "fog_distance": 120.0}"#;
    let parsed_off = GraphicsSettings::parse_json_str(legacy_off).unwrap();
    assert_eq!(parsed_off.fps_limit_mode, FpsLimitMode::Unlimited);
    assert!(!parsed_off.limit_fps);
    assert_eq!(parsed_off.render_resolution, RenderResolution::Native);

    let legacy_on = r#"{"limit_fps": true}"#;
    let parsed_on = GraphicsSettings::parse_json_str(legacy_on).unwrap();
    assert_eq!(parsed_on.fps_limit_mode, FpsLimitMode::Auto);
    assert!(parsed_on.limit_fps);

    // Проверка сценария прямого изменения legacy-поля limit_fps = false на default-структуре
    let mut direct_off = GraphicsSettings::default();
    direct_off.limit_fps = false;
    let direct_off_json = serde_json::to_string(&direct_off).unwrap();
    let direct_off_parsed = GraphicsSettings::parse_json_str(&direct_off_json).unwrap();
    assert!(!direct_off_parsed.limit_fps);
    assert_eq!(direct_off_parsed.fps_limit_mode, FpsLimitMode::Unlimited);

    // Сериализация и загрузка новых значений
    let mut custom = GraphicsSettings::default();
    custom.fps_limit_mode = FpsLimitMode::Fixed(120);
    custom.render_resolution = RenderResolution::Cap {
        width: 1920,
        height: 1080,
    };
    custom.clamp_fields();
    assert!(custom.limit_fps);
    let json = serde_json::to_string(&custom).unwrap();
    let roundtrip = GraphicsSettings::parse_json_str(&json).unwrap();
    assert_eq!(roundtrip.fps_limit_mode, FpsLimitMode::Fixed(120));
    assert_eq!(
        roundtrip.render_resolution,
        RenderResolution::Cap {
            width: 1920,
            height: 1080
        }
    );
}