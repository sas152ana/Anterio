use anterio::camera::FpsCamera;
use anterio::physics::PlayerPhysics;
use anterio::scene::{Entity, Scene};
use glam::Vec3;

#[test]
fn test_surface_height_with_and_without_hole() {
    let mut scene = Scene::new();
    let physics = PlayerPhysics::new();

    // 1. На чистом полу (без сущностей) высота = 0.0
    let h1 = physics.get_surface_height_in_subspace(0.0, 0.0, &scene, scene.active_subspace);
    assert!((h1 - 0.0).abs() < 1e-4);

    // 2. Создаем блок высотой 1.0 на полу (от Y=0 до Y=1)
    let block = Entity::new(Vec3::new(0.0, 0.5, 0.0), Vec3::new(2.0, 1.0, 2.0));
    scene.add_entity(block, false);
    let h2 = physics.get_surface_height_in_subspace(0.0, 0.0, &scene, scene.active_subspace);
    assert!((h2 - 1.0).abs() < 1e-4);

    // 3. Создаем дыру в полу на позиции (10, 0, 10)
    let mut hole = Entity::new(Vec3::new(10.0, 0.0, 10.0), Vec3::new(2.0, 0.05, 2.0));
    hole.is_hole = true;
    scene.add_entity(hole, false);

    // Внутри дыры твердого пола нет -> высота -infinity
    let h3 = physics.get_surface_height_in_subspace(10.0, 10.0, &scene, scene.active_subspace);
    assert!(h3 == f32::NEG_INFINITY);
}

#[test]
fn test_step_climbing() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();
    // Игрок стоит на полу Y = 1.8 (ноги на Y = 0.0) перед ступенькой высотой 0.4м
    let mut camera = FpsCamera::new(Vec3::new(0.0, 1.8, 0.0));
    camera.yaw = 0.0; // смотрим по +X

    // Ступенька высотой 0.4м (от X=0.2 до X=1.2, от Y=0 до Y=0.4)
    let step = Entity::new(Vec3::new(0.7, 0.2, 0.0), Vec3::new(1.0, 0.4, 2.0));
    scene.add_entity(step, false);

    // Игрок идет вперед (+X)
    let _ = physics.update_with_portals(
        &mut camera,
        &mut scene,
        true,  // forward
        false, // backward
        false, // left
        false, // right
        false, // jump
        false, // crouch
        false, // sprint
        0.05,  // dt
    );

    // Персонаж должен зашагнуть на ступеньку: ноги на Y=0.4, глаза на Y = 0.4 + 1.8 = 2.2
    assert!(camera.pos.y >= 2.19, "Expected stepped up camera Y >= 2.19, got {}", camera.pos.y);
    assert!(physics.is_grounded);
}

#[test]
fn test_crouching_height_transition() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();
    let mut camera = FpsCamera::new(Vec3::new(0.0, 1.8, 0.0));

    assert!((physics.player_height - 1.8).abs() < 1e-4);

    // Удерживаем приседание (crouch = true) в течение нескольких кадров
    for _ in 0..10 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            false, false, false, false, false,
            true,  // crouch
            false,
            0.05,
        );
    }

    // Рост игрока должен плавно уменьшаться в сторону 1.2
    assert!(physics.player_height < 1.6);
    assert!(physics.player_height >= 1.2);
}

#[test]
fn test_swimming_buoyancy() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();
    // Персонаж находится внутри бассейна с плотностью 0.8 (вода)
    let mut camera = FpsCamera::new(Vec3::new(0.0, 1.8, 0.0));

    let mut water = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(10.0, 2.0, 10.0));
    water.density = 0.8; // полупрозрачная жидкость
    scene.add_entity(water, false);

    // Обновляем физику (без прыжков и приседаний)
    let _ = physics.update_with_portals(
        &mut camera,
        &mut scene,
        false, false, false, false, false, false, false,
        0.05,
    );

    // В воде действует гидродинамическое сопротивление и сила Архимеда
    // Падение происходит значительно медленнее, чем свободное падение в воздухе (-20 * 0.05 = -1.0)
    assert!(physics.vertical_velocity.abs() < 0.6);
}

