use std::io::Cursor;

use glam::{Vec2, Vec3, Vec4};

use anterio::app::{
    build_poly_hole_stencil_verts, clamp_portal_lantern_hand_pos, compute_mirror_clip_plane,
};
use anterio::camera::{CameraManager, FpsCamera};
use anterio::io::ProjectFile;
use anterio::math::point_in_convex_polygon_2d;
use anterio::net::{
    NetAppearance, PlayerRole, RemotePlayerInfo, RemotePlayerInterpolator, RemotePlayerState,
};
use anterio::physics::PlayerPhysics;
use anterio::render::{
    build_default_frag_shader, PlayerAnimState, PlayerAppearance, PlayerModelBuilder,
    PlayerRenderState, TextLabel, TextureManager,
};
use anterio::scene::{
    ChunkMeshBuilder, DoorType, Entity, LightWorker, PolyFace, PolyhedronData, Scene, UvData,
};
use anterio::tools::{create_polyhedron_hole, create_room_oriented, DoorManager};
use anterio::ui::FileDialog;

#[test]
fn test_shader_nan_guards_and_bloom_sanitizer() {
    let frag = build_default_frag_shader();
    assert!(
        !frag.contains("pow(max(glassColor, vec3(0.0)), vec3(2.2))"),
        "glassColor pow base must be >= 1e-4 to avoid NaN"
    );
    assert!(
        !frag.contains("pow(max(baseColorRGBA.rgb, vec3(0.0)), vec3(2.2))"),
        "albedo pow base must be >= 1e-4 to avoid NaN"
    );
    assert!(
        frag.contains("hLenSq > 1e-6"),
        "Specular half-vector must check length before normalizing"
    );
    assert!(
        frag.contains("isnan(outColor.r)"),
        "Fragment shader must sanitize NaN/Inf before writing HDR buffer"
    );
    assert!(
        frag.contains("rayPolyIntersect(ro_sun, sunDirNorm, invR_sun, p, -0.001"),
        "sunVis polyhedron check must not expand planes outward into self-shadowing"
    );

    let post_src = include_str!("../src/render/postprocess.rs");
    assert!(
        post_src.contains("sanitizeHdr"),
        "Bloom prefilter must sanitize NaN/Inf inputs"
    );
    assert!(
        post_src.contains("sanitizeColor"),
        "Composite FXAA shader must sanitize NaN/Inf inputs"
    );

    let shadows_src = include_str!("../src/render/shadows.rs");
    assert!(
        !shadows_src.contains("pow(max(glassColor, vec3(0.0)), vec3(2.2))"),
        "Stained glass shadow shader must guard pow(0.0, 2.2)"
    );
}

#[test]
fn test_poly_door_animation_winding_fix_and_generation() {
    let mut scene = Scene::new();
    let mut ent = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(2.0, 3.0, 0.2));
    ent.is_door = true;
    ent.door_type = DoorType::Swing;
    ent.hinge_edge = 0;

    // Треугольная призма с намеренно перевёрнутым порядком индексов на одной из граней
    let verts = vec![
        [-1.0, -1.5, 0.1],
        [1.0, -1.5, 0.1],
        [0.0, 1.5, 0.1],
        [-1.0, -1.5, -0.1],
        [1.0, -1.5, -0.1],
        [0.0, 1.5, -0.1],
    ];
    let faces = vec![
        PolyFace {
            indices: vec![0, 2, 1], // Clockwise relative to +Z -> must be flipped by door.rs
            normal: [0.0, 0.0, 1.0],
            color: [0.9, 0.8, 0.7, 1.0, 0.0, 0.2],
            texture: None,
            uv_data: UvData::default(),
            tiling: false,
            reflectivity: 0.0,
            uv_origin: [-1.0, -1.5, 0.1],
            uv_u: [2.0, 0.0, 0.0],
            uv_v: [0.0, 3.0, 0.0],
        },
        PolyFace {
            indices: vec![3, 4, 5],
            normal: [0.0, 0.0, -1.0],
            color: [0.9, 0.8, 0.7, 1.0, 0.0, 0.2],
            texture: None,
            uv_data: UvData::default(),
            tiling: false,
            reflectivity: 0.0,
            uv_origin: [-1.0, -1.5, -0.1],
            uv_u: [2.0, 0.0, 0.0],
            uv_v: [0.0, 3.0, 0.0],
        },
    ];
    ent.poly = Some(PolyhedronData { verts, faces });
    let uid = ent.uid.clone();
    scene.add_entity(ent, false);

    let mut door_mgr = DoorManager::new();
    door_mgr.trigger_door_animation_with_smoothness(&mut scene, &uid, 0.8);
    assert_eq!(door_mgr.door_animations.len(), 1);
    door_mgr.update(&mut scene, 0.05);

    let mut tex_mgr = TextureManager::new();
    let batches = door_mgr.generate_animating_door_vertices_with_bounds(&scene, &mut tex_mgr);
    let total_verts: usize = batches.values().map(|(v, _, _)| v.len()).sum();
    assert_eq!(total_verts, 6);

    let door_src = include_str!("../src/tools/door.rs");
    assert!(
        door_src.contains("(p1 - p0).cross(p2 - p0).dot(rot_norm) < 0.0"),
        "door.rs must verify winding orientation of polyhedron door triangles"
    );
}

