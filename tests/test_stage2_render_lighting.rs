use anterio::config::{CHUNK_SIZE, DEFAULT_FOG_DISTANCE, MAX_MIRRORS, MAX_OCCLUDERS, MAX_POINT_LIGHTS};
use anterio::math::{Aabb, Ray};
use anterio::render::{
    build_default_frag_shader, BatchVertex, SpriteVertex, Vertex, DEFAULT_VERT_SHADER,
};
use glam::{Vec3, Vec4};

#[test]
fn test_vertex_layouts_and_sizes() {
    // 1. Главный вершинный буфер сцены: 15 float = 60 байт
    // pos(3) + col(4) + norm(3) + uv(2) + emission(1) + gloss(1) + reflect(1) = 15 float
    assert_eq!(
        std::mem::size_of::<Vertex>(),
        60,
        "Vertex size must be exactly 60 bytes (stride matching shader attributes 0..6)"
    );

    let v = Vertex::new(
        [1.0, 2.0, 3.0],
        [1.0, 0.5, 0.25, 1.0],
        [0.0, 1.0, 0.0],
        [0.5, 0.5],
        0.8,
        0.5,
        0.9,
    );
    assert_eq!(v.pos, [1.0, 2.0, 3.0]);
    assert_eq!(v.color, [1.0, 0.5, 0.25, 1.0]);
    assert_eq!(v.normal, [0.0, 1.0, 0.0]);
    assert_eq!(v.uv, [0.5, 0.5]);
    assert_eq!(v.emission, 0.8);
    assert_eq!(v.gloss, 0.5);
    assert_eq!(v.reflect, 0.9);

    // 2. Буфер линий и примитивов (BatchRenderer): 7 float = 28 байт
    assert_eq!(std::mem::size_of::<BatchVertex>(), 28);

    // 3. Буфер UI и спрайтов (SpriteRenderer): 9 float = 36 байт
    assert_eq!(std::mem::size_of::<SpriteVertex>(), 36);
}

#[test]
fn test_shader_source_generation_and_uniforms() {
    let frag_src = build_default_frag_shader();

    // Проверка версии и директив
    assert!(frag_src.contains("#version 330 core"));
    assert!(frag_src.contains(&format!("#define MAX_MIRRORS {}", MAX_MIRRORS)));
    assert!(frag_src.contains(&format!("#define MAX_OCCLUDERS {}", MAX_OCCLUDERS)));
    assert!(frag_src.contains(&format!("#define NR_POINT_LIGHTS {}", MAX_POINT_LIGHTS)));

    // Проверка единого 2DArray семплера отражений и RGBA32F data-текстуры зеркал
    assert!(frag_src.contains("uniform sampler2DArray uTexReflections;"));
    assert!(frag_src.contains("uniform sampler2DArray uTexBounce;"));
    assert!(frag_src.contains("uniform sampler2D uMirrorDataTex;"));
    assert!(frag_src.contains("texelFetch(uMirrorDataTex, ivec2(0, i), 0)"));
    assert!(frag_src.contains("texelFetch(uMirrorDataTex, ivec2(2, i), 0)"));
    assert!(frag_src.contains("uniform vec2 uReflTexSize;"));
    assert!(frag_src.contains("texture(uTexReflections, vec3(reflUV, float(i)))"));

    // Проверка наличия ключевых алгоритмических блоков
    assert!(frag_src.contains("rayAABBIntersect"));
    assert!(frag_src.contains("applyGlassFilter"));
    assert!(frag_src.contains("hash33"));
    assert!(frag_src.contains("calculateAO"));
    assert!(frag_src.contains("ignNoise"));
    assert!(frag_src.contains("uShadowInvSizes"));
    assert!(frag_src.contains("GOLDEN_ANGLE"));
    assert!(frag_src.contains("uBoxColor"));
    assert!(frag_src.contains("uBoxMin"));
    assert!(frag_src.contains("uBoxMax"));

    // Проверка вершинного шейдера
    assert!(DEFAULT_VERT_SHADER.contains("layout (location = 0) in vec3 aPos;"));
    assert!(DEFAULT_VERT_SHADER.contains("layout (location = 6) in float aReflect;"));
    assert!(DEFAULT_VERT_SHADER.contains("uniform vec4 uClipPlane;"));
    assert!(DEFAULT_VERT_SHADER.contains("gl_ClipDistance[0] = dot(worldPos, uClipPlane);"));
    assert!(DEFAULT_VERT_SHADER.contains("useWorldUV"));
}