#[test]
fn test_void_fall_respawn() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();
    // Игрок выпал сквозь дыру в подвал и летит глубоко вниз (Y = -25.0)
    let mut camera = FpsCamera::new(Vec3::new(0.0, -25.0, 0.0));
    physics.last_stable_pos = Vec3::new(5.0, 1.8, 5.0);

    let (notif, _) = physics.update_with_portals(
        &mut camera,
        &mut scene,
        false, false, false, false, false, false, false,
        0.05,
    );

    // Должен сработать триггер спавна на безопасную позицию
    assert!(notif.is_some());
    // Игрок возвращен на твердую поверхность пола
    assert!(camera.pos.y >= 1.8);
    assert_eq!(physics.vertical_velocity, 0.0);
}

#[test]
fn test_crouch_under_low_ceiling() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();
    // Потолок на высоте от 1.45м до 1.65м над игроком
    let ceiling = Entity::new(Vec3::new(0.0, 1.55, 0.0), Vec3::new(4.0, 0.2, 4.0));
    scene.add_entity(ceiling, false);

    // Игрок сидит под потолком (ноги на 0.0, рост 1.2, камера на 1.2)
    let mut camera = FpsCamera::new(Vec3::new(0.0, 1.2, 0.0));
    physics.player_height = 1.2;
    physics.is_grounded = true;

    // Отпускаем присед (crouch = false), находясь под низким потолком
    for _ in 0..10 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            false, false, false, false, false,
            false, // crouch отпущен
            false,
            0.05,
        );
    }

    // Игрок не должен встать сквозь потолок
    assert!(physics.player_height <= 1.25, "Player stood up through low ceiling! height={}", physics.player_height);

    // Выводим игрока из-под потолка (X = 5.0) и обновляем ещё раз
    camera.pos.x = 5.0;
    for _ in 0..15 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            false, false, false, false, false,
            false,
            false,
            0.05,
        );
    }
    assert!(physics.player_height > 1.6, "Player failed to stand up in open air! height={}", physics.player_height);
}

#[test]
fn test_no_tunneling_through_thin_door_on_lag() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();

    // Ультратонкая закрытая дверь толщиной 2 см (z ∈ [-0.01, +0.01])
    let mut thin_door = Entity::new(Vec3::new(0.0, 1.2, 0.0), Vec3::new(2.0, 2.4, 0.02));
    thin_door.is_door = true;
    scene.add_entity(thin_door, false);

    // Игрок стоит спереди (z = 0.5) и бежит со спринтом прямо в дверь (на -Z, yaw = -90) при лаге dt = 0.1s
    let mut camera = FpsCamera::new(Vec3::new(0.0, 1.8, 0.5));
    camera.yaw = -90.0;
    physics.is_grounded = true;

    for _ in 0..30 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            true,  // forward
            false, false, false,
            false, false,
            true,  // sprint (10 м/с -> 1.0м за шаг без CCD!)
            0.1,   // сильный лаг 10 FPS
        );
        assert!(
            camera.pos.z >= 0.30,
            "Player tunneled through 2cm thin door! z = {}",
            camera.pos.z
        );
    }
}

#[test]
fn test_no_fall_through_ground_on_high_speed_and_lag() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();

    // Падение с высоты 40м со стартовой скоростью -35 м/с при сильном лаге dt = 0.1s
    let mut camera = FpsCamera::new(Vec3::new(0.0, 40.0, 0.0));
    physics.vertical_velocity = -35.0;

    for _ in 0..25 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            false, false, false, false, false, false, false,
            0.1,
        );
        assert!(
            camera.pos.y >= 1.79,
            "Player fell through global floor y=0 during high-speed lag! y = {}",
            camera.pos.y
        );
    }
    assert!(physics.is_grounded);
}