#[test]
fn test_furry_model_calm_tail_speed_and_teleport_anim() {
    let mut anim = PlayerAnimState::new();
    anim.reset(Vec3::new(0.0, 1.8, 0.0), 0.0);

    // 1. Стояние 1 секунду -> ~2.7 рад
    let mut p = Vec3::new(0.0, 1.8, 0.0);
    for _ in 0..50 {
        anim.update(p, 0.0, true, false, false, 0.0, false, 0.02);
    }
    let idle_delta = anim.tail_phase;
    assert!(
        (idle_delta - 2.7).abs() < 0.15,
        "Expected ~2.7 rad/s tail speed when idle, got {}",
        idle_delta
    );

    // 2. Бег 1 секунду (10 м/с) -> плавное ускорение без 8x скачка
    let mut anim_run = PlayerAnimState::new();
    anim_run.reset(Vec3::new(0.0, 1.8, 0.0), 0.0);
    let mut prev_tail = 0.0f32;
    let mut total_tail_run = 0.0f32;
    p = Vec3::new(0.0, 1.8, 0.0);
    for _ in 0..50 {
        p.x += 10.0 * 0.02;
        anim_run.update(p, 0.0, true, false, false, 0.6, true, 0.02);
        let step = (anim_run.tail_phase - prev_tail).rem_euclid(std::f32::consts::TAU);
        total_tail_run += step;
        prev_tail = anim_run.tail_phase;
    }
    assert!(
        total_tail_run > 3.2 && total_tail_run < 5.5,
        "Running tail phase speed should stay calm (~4.5 rad/s), got {}",
        total_tail_run
    );

    // 3. Проверка on_teleport сохраняет фазы и бленды
    let saved_walk = anim_run.walk_phase;
    let saved_tail = anim_run.tail_phase;
    let saved_move = anim_run.move_blend;
    let saved_crouch = anim_run.crouch_blend;
    let saved_lantern = anim_run.lantern_blend;

    let tp_pos = Vec3::new(100.0, 5.0, -40.0);
    anim_run.on_teleport(tp_pos, 90.0);
    assert_eq!(anim_run.prev_pos, tp_pos);
    assert!((anim_run.body_yaw - 90.0).abs() < 1e-4);
    assert!((anim_run.walk_phase - saved_walk).abs() < 1e-6);
    assert!((anim_run.tail_phase - saved_tail).abs() < 1e-6);
    assert!((anim_run.move_blend - saved_move).abs() < 1e-6);
    assert!((anim_run.crouch_blend - saved_crouch).abs() < 1e-6);
    assert!((anim_run.lantern_blend - saved_lantern).abs() < 1e-6);

    // 4. Модель Фурри строится без ошибок
    let r_state = PlayerRenderState {
        eye_pos: Vec3::new(0.0, 1.8, 0.0),
        feet_y: 0.0,
        yaw: 0.0,
        pitch: 0.0,
        appearance: PlayerAppearance::default_furry(),
    };
    let verts = PlayerModelBuilder::build_vertices(&r_state, &anim_run);
    assert!(verts.len() > 3000);
}