#[test]
fn test_planar_reflection_math() {
    // Камера в точке (0, 1.8, 5), смотрит вперед по -Z
    let cam_pos = Vec3::new(0.0, 1.8, 5.0);
    let cam_front = Vec3::NEG_Z;
    let cam_up = Vec3::Y;

    // Зеркало на стене X = 10, смотрящее внутрь комнаты по нормали -X
    let mirror_center = Vec3::new(10.0, 1.8, 5.0);
    let mirror_normal = Vec3::NEG_X;

    // Уравнение плоскости: dot(normal, point) + d = 0 => d = -dot(normal, point)
    let d = -mirror_normal.dot(mirror_center);
    assert!((d - 10.0).abs() < 1e-5);

    // Отражение позиции камеры: P' = P - 2*(dot(P, n) + d)*n
    let dist_to_plane = mirror_normal.dot(cam_pos) + d;
    let mirrored_pos = cam_pos - 2.0 * dist_to_plane * mirror_normal;

    // Зеркало на X=10 отражает камеру с X=0 на X=20
    assert!((mirrored_pos.x - 20.0).abs() < 1e-5);
    assert!((mirrored_pos.y - 1.8).abs() < 1e-5);
    assert!((mirrored_pos.z - 5.0).abs() < 1e-5);

    // Отражение векторов направления
    let mirrored_front = cam_front - 2.0 * (mirror_normal.dot(cam_front)) * mirror_normal;
    let mirrored_up = cam_up - 2.0 * (mirror_normal.dot(cam_up)) * mirror_normal;

    // Так как луч -Z перпендикулярен нормали -X, направление взгляда по Z не меняется
    assert!((mirrored_front - Vec3::NEG_Z).length() < 1e-5);
    assert!((mirrored_up - Vec3::Y).length() < 1e-5);

    // Проверка уравнения отсекающей плоскости: (nx, ny, nz, d - 0.05)
    let clip_plane = Vec4::new(mirror_normal.x, mirror_normal.y, mirror_normal.z, d - 0.05);
    assert_eq!(clip_plane, Vec4::new(-1.0, 0.0, 0.0, 9.95));
}

#[test]
fn test_sun_and_moon_celestial_angles() {
    // Вспомогательная функция вычисления вектора солнца как в App::update_celestial_lighting
    let compute_sun_vector = |time_deg: f32, tilt_deg: f32, rot_deg: f32| -> Vec3 {
        let rad_time = time_deg.to_radians();
        let rad_tilt = tilt_deg.to_radians();
        let rad_rot = rot_deg.to_radians();

        let base_x = rad_time.cos();
        let base_y = rad_time.sin();
        let base_z = rad_tilt.tan();
        let c_rot = rad_rot.cos();
        let s_rot = rad_rot.sin();

        let final_x = base_x * c_rot - base_z * s_rot;
        let final_y = base_y;
        let final_z = base_x * s_rot + base_z * c_rot;

        Vec3::new(final_x, final_y, final_z).normalize_or_zero()
    };

    // Полдень (90 градусов): солнце высоко в зените (Y > 0)
    let noon_sun = compute_sun_vector(90.0, 20.0, 0.0);
    assert!(noon_sun.y > 0.85);
    assert!((noon_sun.length() - 1.0).abs() < 1e-4);

    // Полночь (270 градусов): солнце глубоко под горизонтом (Y < 0)
    let midnight_sun = compute_sun_vector(270.0, 20.0, 0.0);
    assert!(midnight_sun.y < -0.85);

    // Луна находится строго напротив солнца
    let moon_dir = -noon_sun;
    assert!(moon_dir.y < -0.85);
}