#[test]
fn test_no_tunneling_in_diagonal_corner() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();

    // Острый угол из двух тонких стен толщиной 0.04м: x = 0 и z = 0
    let wall_x = Entity::new(Vec3::new(0.0, 1.5, 2.0), Vec3::new(0.04, 3.0, 4.0));
    let wall_z = Entity::new(Vec3::new(2.0, 1.5, 0.0), Vec3::new(4.0, 3.0, 0.04));
    scene.add_entity(wall_x, false);
    scene.add_entity(wall_z, false);

    // Игрок в углу (x = 0.6, z = 0.6) жмет диагонально в угол (-X, -Z) со спринтом и лагом
    let mut camera = FpsCamera::new(Vec3::new(0.6, 1.8, 0.6));
    camera.yaw = -135.0;
    physics.is_grounded = true;

    for _ in 0..20 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            true, false, false, false, false, false, true,
            0.1,
        );
        assert!(camera.pos.x >= 0.30 && camera.pos.z >= 0.30, "Corner tunneling! pos = {:?}", camera.pos);
    }
}

#[test]
fn test_walk_through_low_density_and_ghost_blocks() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();

    // 1. Полностью призрачная непрозрачная стена (density = 0.0, alpha = 1.0)
    let mut ghost_wall = Entity::new(Vec3::new(1.5, 1.5, 0.0), Vec3::new(0.2, 3.0, 4.0));
    ghost_wall.density = 0.0;
    scene.add_entity(ghost_wall, false);

    // 2. Лёгкий туманный блок (density = 0.15 < 0.25): проходим, но замедляет
    let mut mist_block = Entity::new(Vec3::new(4.0, 1.5, 0.0), Vec3::new(2.0, 3.0, 4.0));
    mist_block.density = 0.15;
    mist_block.faces_colors = [[0.8, 0.9, 1.0, 0.35, 0.0, 0.0]; 6];
    scene.add_entity(mist_block, false);

    let mut camera = FpsCamera::new(Vec3::new(0.0, 1.8, 0.0));
    camera.yaw = 0.0; // +X
    physics.is_grounded = true;

    for _ in 0..40 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            true, false, false, false, false, false, false,
            0.05,
        );
    }

    assert!(camera.pos.x > 4.5, "Player failed to walk through density=0.0/0.15 blocks! x={}", camera.pos.x);
    assert!(physics.is_grounded, "Player should walk on floor inside light mist block");
}