#[test]
fn test_text_atlas_epoch_recovery_and_font_quantization() {
    use anterio::render::quantize_atlas_font_size;

    assert_eq!(
        quantize_atlas_font_size(16.1),
        quantize_atlas_font_size(16.4)
    );
    assert_eq!(
        quantize_atlas_font_size(41.4),
        quantize_atlas_font_size(42.3)
    );

    let mut lbl_mut = TextLabel::new(18.0, Vec4::ONE);
    lbl_mut.set_text("Window Resize Test");
    let mut lbl_const = TextLabel::new(18.0, Vec4::ONE);
    lbl_const.set_text("Sidebar Label");

    let mut fd = FileDialog::new(16.0);
    let epoch_before = TextLabel::current_atlas_epoch();
    assert_eq!(lbl_mut.atlas_epoch, epoch_before);
    assert_eq!(fd.btn_ok_label.atlas_epoch, epoch_before);

    // Естественное переполнение 2048x1024 атласа крупными глифами провоцирует сброс эпохи
    let mut overflow_lbl = TextLabel::new(220.0, Vec4::ONE);
    for pass in 0..10 {
        overflow_lbl.set_font_size(220.0 + pass as f32 * 4.0);
        overflow_lbl.set_text("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789@#&%");
        if TextLabel::current_atlas_epoch() > epoch_before {
            break;
        }
    }
    let epoch_after = TextLabel::current_atlas_epoch();
    assert!(epoch_after > epoch_before, "Atlas must increment epoch on real overflow");

    // Через &mut self: ensure_atlas_valid обновляет label и FileDialog
    lbl_mut.ensure_atlas_valid();
    assert_eq!(lbl_mut.atlas_epoch, epoch_after);

    fd.ensure_labels_atlas_valid();
    assert_eq!(fd.btn_ok_label.atlas_epoch, epoch_after);
    assert_eq!(fd.header_name_label.atlas_epoch, epoch_after);
    if let Some(first_sb) = fd.sidebar_labels.first() {
        assert_eq!(first_sb.atlas_epoch, epoch_after);
    }

    lbl_const.ensure_atlas_valid();
    assert_eq!(lbl_const.atlas_epoch, epoch_after);
    assert!(!lbl_const.glyphs.is_empty());
}

#[test]
fn test_net_tex_no_disk_read_and_deferred_load() {
    let mut tm = TextureManager::new();
    let white_id = tm.get_white_texture();
    let key = "net_tex://missing_remote_hash_999.png";

    let res = tm.load_from_file(key);
    assert_eq!(res, Some(white_id));
    // Не должно быть закэшировано как настоящая текстура, пока не придут байты
    assert!(tm.get_texture_info(key).is_none());

    // Теперь приходят реальные байты PNG по сети
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 64, 32, 255]));
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .unwrap();

    let real_id = tm.load_from_memory(key, &png_bytes).unwrap();
    assert_ne!(real_id, white_id);
    let info = tm.get_texture_info(key).unwrap();
    assert_eq!((info.width, info.height), (4, 4));
}