#[test]
fn test_chunk_frustum_and_distance_culling() {
    let cam_pos = Vec3::new(0.0, 1.8, 0.0);
    let cam_front = Vec3::NEG_Z; // Смотрим строго на север (-Z)
    let fog_distance = DEFAULT_FOG_DISTANCE; // 100.0

    let check_visibility = |cx: i32, cy: i32, cz: i32, is_mirror: bool| -> bool {
        let center_x = cx as f32 * CHUNK_SIZE + CHUNK_SIZE * 0.5;
        let center_y = cy as f32 * CHUNK_SIZE + CHUNK_SIZE * 0.5;
        let center_z = cz as f32 * CHUNK_SIZE + CHUNK_SIZE * 0.5;

        let dx = center_x - cam_pos.x;
        let dy = center_y - cam_pos.y;
        let dz = center_z - cam_pos.z;
        let dist_sq = dx * dx + dy * dy + dz * dz;

        // Близкие чанки (< 25м) видны всегда
        if dist_sq < 625.0 {
            return true;
        }

        // Дальние чанки за туманом отсекаются
        let max_dist = fog_distance + CHUNK_SIZE * 2.0;
        if dist_sq > max_dist * max_dist {
            return false;
        }

        let dist = dist_sq.sqrt();
        let to_chunk = Vec3::new(dx / dist, dy / dist, dz / dist);
        let dot = to_chunk.dot(cam_front);

        if is_mirror {
            dot > -0.5
        } else {
            dot > 0.35
        }
    };

    // 1. Чанк вокруг игрока (0, 0, 0) — всегда виден
    assert!(check_visibility(0, 0, 0, false));

    // 2. Чанк прямо по курсу взгляда (0, 0, -5) -> Z = -50м — виден
    assert!(check_visibility(0, 0, -5, false));

    // 3. Боковой/косой чанк (4, 0, 1) -> X=45м, Z=15м (dot ≈ -0.31):
    // Обычная камера его отсекает (dot <= 0.35)
    assert!(!check_visibility(4, 0, 1, false));
    // Зеркальная камера с расширенным порогом (-0.5) его видит в боковом отражении (dot > -0.5)
    assert!(check_visibility(4, 0, 1, true));

    // 4. Чанк далеко за пределами тумана (Z = -500м, 50-й чанк) — отсекается дистанцией
    assert!(!check_visibility(0, 0, -50, false));
    assert!(!check_visibility(0, 0, -50, true));
}

#[test]
fn test_analytical_occluder_ray_intersection() {
    // Коробка-окклюдер 2x2x2 в центре (0, 1, 0)
    let aabb = Aabb::new(Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0));

    // Луч из точки (-5, 1, 0) в сторону +X (прямое попадание в левую грань)
    let hit_ray = Ray::new(Vec3::new(-5.0, 1.0, 0.0), Vec3::X);
    let hit_res = aabb.intersects_ray(&hit_ray);

    assert!(hit_res.is_some());
    let (dist, point, normal) = hit_res.unwrap();
    assert!((dist - 4.0).abs() < 1e-4); // До левой грани (-1.0) расстояние = 4.0
    assert!((point.x - -1.0).abs() < 1e-4);
    assert_eq!(normal, Vec3::NEG_X); // Нормаль входной грани: -X

    // Луч, летящий параллельно мимо коробки
    let miss_ray = Ray::new(Vec3::new(-5.0, 5.0, 0.0), Vec3::X);
    assert!(aabb.intersects_ray(&miss_ray).is_none());
}

