use glam::{Quat, Vec2, Vec3};

use anterio::app::{apply_entity_resize, world_normal_to_entity_face_idx};
use anterio::controls::{ActionId, ControlsConfig};
use anterio::i18n::{tr, Language};
use anterio::io::ExportManager;
use anterio::math::{
    quantize_triangle_edge_p1, quantize_triangle_vertex_p2, snap_points_nearest_vertex_to_grid,
    Ray,
};
use anterio::net::protocol::{decode_client_msg, encode_client_msg};
use anterio::net::{ClientMsg, NetEntity, SceneToolCommand};
use anterio::render::{BakeSettings, LightmapBaker};
use anterio::scene::{Entity, LightWorker, Scene, TextureUtils};
use anterio::tools::{
    build_convex_polyhedron_from_points, create_polyhedron, create_polyhedron_hole,
    perform_cube_cut_ex_oriented, perform_polygon_cut_ex, perform_slice_ex,
};

#[test]
fn test_polyhedron_prism_3d_hull_and_raycast() {
    let mut scene = Scene::new();

    // 1. Плоский треугольник выдавливается в выпуклую треугольную призму (3 + 2 = 5 граней)
    let tri_pts = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(2.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, 2.0),
    ];
    let prism = create_polyhedron(
        &mut scene,
        &tri_pts,
        Vec3::Y,
        0.5,
        [0.8, 0.2, 0.2, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    )
    .expect("prism must be created");

    assert!(prism.is_poly());
    assert_eq!(prism.face_count(), 5);
    assert_eq!(prism.get_local_verts().len(), 6);

    // Рейкаст сверху вниз должен попадать в верхнюю грань призмы
    let ray_down = Ray::new(Vec3::new(0.4, 3.0, 0.4), Vec3::NEG_Y);
    let (hit_idx, _dist, hit_norm) = scene.raycast(&ray_down, true, None).expect("hit prism top");
    assert_eq!(hit_idx, 0);
    assert!(hit_norm.dot(Vec3::Y) > 0.99);
    let face_idx = world_normal_to_entity_face_idx(&scene.entities[hit_idx], hit_norm);
    assert!(face_idx < prism.face_count());

    // 2. Объёмная пирамида (5 вершин -> 5 граней)
    let pyr_pts = [
        Vec3::new(4.0, 0.0, 0.0),
        Vec3::new(6.0, 0.0, 0.0),
        Vec3::new(6.0, 0.0, 2.0),
        Vec3::new(4.0, 0.0, 2.0),
        Vec3::new(5.0, 2.0, 1.0),
    ];
    let pyr = create_polyhedron(
        &mut scene,
        &pyr_pts,
        Vec3::Y,
        0.1,
        [0.2, 0.7, 0.9, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    )
    .expect("pyramid must be created");
    assert!(pyr.is_poly());
    assert_eq!(pyr.face_count(), 5);

    // 3. Обычный параллелепипед из 8 вершин автоматически упрощается обратно в OBB (poly == None)
    let rect_pts = [
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(2.0, 0.0, 0.0),
        Vec3::new(2.0, 0.0, 1.0),
        Vec3::new(0.0, 0.0, 1.0),
    ];
    let (center, scale, poly_data) = build_convex_polyhedron_from_points(
        &rect_pts,
        1.0,
        Vec3::Y,
        [1.0; 6],
        None,
        false,
        0.0,
    )
    .unwrap();
    let mut box_ent = Entity::new(Vec3::ZERO, scale);
    box_ent.pos = center;
    box_ent.scale = scale;
    box_ent.poly = Some(poly_data);
    box_ent.try_simplify_to_obb();
    assert!(!box_ent.is_poly(), "axis-aligned 6-face box should simplify to OBB");
}

#[test]
fn test_triangle_1_deg_quantization_and_polygon_cut_with_hole() {
    let p0 = Vec2::ZERO;
    let (p1, len1, deg1) = quantize_triangle_edge_p1(p0, Vec2::new(1.73, 1.02), 0.1, 1.0);
    assert!(len1 >= 1.5 && deg1.fract().abs() < 1e-4);

    let (p2, a0, a1, a2) =
        quantize_triangle_vertex_p2(p0, p1, Vec2::new(0.6, 1.8), 1.0).expect("valid triangle");
    assert!(a0 >= 1 && a1 >= 1 && a2 >= 1);
    assert_eq!(a0 + a1 + a2, 180, "interior angles must sum to 180 degrees");

    // Вырезаем треугольное окно в стене
    let mut scene = Scene::new();
    let wall = Entity::new(Vec3::new(0.0, 2.0, 0.0), Vec3::new(6.0, 4.0, 0.2));
    scene.add_entity(wall.clone(), false);

    let tri_world = [
        Vec3::new(-1.0 + p0.x, 1.0 + p0.y, 0.0),
        Vec3::new(-1.0 + p1.x, 1.0 + p1.y, 0.0),
        Vec3::new(-1.0 + p2.x, 1.0 + p2.y, 0.0),
    ];
    let (added, removed) = perform_polygon_cut_ex(&mut scene, &tri_world, Vec3::Z, &[wall]);
    assert_eq!(removed.len(), 1);
    assert!(added.len() >= 3, "triangle cut must decompose outer wall into fragments");

    // Проверяем, что внутри треугольного окна луч проходит насквозь
    let center_hole = (tri_world[0] + tri_world[1] + tri_world[2]) / 3.0;
    let ray_through = Ray::new(Vec3::new(center_hole.x, center_hole.y, 2.0), Vec3::NEG_Z);
    assert!(scene.raycast(&ray_through, true, None).is_none());

    // Undo полностью восстанавливает исходную стену
    scene.undo();
    assert_eq!(scene.entities.len(), 1);
    assert!(!scene.entities[0].is_poly());

    // Полигональная дыра в полу
    let hole_pts = [
        Vec3::new(-2.0, 0.0, -2.0),
        Vec3::new(2.0, 0.0, -2.0),
        Vec3::new(0.0, 0.0, 2.0),
    ];
    let hole = create_polyhedron_hole(&mut scene, &hole_pts).expect("poly hole");
    assert!(hole.is_hole);
    assert!(hole.is_poly());
    assert!((hole.pos.y).abs() < 1e-4);
}

#[test]
fn test_polyhedron_slice_oriented_cube_cut_resize_rotate_mirror() {
    let mut scene = Scene::new();
    let base_pts = [
        Vec3::new(-1.0, 0.0, -1.0),
        Vec3::new(1.0, 0.0, -1.0),
        Vec3::new(0.0, 0.0, 1.5),
    ];
    let prism = create_polyhedron(
        &mut scene,
        &base_pts,
        Vec3::Y,
        2.0,
        [0.4, 0.8, 0.3, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    )
    .unwrap();

    // 1. Диагональный разрез многогранника
    let slice_n = Vec3::new(1.0, 0.5, 0.0).normalize();
    let (sliced, rem) = perform_slice_ex(&mut scene, prism.pos, slice_n, &[prism]);
    assert_eq!(rem.len(), 1);
    assert_eq!(sliced.len(), 2);
    assert!(sliced.iter().all(|(e, _)| e.is_poly()));

    // 2. Масштабирование и привязка вершин
    let mut frag = sliced[0].0.clone();
    let old_scale = frag.scale;
    apply_entity_resize(&mut frag, 1, 0.4, false);
    assert!((frag.scale.y - (old_scale.y + 0.4)).abs() < 0.02);
    let snapped_p =
        snap_points_nearest_vertex_to_grid(frag.pos, frag.rot_quat(), &frag.get_local_verts(), 0.01);
    assert!((snapped_p - frag.pos).length() < 0.02);

    // 3. Поворот и зеркалирование многогранника
    let prev_verts = frag.get_local_verts();
    TextureUtils::rotate_entity_data(&mut frag, 1, 1);
    assert_ne!(frag.get_local_verts(), prev_verts);
    TextureUtils::mirror_entity_data(&mut frag, 0);
    assert_eq!(frag.get_local_verts().len(), prev_verts.len());

    // 4. Вырез повернутым под 45° кубом из блока
    let mut scene2 = Scene::new();
    let block = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(4.0, 2.0, 4.0));
    scene2.add_entity(block, false);
    let cut_rot = Quat::from_rotation_y(45.0f32.to_radians());
    let (cut_added, cut_rem) = perform_cube_cut_ex_oriented(
        &mut scene2,
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(1.0, 2.5, 1.0),
        cut_rot,
        None,
    );
    assert_eq!(cut_rem.len(), 1);
    assert!(!cut_added.is_empty());
}

#[test]
fn test_polyhedron_lighting_export_controls_and_net_protocol() {
    let mut scene = Scene::new();
    let lamp_pts = [
        Vec3::new(-0.5, 1.0, -0.5),
        Vec3::new(0.5, 1.0, -0.5),
        Vec3::new(0.0, 1.0, 0.6),
    ];
    let _lamp = create_polyhedron(
        &mut scene,
        &lamp_pts,
        Vec3::Y,
        0.4,
        [1.0, 0.85, 0.4, 1.0, 1.5, 0.0],
        None,
        false,
        1.0,
        0.0,
    )
    .unwrap();

    let occ_pts = [
        Vec3::new(-1.0, 0.0, 1.5),
        Vec3::new(1.0, 0.0, 1.5),
        Vec3::new(0.0, 0.0, 2.5),
    ];
    let _occ = create_polyhedron(
        &mut scene,
        &occ_pts,
        Vec3::Y,
        2.0,
        [0.5, 0.5, 0.6, 1.0, 0.0, 0.0],
        None,
        false,
        1.0,
        0.0,
    )
    .unwrap();

    // 1. LightWorker собирает PolyOccluder и источники света от многогранников
    let lw = LightWorker::new();
    lw.sync_now(&scene.entities, Vec3::new(0.0, 1.5, 4.0), &[]);
    {
        let st = lw.state.read();
        let sub0 = st.for_subspace(0);
        assert!(!sub0.poly_occluders.is_empty());
        assert!(!sub0.visible_lights.is_empty());
    }

    // 2. LightmapBaker запекает сцену с многогранниками без NaN
    let atlas = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &std::collections::HashMap::new(),
        &BakeSettings::default(),
    );
    assert!(atlas.layers >= 1);
    assert!(atlas.direct_rgba.iter().all(|v| v.is_finite()));

    // 3. 3D-экспорт OBJ/STL/GLB с многогранником и треугольной дырой в полу
    let _hole = create_polyhedron_hole(
        &mut scene,
        &[
            Vec3::new(3.0, 0.0, 3.0),
            Vec3::new(5.0, 0.0, 3.0),
            Vec3::new(4.0, 0.0, 5.0),
        ],
    )
    .unwrap();
    let tmp_dir = std::env::temp_dir();
    let obj_path = tmp_dir.join("anterio_stage15_poly_test.obj");
    let exported = ExportManager::export_all_subspaces(&obj_path.to_string_lossy(), &scene)
        .expect("3d export must succeed");
    assert!(!exported.is_empty());
    let _ = std::fs::remove_file(&obj_path);

    // 4. Проверка биндов, локализации и сетевого протокола для новых инструментов
    let cfg = ControlsConfig::default();
    let empty_keys = std::collections::HashSet::new();
    assert_eq!(
        cfg.find_conflicting_active_actions(
            winit::keyboard::KeyCode::Digit8,
            ActionId::ToolPolyhedron.context_mask(),
            &empty_keys,
            false,
            false,
            false,
        ),
        vec![ActionId::ToolPolyhedron]
    );
    assert_eq!(
        cfg.find_conflicting_active_actions(
            winit::keyboard::KeyCode::KeyQ,
            ActionId::CutToggleShape.context_mask(),
            &empty_keys,
            false,
            false,
            false,
        ),
        vec![ActionId::CutToggleShape]
    );
    assert!(cfg.get(ActionId::ToolPolyhedron).is_some());
    assert!(cfg.get(ActionId::ToggleToolAngle).is_some());
    assert!(cfg.get(ActionId::CutToggleShape).is_some());
    assert_ne!(tr(Language::Ru, "POLYHEDRON"), "POLYHEDRON");
    assert_ne!(tr(Language::En, "CUT_MODE_TRI"), "CUT_MODE_TRI");

    let net_ent = NetEntity::from_entity(&scene.entities[0]);
    let roundtrip_ent = net_ent.to_entity();
    assert!(roundtrip_ent.is_poly());
    assert_eq!(roundtrip_ent.face_count(), scene.entities[0].face_count());

    let msg = ClientMsg::ToolCommand(SceneToolCommand::PolygonCut {
        subspace: 0,
        points: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.5, 1.0, 0.0]],
        normal: [0.0, 0.0, 1.0],
        target_uids: vec![scene.entities[1].uid.clone()],
        alt_connected: false,
        anchor_uid: None,
    });
    let encoded = encode_client_msg(&msg).unwrap();
    let decoded = decode_client_msg(&encoded).unwrap();
    assert!(matches!(
        decoded,
        ClientMsg::ToolCommand(SceneToolCommand::PolygonCut { .. })
    ));
}