#[test]
fn test_project_ant_saves_and_loads_polyhedron_textures() {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([30, 180, 220, 255]));
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .unwrap();

    let mut tm = TextureManager::new();
    let tex_key = "virtual_poly_tex.png";
    assert!(tm.load_from_memory(tex_key, &png_bytes).is_some());

    let mut scene = Scene::new();
    let mut poly_ent = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 2.0));
    let mut poly = poly_ent.to_polyhedron();
    poly.faces[0].texture = Some(tex_key.to_string());
    poly_ent.poly = Some(poly);
    scene.add_entity(poly_ent, false);

    let tmp_dir = std::env::temp_dir().join(format!(
        "anterio_stage16_poly_tex_{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let ant_path = tmp_dir.join("poly_tex_test.ant");
    let ant_str = ant_path.to_string_lossy().to_string();

    let cine = CameraManager::new();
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
        &cine,
        &[],
        &tm,
        None,
        None,
    )
    .unwrap();

    let mut loaded_scene = Scene::new();
    let mut loaded_tm = TextureManager::new();
    let mut loaded_cine = CameraManager::new();
    ProjectFile::load_project(&ant_str, &mut loaded_scene, &mut loaded_tm, &mut loaded_cine)
        .unwrap();

    assert_eq!(loaded_scene.entities.len(), 1);
    let loaded_poly = loaded_scene.entities[0].poly.as_ref().unwrap();
    let packed_tex = loaded_poly.faces[0].texture.as_deref().unwrap();
    assert!(
        packed_tex.starts_with("textures/"),
        "Polyhedron face texture must be packed inside .ant archive, got {}",
        packed_tex
    );
    assert!(loaded_tm.get_texture_info(packed_tex).is_some());

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_large_glowing_sliding_door_lighting_no_self_occlusion() {
    let mut door = Entity::new(Vec3::new(0.0, 3.0, 0.0), Vec3::new(14.0, 0.2, 6.0));
    door.is_door = true;
    door.door_type = DoorType::Slide;
    door.slide_dir = [1.0, 0.0, 0.0];
    for c in &mut door.faces_colors {
        *c = [1.0, 0.85, 0.6, 1.0, 1.0, 0.0];
    }

    let worker = LightWorker::new();
    worker.sync_now(&[door.clone()], Vec3::new(0.0, 1.5, 0.0), &[]);
    {
        let st = worker.state.read();
        assert!(
            st.occluders.is_empty() && st.subspaces[0].rot_occluders.is_empty(),
            "Glowing door must not occlude its own light"
        );
        assert!(
            st.dynamic_lights.is_empty(),
            "Large glowing door must use GPU Area Lights without consuming point-light slots"
        );
        assert!(
            st.dynamic_area_lights.len() >= 2,
            "Large glowing door should emit Area Lights from both sides, got {}",
            st.dynamic_area_lights.len()
        );
        let up_face = st
            .dynamic_area_lights
            .iter()
            .find(|al| al.face_normal.y > 0.9)
            .expect("Large wide door must emit an upward Area Light");
        let down_face = st
            .dynamic_area_lights
            .iter()
            .find(|al| al.face_normal.y < -0.9)
            .expect("Large wide door must emit a downward Area Light");
        assert!(
            up_face.half_u_vec.length().max(up_face.half_v_vec.length()) >= 6.9
                && down_face.half_u_vec.length().max(down_face.half_v_vec.length()) >= 6.9,
            "Door Area Lights must span the full 14m width"
        );
        for al in &st.dynamic_area_lights {
            let outside_pos = al.center + al.face_normal * 0.015;
            let outside_aabb = outside_pos.x.abs() > 7.01
                || (outside_pos.y - 3.0).abs() > 0.11
                || outside_pos.z.abs() > 3.01;
            assert!(
                outside_aabb,
                "Door AreaLight shadow target {:?} must sit strictly outside door AABB",
                outside_pos
            );
        }
    }

    // Проверка и во время анимации сдвига
    let mut anim_scene = Scene::new();
    let uid = door.uid.clone();
    anim_scene.add_entity(door, false);
    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut anim_scene, &uid, 0.8);
    dm.update(&mut anim_scene, 0.1);

    worker.sync_now(
        &anim_scene.entities,
        Vec3::new(0.0, 1.5, 0.0),
        &dm.door_animations,
    );
    let st_anim = worker.state.read();
    assert!(
        st_anim.occluders.is_empty() && st_anim.subspaces[0].rot_occluders.is_empty(),
        "Animating glowing sliding door must not add itself as occluder"
    );
    assert!(!st_anim.dynamic_area_lights.is_empty());
}

#[test]
fn test_lantern_portal_forward_offset_continuity() {
    let portal_pos = Vec3::ZERO;
    let portal_norm = Vec3::Z;

    // Глаза на входной стороне, а рука с фонариком вынесена вперёд на 12 см и уже зашла за плоскость портала
    for d_eye in [0.20f32, 0.10, 0.05, 0.01, 0.001] {
        let eye = Vec3::new(0.0, 1.7, d_eye);
        let hand = Vec3::new(0.14, 1.62, d_eye - 0.12);
        let eff = clamp_portal_lantern_hand_pos(eye, hand, portal_pos, portal_norm, false)
            .expect("Lantern must remain active through portal while eye is on entrance side");
        let d_eff = (eff - portal_pos).dot(portal_norm);
        assert!(
            d_eff >= 0.015,
            "Clamped lantern hand must stay on entrance side (>= 0.015m), got {} at d_eye={}",
            d_eff,
            d_eye
        );
    }

    // Далеко позади одностороннего портала фонарь отбрасывается
    let behind_eye = Vec3::new(0.0, 1.7, -0.10);
    let behind_hand = Vec3::new(0.14, 1.62, -0.22);
    assert!(
        clamp_portal_lantern_hand_pos(behind_eye, behind_hand, portal_pos, portal_norm, false)
            .is_none()
    );

    // Двусторонний портал корректно работает с обеих сторон
    let back_eye = Vec3::new(0.0, 1.7, -0.05);
    let back_hand = Vec3::new(0.14, 1.62, 0.07);
    let eff_bi = clamp_portal_lantern_hand_pos(back_eye, back_hand, portal_pos, portal_norm, true)
        .unwrap();
    assert!((eff_bi - portal_pos).dot(portal_norm) <= -0.015);
}