#[test]
fn test_light_worker_large_wall_occluder_and_stained_glass() {
    use anterio::scene::{Entity, LightWorker};

    // Огромный потолок 160x0.2x20 в центре (0, 3, 0), игрок стоит под краем на X = 70 (> 60м от центра!)
    let ceiling = Entity::new(Vec3::new(0.0, 3.0, 0.0), Vec3::new(160.0, 0.2, 20.0));
    // Тонкий цветной витраж 3x2x0.02 рядом с игроком
    let mut stained_glass = Entity::new(Vec3::new(72.0, 1.5, 2.0), Vec3::new(3.0, 2.0, 0.02));
    stained_glass.faces_colors = [[0.9, 0.2, 0.1, 0.4, 0.0, 0.0]; 6];
    // Светящаяся лампа
    let mut lamp = Entity::new(Vec3::new(68.0, 2.5, 0.0), Vec3::splat(0.3));
    lamp.faces_colors = [[1.0, 0.9, 0.6, 1.0, 1.0, 0.0]; 6];

    let entities = vec![ceiling.clone(), stained_glass.clone(), lamp.clone()];
    let cam_pos = Vec3::new(70.0, 1.8, 0.0);

    let lw = LightWorker::new();
    lw.sync_now(&entities, cam_pos, &[]);
    let lw_state = lw.state.read();
    let occluders = &lw_state.occluders;
    let lights = &lw_state.visible_lights;

    // 1. Потолок длиной 160м НЕ должен отпадать при X = 70!
    assert!(
        occluders.iter().any(|o| (o.max.x - 80.0).abs() < 0.1),
        "160m ceiling was wrongly culled at 70m from its center!"
    );
    // 2. Тонкий витраж присутствует с цветом и альфой 0.4
    assert!(
        occluders.iter().any(|o| (o.color[0] - 0.9).abs() < 0.05 && (o.color[3] - 0.4).abs() < 0.05),
        "Stained glass occluder missing or wrong color/alpha!"
    );
    // 3. Светящаяся лампа собрана
    assert_eq!(lights.len(), 1);
}

#[test]
fn test_scene_raycast_opaque_passes_through_glass() {
    use anterio::scene::{Entity, Scene};

    let mut scene = Scene::new();
    // Стеклянная панель на Z = -2.0 (полупрозрачная)
    let mut glass = Entity::new(Vec3::new(0.0, 1.5, -2.0), Vec3::new(4.0, 3.0, 0.1));
    glass.faces_colors = [[0.2, 0.7, 1.0, 0.4, 0.0, 0.0]; 6];
    let glass_uid = glass.uid.clone();

    // Непрозрачное зеркало позади стекла на Z = -5.0
    let mut mirror = Entity::new(Vec3::new(0.0, 1.5, -5.0), Vec3::new(4.0, 3.0, 0.1));
    mirror.faces_reflectivity[4] = 1.0;
    let mirror_uid = mirror.uid.clone();

    scene.add_entity(glass, false);
    scene.add_entity(mirror, false);

    let ray = Ray::new(Vec3::new(0.0, 1.5, 2.0), Vec3::NEG_Z);

    // Обычный raycast попадает сначала в стекло
    let hit_any = scene.raycast_fast(&ray, true, 100.0).unwrap();
    assert_eq!(scene.entities[hit_any.0].uid, glass_uid);

    // raycast_opaque_in_subspace проходит сквозь стекло и находит зеркало!
    let hit_opaque = scene
        .raycast_opaque_in_subspace(scene.active_subspace, &ray, 100.0)
        .unwrap();
    assert_eq!(scene.entities[hit_opaque.0].uid, mirror_uid);
}

#[test]
fn test_spatial_grid_ray_candidates_and_shader_fast_paths() {
    use anterio::scene::{Entity, Scene};

    let mut scene = Scene::new();
    let target = Entity::new(Vec3::new(-15.0, 2.0, -15.0), Vec3::splat(2.0));
    let target_uid = target.uid.clone();
    scene.add_entity(target, false);

    // Диагональный луч в отрицательный квадрант
    let ray = Ray::new(Vec3::new(5.0, 2.0, 5.0), Vec3::new(-1.0, 0.0, -1.0));
    let mut cands = Vec::new();
    scene
        .spatial_grid
        .traverse_ray_chunks_in_subspace(0, &ray, 100.0, |list, _| {
            cands.extend_from_slice(list);
            None
        });
    assert!(!cands.is_empty());
    assert!(cands.iter().any(|&idx| scene.entities[idx].uid == target_uid));

    let frag_src = build_default_frag_shader();
    assert!(frag_src.contains("safeInvDir"));
    assert!(DEFAULT_VERT_SHADER.contains("uFlipNormal"));
}