#[test]
fn test_climb_out_of_pool_with_rim_elevated_floor_and_global_hole() {
    // 1. Бассейн в вырезе глобального пола с бортиком (+0.20) и водой до -0.10 (как в scene.json)
    {
        let mut scene = Scene::new();
        let mut physics = PlayerPhysics::new();

        let mut hole = Entity::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(6.0, 0.06, 6.0));
        hole.is_hole = true;
        scene.add_entity(hole, false);

        let floor_bot = Entity::new(Vec3::new(0.0, -2.5, 0.0), Vec3::new(6.4, 0.2, 6.4));
        let rim_right = Entity::new(Vec3::new(3.1, -1.1, 0.0), Vec3::new(0.2, 2.6, 6.4)); // top = +0.20
        let mut water = Entity::new(Vec3::new(0.0, -1.25, 0.0), Vec3::new(6.0, 2.3, 6.0)); // top = -0.10
        water.density = 0.72;
        scene.add_entity(floor_bot, false);
        scene.add_entity(rim_right, false);
        scene.add_entity(water, false);

        let mut camera = FpsCamera::new(Vec3::new(2.0, 0.0, 0.0));
        camera.yaw = 0.0; // Плывем вправо (+X) к бортику
        for _ in 0..80 {
            let _ = physics.update_with_portals(
                &mut camera,
                &mut scene,
                true, false, false, false,
                true, // Space (всплыть) + W (вперед)
                false, false,
                0.03,
            );
        }
        assert!(
            camera.pos.x >= 3.0 && camera.pos.y >= 1.99,
            "Failed to climb out onto +0.20 pool rim without ladder! pos={:?}",
            camera.pos
        );
    }

    // 2. Бассейн в приподнятом полу (пол на y = 1.0м, вода до y = 0.90м, без лестницы)
    {
        let mut scene = Scene::new();
        let mut physics = PlayerPhysics::new();

        let basin_floor = Entity::new(Vec3::new(0.0, -0.5, 0.0), Vec3::new(8.0, 0.2, 8.0));
        let elevated_deck = Entity::new(Vec3::new(10.5, 0.25, 0.0), Vec3::new(15.0, 1.5, 8.0)); // x=3.0..18.0, top = 1.00
        let mut water = Entity::new(Vec3::new(0.0, 0.25, 0.0), Vec3::new(6.0, 1.3, 6.0)); // min=-0.40, max=+0.90
        water.density = 0.72;
        scene.add_entity(basin_floor, false);
        scene.add_entity(elevated_deck, false);
        scene.add_entity(water, false);

        let mut camera = FpsCamera::new(Vec3::new(2.0, 0.9, 0.0));
        camera.yaw = 0.0;
        for _ in 0..80 {
            let _ = physics.update_with_portals(
                &mut camera,
                &mut scene,
                true, false, false, false,
                true,
                false, false,
                0.03,
            );
        }
        assert!(
            camera.pos.x >= 3.1 && camera.pos.y >= 2.79,
            "Failed to climb out onto 1.0m elevated deck from pool! pos={:?}",
            camera.pos
        );
    }

    // 3. Бассейн в вырезе глобального пола y = 0.0 вообще без бортиков (вода вровень на 0.0)
    {
        let mut scene = Scene::new();
        let mut physics = PlayerPhysics::new();

        let mut hole = Entity::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(6.0, 0.06, 6.0));
        hole.is_hole = true;
        scene.add_entity(hole, false);

        let basin_bot = Entity::new(Vec3::new(0.0, -2.0, 0.0), Vec3::new(6.0, 0.2, 6.0));
        let mut water = Entity::new(Vec3::new(0.0, -0.95, 0.0), Vec3::new(6.0, 1.9, 6.0)); // top = 0.0
        water.density = 0.72;
        scene.add_entity(basin_bot, false);
        scene.add_entity(water, false);

        let mut camera = FpsCamera::new(Vec3::new(2.2, 0.0, 0.0));
        camera.yaw = 0.0;
        for _ in 0..80 {
            let _ = physics.update_with_portals(
                &mut camera,
                &mut scene,
                true, false, false, false,
                true,
                false, false,
                0.03,
            );
        }
        assert!(
            camera.pos.x >= 3.1 && camera.pos.y >= 1.79,
            "Failed to exit global-floor cutout pool without sinking! pos={:?}",
            camera.pos
        );
    }
}

#[test]
fn test_pool_steps_climbing_while_swimming() {
    let mut scene = Scene::new();
    let mut physics = PlayerPhysics::new();

    // Вода глубиной 2.0м (от y=0.0 до y=2.0), внутри ступеньки 0.5м и 1.0м
    let mut water = Entity::new(Vec3::new(0.0, 1.0, 0.0), Vec3::new(10.0, 2.0, 6.0));
    water.density = 0.72;
    let step1 = Entity::new(Vec3::new(1.5, 0.25, 0.0), Vec3::new(1.0, 0.5, 4.0)); // top = 0.5
    let step2 = Entity::new(Vec3::new(3.25, 0.50, 0.0), Vec3::new(2.5, 1.0, 4.0)); // top = 1.0 (x=2.0..4.5)
    scene.add_entity(water, false);
    scene.add_entity(step1, false);
    scene.add_entity(step2, false);

    // Стоим в воде на глобальном полу перед ступеньками и идем вперед (+X) без пробела
    let mut camera = FpsCamera::new(Vec3::new(0.3, 1.8, 0.0));
    camera.yaw = 0.0;
    for _ in 0..80 {
        let _ = physics.update_with_portals(
            &mut camera,
            &mut scene,
            true, false, false, false,
            false, false, false,
            0.03,
        );
    }
    assert!(
        camera.pos.x >= 2.2 && camera.pos.y >= 2.79,
        "Failed to climb 0.5m underwater steps automatically! pos={:?}",
        camera.pos
    );
}