#[test]
fn test_mirror_clip_plane_no_corner_gap_and_4k_cap() {
    let center = Vec3::new(0.0, 2.0, -5.0);
    let norm = Vec3::Z;
    let cp = compute_mirror_clip_plane(center, norm);

    // Точка на углу примыкающей стены/пола на плоскости зеркала (z = -5.0) и чуть впереди (z = -4.999) не должна отсекаться!
    let at_corner = Vec4::new(3.0, 0.0, -5.0, 1.0);
    assert!(
        at_corner.dot(cp) > 0.0,
        "Corner at mirror plane must NOT be clipped (dot={})",
        at_corner.dot(cp)
    );
    let slightly_in_front = Vec4::new(3.0, 0.0, -4.999, 1.0);
    assert!(slightly_in_front.dot(cp) > 0.0);

    // Точка строго позади зеркала должна отсекаться
    let behind = Vec4::new(0.0, 1.0, -5.01, 1.0);
    assert!(behind.dot(cp) < 0.0);

    let app_src = include_str!("../src/app.rs");
    assert!(
        !app_src.contains("d - 0.008") && !app_src.contains("bd - 0.008"),
        "Mirror clip planes must not cut 8mm inside the room"
    );
    assert!(
        app_src.contains("3840") && app_src.contains("2160"),
        "ReflectionArray must support scaling up to 4K resolution"
    );
}

#[test]
fn test_seamless_animation_across_portal_teleport_remote_interpolator() {
    let info = RemotePlayerInfo {
        client_id: 7,
        nickname: "Runner".to_string(),
        role: PlayerRole::Player,
        appearance: NetAppearance::from(&PlayerAppearance::default_furry()),
        ping_ms: 12,
    };
    let mut st = RemotePlayerState {
        client_id: 7,
        eye_pos: [0.0, 1.2, 0.0],
        feet_y: 0.0,
        yaw: 0.0,
        pitch: 0.0,
        player_height: 1.2,
        subspace: 0,
        is_creative: false,
        is_grounded: true,
        is_swimming: false,
        crouch_t: 0.85,
        lantern_active: true,
        teleport_epoch: 1,
        timestamp_ms: 20,
    };
    let mut interp = RemotePlayerInterpolator::new(info, st.clone());

    for step in 1..=35 {
        st.timestamp_ms = (step + 1) * 20;
        st.eye_pos[0] += 0.10;
        interp.push_snapshot(st.clone());
        interp.sample_and_update_anim(0.02);
    }
    let pre_walk = interp.anim.walk_phase;
    let pre_tail = interp.anim.tail_phase;
    let pre_move = interp.anim.move_blend;
    let pre_crouch = interp.anim.crouch_blend;
    let pre_lantern = interp.anim.lantern_blend;
    let pre_body_yaw = interp.anim.body_yaw;
    assert!(pre_move > 0.4);
    assert!(pre_crouch > 0.3);
    assert!(pre_lantern > 0.3);

    // Игрок проходит через 90° портал в subspace 1
    st.subspace = 1;
    st.teleport_epoch = 2;
    st.timestamp_ms += 20;
    st.eye_pos = [120.0, 5.2, -80.0];
    st.feet_y = 4.0;
    st.yaw = 90.0;
    interp.push_snapshot(st);

    assert_eq!(interp.anim.prev_pos, Vec3::new(120.0, 5.2, -80.0));
    assert!((interp.anim.walk_phase - pre_walk).abs() < 1e-5);
    assert!((interp.anim.tail_phase - pre_tail).abs() < 1e-5);
    assert!((interp.anim.move_blend - pre_move).abs() < 1e-5);
    assert!((interp.anim.crouch_blend - pre_crouch).abs() < 1e-5);
    assert!((interp.anim.lantern_blend - pre_lantern).abs() < 1e-5);
    let expected_yaw = pre_body_yaw + 90.0;
    assert!((interp.anim.body_yaw - expected_yaw).abs() < 1e-3);
}