#[test]
fn test_polyhedron_slice_and_tilted_neighbor_do_not_cull_adjacent_step_face() {
    use anterio::render::TextureManager;
    use anterio::scene::{ChunkMeshBuilder, DoorType};
    use anterio::tools::DoorManager;

    let mut tex_mgr = TextureManager::new();

    // 1. Две ступени стоят вплотную вдоль X = -0.5.
    // Пока левая ступень — полный AABB, смежная левая грань (-X) центральной ступени скрыта.
    let mut scene = Scene::new();
    let center_step = Entity::new(Vec3::new(0.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0));
    let left_step = Entity::new(Vec3::new(-1.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0));
    let center_uid = center_step.uid.clone();
    scene.add_entity(center_step.clone(), false);
    scene.add_entity(left_step.clone(), false);

    let atlas_full = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        1,
        &std::collections::HashMap::new(),
        &BakeSettings::default(),
    );
    assert!(
        !atlas_full.layout.face_rects.contains_key(&(center_uid.clone(), 1)),
        "Full AABB neighbor should hide the touching -X face in lightmap"
    );
    let batches_full = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        std::slice::from_ref(&center_step),
        &scene.entities,
        &mut tex_mgr,
        &atlas_full.layout,
    );
    let neg_x_verts_full = batches_full
        .values()
        .flat_map(|(verts, _)| verts.iter())
        .filter(|v| v.normal[0] < -0.9)
        .count();
    assert_eq!(neg_x_verts_full, 0, "Full AABB neighbor should cull -X face in chunk mesh");

    // 2. Срезаем угол левой ступени через (-0.5, 0.5, -0.5) под 45° и оставляем только левый клин:
    // его AABB по-прежнему вплотную доходит до X = -0.5, но касается центральной ступени только одним дальним ребром.
    let slice_n = Vec3::new(1.0, 0.0, 1.0).normalize();
    let (sliced, _rem) = perform_slice_ex(
        &mut scene,
        Vec3::new(-0.5, 0.5, -0.5),
        slice_n,
        &[left_step],
    );
    assert_eq!(sliced.len(), 2);
    let discarded_uid = sliced[1].0.uid.clone();
    scene.entities.retain(|e| e.uid != discarded_uid);
    scene.rebuild_spatial_grid();

    let kept_poly = scene
        .get_entity_by_uid(&sliced[0].0.uid)
        .expect("kept sliced poly must exist")
        .clone();
    assert!(kept_poly.is_poly());
    assert!(kept_poly.is_identity_rot());
    let (_, poly_mx) = kept_poly.get_aabb();
    assert!((poly_mx.x - -0.5).abs() < 1e-4);

    // Грань (-X) центральной ступени теперь должна присутствовать и в лайтмапе, и в меше!
    let atlas_sliced = LightmapBaker::bake_scene_with_settings(
        &scene.entities,
        2,
        &std::collections::HashMap::new(),
        &BakeSettings::default(),
    );
    assert!(
        atlas_sliced.layout.face_rects.contains_key(&(center_uid.clone(), 1)),
        "Sliced polyhedron neighbor must NOT hide adjacent -X face in lightmap!"
    );

    let batches_sliced = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        std::slice::from_ref(&center_step),
        &scene.entities,
        &mut tex_mgr,
        &atlas_sliced.layout,
    );
    let neg_x_verts_sliced: Vec<_> = batches_sliced
        .values()
        .flat_map(|(verts, lms)| verts.iter().zip(lms.iter()))
        .filter(|(v, _)| v.normal[0] < -0.9)
        .collect();
    assert!(
        !neg_x_verts_sliced.is_empty(),
        "Adjacent -X face must be rendered when neighbor is a sliced polyhedron!"
    );
    assert!(
        neg_x_verts_sliced.iter().all(|(_, lm)| lm[0] >= 0.0 && lm[1] >= 0.0),
        "Visible -X face next to sliced polyhedron must have valid lightmap UVs!"
    );

    // 3. Анимируемая дверь рядом со скошенным полиэдром также не должна терять свою грань!
    let mut door_scene = Scene::new();
    let mut door = Entity::new(Vec3::new(0.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0));
    door.is_door = true;
    door.door_type = DoorType::Slide;
    door.slide_dir = [0.0, 1.0, 0.0];
    let door_uid = door.uid.clone();
    door_scene.add_entity(door, false);
    door_scene.add_entity(kept_poly, false);

    let mut door_mgr = DoorManager::new();
    door_mgr.trigger_door_animation_with_smoothness(&mut door_scene, &door_uid, 0.0);
    let _ = door_mgr.update(&mut door_scene, 0.01);
    let anim_batches = door_mgr.generate_animating_door_vertices_with_bounds(&door_scene, &mut tex_mgr);
    let anim_neg_x = anim_batches
        .values()
        .flat_map(|(v, _, _)| v.iter())
        .filter(|v| v.normal[0] < -0.9)
        .count();
    assert!(
        anim_neg_x > 0,
        "Animating door -X face must not be culled by a sliced polyhedron neighbor!"
    );

    // 4. Повёрнутый на 5° OBB-сосед, касающийся ребром плоскости X = -0.5, также не скрывает грань ступени.
    let mut rot_scene = Scene::new();
    let step2 = Entity::new(Vec3::new(0.0, 0.5, 0.0), Vec3::new(1.0, 1.0, 1.0));
    let step2_uid = step2.uid.clone();
    let ang = 5.0f32.to_radians();
    let half_proj_x = 0.5 * ang.cos() + 0.5 * ang.sin();
    let mut tilted = Entity::new(Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));
    tilted.pos = Vec3::new(-0.5 - half_proj_x, 0.5, 0.0);
    tilted.set_rot_quat(Quat::from_rotation_y(ang));
    rot_scene.add_entity(step2.clone(), false);
    rot_scene.add_entity(tilted, false);

    let atlas_rot = LightmapBaker::bake_scene_with_settings(
        &rot_scene.entities,
        3,
        &std::collections::HashMap::new(),
        &BakeSettings::default(),
    );
    assert!(atlas_rot.layout.face_rects.contains_key(&(step2_uid, 1)));
    let batches_rot = ChunkMeshBuilder::build_chunk_data_with_neighbors_and_lm(
        std::slice::from_ref(&step2),
        &rot_scene.entities,
        &mut tex_mgr,
        &atlas_rot.layout,
    );
    let neg_x_rot = batches_rot
        .values()
        .flat_map(|(verts, _)| verts.iter())
        .filter(|v| v.normal[0] < -0.9)
        .count();
    assert!(neg_x_rot > 0, "Tilted 5 deg OBB neighbor must not cull -X face!");
}