#[test]
fn test_angled_and_triangle_ground_hole_stencil_mesh_geometry() {
    let mut scene = Scene::new();
    // 1. Треугольный вырез в полу
    let tri = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(4.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 4.0),
    ];
    let hole_tri = create_polyhedron_hole(&mut scene, &tri).expect("Triangle hole created");
    let stencil_verts = build_poly_hole_stencil_verts(&hole_tri);
    assert!(!stencil_verts.is_empty());

    let tri_2d = anterio::tools::compute_convex_hull_2d_f32(&[
        Vec2::new(0.0, 0.0),
        Vec2::new(4.0, 0.0),
        Vec2::new(0.0, 4.0),
    ]);
    for v in &stencil_verts {
        let p = Vec2::new(v.pos[0], v.pos[2]);
        assert!(
            point_in_convex_polygon_2d(p, &tri_2d, 0.005),
            "Triangle stencil vertex {:?} must lie inside triangle, not AABB corner",
            p
        );
        // Дальний пустой угол описанного AABB (x=4, z=4) не должен присутствовать в меше
        assert!(!(p.x > 3.5 && p.y > 3.5));
    }

    // 2. Повёрнутый на 35° прямоугольный вырез
    let ang = 35.0f32.to_radians();
    let u = Vec3::new(ang.cos(), 0.0, ang.sin());
    let v = Vec3::new(-ang.sin(), 0.0, ang.cos());
    let q0 = Vec3::ZERO;
    let q1 = u * 3.0;
    let q2 = u * 3.0 + v * 2.0;
    let q3 = v * 2.0;
    let hole_rot = create_polyhedron_hole(&mut scene, &[q0, q1, q2, q3]).expect("Angled hole created");
    let rot_verts = build_poly_hole_stencil_verts(&hole_rot);
    assert!(!rot_verts.is_empty());
    let rot_2d = anterio::tools::compute_convex_hull_2d_f32(&[
        Vec2::new(q0.x, q0.z),
        Vec2::new(q1.x, q1.z),
        Vec2::new(q2.x, q2.z),
        Vec2::new(q3.x, q3.z),
    ]);
    for sv in &rot_verts {
        let p = Vec2::new(sv.pos[0], sv.pos[2]);
        assert!(
            point_in_convex_polygon_2d(p, &rot_2d, 0.005),
            "Rotated hole stencil vertex {:?} must lie inside rotated quad",
            p
        );
    }
}

#[test]
fn test_angled_and_triangle_ground_hole_physics_support() {
    let mut scene = Scene::new();
    let tri = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(4.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 4.0),
    ];
    create_polyhedron_hole(&mut scene, &tri).unwrap();

    let mut phys = PlayerPhysics::new();

    // 1. В пустом углу описанного AABB (3.5, 3.5) снаружи треугольника — игрок НЕ проваливается
    assert!(phys.get_surface_height_in_subspace(3.5, 3.5, &scene, 0).is_finite());
    let mut cam_out = FpsCamera::new(Vec3::new(3.5, 1.8, 3.5));
    for _ in 0..30 {
        let _ = phys.update_with_portals(&mut cam_out, &mut scene, false, false, false, false, false, false, false, 0.02);
    }
    assert!(
        (cam_out.pos.y - 1.8).abs() < 0.02,
        "Player outside triangle (inside AABB corner) must stand on ground y=0, got {}",
        cam_out.pos.y
    );

    // 2. Внутри треугольника (1.0, 1.0) — игрок проваливается под пол y = 0
    assert_eq!(phys.get_surface_height_in_subspace(1.0, 1.0, &scene, 0), f32::NEG_INFINITY);
    let mut cam_in = FpsCamera::new(Vec3::new(1.0, 1.8, 1.0));
    phys = PlayerPhysics::new();
    for _ in 0..30 {
        let _ = phys.update_with_portals(&mut cam_in, &mut scene, false, false, false, false, false, false, false, 0.02);
    }
    assert!(
        cam_in.pos.y < 1.0,
        "Player inside triangle hole must fall below ground, got {}",
        cam_in.pos.y
    );

    // 3. Повёрнутый на 35° прямоугольный вырез
    let mut scene_rot = Scene::new();
    let ang = 35.0f32.to_radians();
    let u = Vec3::new(ang.cos(), 0.0, ang.sin());
    let v = Vec3::new(-ang.sin(), 0.0, ang.cos());
    create_polyhedron_hole(
        &mut scene_rot,
        &[Vec3::ZERO, u * 3.0, u * 3.0 + v * 2.0, v * 2.0],
    )
    .unwrap();
    let center_rot = (u * 3.0 + v * 2.0) * 0.5;
    assert_eq!(
        phys.get_surface_height_in_subspace(center_rot.x, center_rot.z, &scene_rot, 0),
        f32::NEG_INFINITY
    );
    // Точка снаружи повёрнутого прямоугольника (в углу его осевого AABB)
    let corner_out = Vec3::new(-0.9, 0.0, 0.1);
    assert!(phys.get_surface_height_in_subspace(corner_out.x, corner_out.z, &scene_rot, 0).is_finite());
}

#[test]
fn test_oriented_room_and_arbitrary_angle_zfighting_mitigation() {
    let mut scene = Scene::new();
    let q37 = glam::Quat::from_rotation_y(37.0f32.to_radians());
    create_room_oriented(
        &mut scene,
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(6.0, 4.0, 6.0),
        q37,
        0.1,
        [0.8, 0.8, 0.85, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    );

    let mut tm = TextureManager::new();
    let batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &scene.entities,
        &scene.entities,
        &mut tm,
        &anterio::render::LightmapLayout::empty(),
    );
    let verts: Vec<_> = batches.into_values().flat_map(|(v, _)| v).collect();

    // В неповёрнутой и повёрнутой комнате без вырезания угловых стыков было бы заметно больше вершин;
    // проверяем, что компланарные перекрытия 2 перекрывающихся под углом 0° и 37° плит не дают совпадающих треугольников на одной высоте
    assert!(!verts.is_empty());

    let mut slab_a = Entity::new(Vec3::new(0.0, 0.5, 0.0), Vec3::new(4.0, 0.2, 4.0));
    slab_a.faces_colors = [[0.9, 0.2, 0.2, 1.0, 0.0, 0.0]; 6];
    let mut slab_b = Entity::new(Vec3::ZERO, Vec3::new(2.0, 0.2, 2.0));
    slab_b.pos = Vec3::new(0.0, 0.5, 0.0);
    slab_b.scale = Vec3::new(2.0, 0.2, 2.0);
    slab_b.set_rot_quat(q37);
    slab_b.faces_colors = [[0.2, 0.2, 0.9, 1.0, 0.0, 0.0]; 6];

    let slabs = [slab_a, slab_b];
    let overlap_batches = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        &slabs,
        &slabs,
        &mut tm,
        &anterio::render::LightmapLayout::empty(),
    );
    let top_y_positions: Vec<f32> = overlap_batches
        .into_values()
        .flat_map(|(v, _)| v)
        .filter(|v| v.normal[1] > 0.99)
        .map(|v| (v.pos[1] * 10000.0).round() / 10000.0)
        .collect();

    let at_06 = top_y_positions.iter().filter(|&&y| (y - 0.6).abs() < 0.0005).count();
    let recessed_y = top_y_positions.iter().filter(|&&y| y > 0.595 && y < 0.599).count();
    assert!(
        at_06 > 0 && recessed_y > 0,
        "Smaller overlapping 37-deg slab must recess below 0.600 to eliminate Z-fighting (at_06={}, recessed={})",
        at_06,
        recessed_y
    );
}

#[test]
fn test_poly_and_compound_door_zfighting_cache_performance() {
    use std::time::Instant;
    let mut tm = TextureManager::new();

    // 1. Составная распашная дверь из многогранника и меньшего блока (компланарные верхние грани):
    // при промежуточном угле анимации меньший блок внутри группы должен утапливаться, исключая Z-fighting.
    let mut scene = Scene::new();
    let gid = "poly-compound-door".to_string();
    let mut master_slab = Entity::new(Vec3::new(0.0, 1.5, 0.0), Vec3::new(3.0, 3.0, 0.2));
    master_slab.group_id = Some(gid.clone());
    master_slab.is_door = true;
    master_slab.door_type = DoorType::Swing;
    master_slab.hinge_edge = 7;
    let master_poly = master_slab.to_polyhedron();
    master_slab.poly = Some(master_poly);

    // Маленькая декоративная накладка (0.5x0.2x0.2), выступающая верхней гранью строго вровень с y=3.0 (меньшей площади!)
    let mut small_trim = Entity::new(Vec3::new(0.0, 2.9, 0.0), Vec3::new(0.5, 0.2, 0.2));
    small_trim.group_id = Some(gid.clone());
    small_trim.is_door = true;
    small_trim.faces_colors = [[0.9, 0.2, 0.2, 1.0, 0.0, 0.0]; 6];

    let master_uid = master_slab.uid.clone();
    scene.add_entity(master_slab, false);
    scene.add_entity(small_trim, false);

    let mut dm = DoorManager::new();
    dm.trigger_door_animation_with_smoothness(&mut scene, &master_uid, 0.0);
    let _ = dm.update(&mut scene, 0.18);
    assert!(!dm.door_animations.is_empty());

    let batches = dm.generate_animating_door_vertices_with_bounds(&scene, &mut tm);
    let anim = &dm.door_animations[0];
    let rot_q = glam::Quat::from_axis_angle(anim.axis, anim.current_angle.to_radians());
    let top_n = (rot_q * Vec3::Y).normalize();
    let plane_pt_top = anim.pivot + rot_q * (Vec3::new(0.0, 3.0, 0.0) - anim.pivot);

    let red_top_offsets: Vec<f32> = batches
        .values()
        .flat_map(|(verts, _, _)| verts.iter())
        .filter(|v| v.color[0] > 0.8 && v.color[1] < 0.3 && Vec3::from_array(v.normal).dot(top_n) > 0.99)
        .map(|v| (Vec3::from_array(v.pos) - plane_pt_top).dot(top_n))
        .collect();
    assert!(
        !red_top_offsets.is_empty() && red_top_offsets.iter().all(|&d| d < -0.0005),
        "Small trim coplanar with polyhedron door top must be recessed below 0.0 during swing animation, got {:?}",
        red_top_offsets
    );

    // 2. Производительность: сложная комната-дверь из 40 перекрывающихся деталей на протяжении 60 кадров анимации
    let mut perf_scene = Scene::new();
    let perf_gid = "perf-room-door".to_string();
    let mut base_ceil = Entity::new(Vec3::new(0.0, 2.9, 0.0), Vec3::new(6.0, 0.2, 6.0));
    base_ceil.group_id = Some(perf_gid.clone());
    base_ceil.is_door = true;
    base_ceil.door_type = DoorType::Swing;
    base_ceil.hinge_edge = 7;
    let perf_master_uid = base_ceil.uid.clone();
    perf_scene.add_entity(base_ceil, false);

    for i in 0..39 {
        let x = -2.8 + (i % 10) as f32 * 0.6;
        let z = -2.5 + (i / 10) as f32 * 1.5;
        let mut pillar = Entity::new(Vec3::new(x, 1.5, z), Vec3::new(0.2, 3.0, 0.2));
        pillar.group_id = Some(perf_gid.clone());
        pillar.is_door = true;
        perf_scene.add_entity(pillar, false);
    }

    let mut dm_perf = DoorManager::new();
    dm_perf.trigger_door_animation_with_smoothness(&mut perf_scene, &perf_master_uid, 0.0);

    // Прогрев кэша на 1-м кадре
    let _ = dm_perf.generate_animating_door_vertices_with_bounds(&perf_scene, &mut tm);

    let t0 = Instant::now();
    for _ in 0..60 {
        let _ = dm_perf.update(&mut perf_scene, 0.005);
        let verts = dm_perf.generate_animating_door_vertices_with_bounds(&perf_scene, &mut tm);
        assert!(!verts.is_empty());
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(
        elapsed_ms < 200.0,
        "60 frames of 40-part animated room door with cache took too long: {:.2} ms",
        elapsed_ms
    );
}