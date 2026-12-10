use anterio::scene::{Entity, TextureUtils, UvData};
use anterio::ui::{hsv_to_rgb, rgb_to_hsv};
use glam::{Vec2, Vec3};

#[test]
fn test_uv_rotation_around_y() {
    let mut ent = Entity::new(Vec3::ZERO, Vec3::new(2.0, 1.0, 3.0));
    ent.faces_uv_data[2].rot = 0; // Верхняя грань

    // Поворот вокруг оси Y (axis 1) по часовой стрелке (direction 1)
    TextureUtils::rotate_entity_data(&mut ent, 1, 1);

    // Должен измениться угол поворота UV на верхней грани
    assert_eq!(ent.faces_uv_data[2].rot, 3);
}

#[test]
fn test_uv_mirroring() {
    let mut ent = Entity::new(Vec3::ZERO, Vec3::new(2.0, 1.0, 3.0));
    assert_eq!(ent.faces_uv_data[2].fliph, false);

    // Зеркалирование вдоль оси X (axis 0) инвертирует fliph для затронутых граней [2, 3, 4, 5]
    TextureUtils::mirror_entity_data(&mut ent, 0);
    assert_eq!(ent.faces_uv_data[2].fliph, true);

    // Повторное зеркалирование возвращает в исходное состояние
    TextureUtils::mirror_entity_data(&mut ent, 0);
    assert_eq!(ent.faces_uv_data[2].fliph, false);
}

#[test]
fn test_preserve_texture_pos_on_scale_and_move() {
    let old_ent = Entity::new(Vec3::ZERO, Vec3::new(4.0, 2.0, 0.2));

    // Смещённый и суженный фрагмент стены после разреза
    let mut new_ent = Entity::new(Vec3::new(1.0, 0.0, 0.0), Vec3::new(2.0, 2.0, 0.2));

    TextureUtils::preserve_texture_pos(&old_ent, &mut new_ent);

    // Масштаб UV по ширине (U) для лицевой грани (+Z, face 4) должен адаптироваться к уменьшению ширины блока в 2 раза
    assert!((new_ent.faces_uv_data[4].scl[0] - 2.0).abs() < 1e-4);
}

#[test]
fn test_color_space_conversions() {
    // Красный
    let (h, s, v) = rgb_to_hsv(1.0, 0.0, 0.0);
    assert!((h - 0.0).abs() < 1e-3);
    assert!((s - 1.0).abs() < 1e-3);
    assert!((v - 1.0).abs() < 1e-3);

    let (r, g, b) = hsv_to_rgb(h, s, v);
    assert!((r - 1.0).abs() < 1e-3);
    assert!((g - 0.0).abs() < 1e-3);
    assert!((b - 0.0).abs() < 1e-3);

    // Зелёный (Hue = 1/3 ~ 0.333)
    let (h_g, s_g, v_g) = rgb_to_hsv(0.0, 1.0, 0.0);
    assert!((h_g - 1.0 / 3.0).abs() < 1e-3);
    let (r_g, g_g, b_g) = hsv_to_rgb(h_g, s_g, v_g);
    assert!((r_g - 0.0).abs() < 1e-3);
    assert!((g_g - 1.0).abs() < 1e-3);
    assert!((b_g - 0.0).abs() < 1e-3);
}

#[test]
fn test_uv_rotation_all_axes_and_mirror_axes() {
    let mut ent = Entity::new(Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0));
    for f in 0..6 {
        ent.faces_uv_data[f].rot = 0;
        ent.faces_textures[f] = Some(format!("face_{}.png", f));
    }

    // Поворот вокруг Y (+1): верх(2) -> 3, низ(3) -> 1 (противоположное направление)
    TextureUtils::rotate_entity_data(&mut ent, 1, 1);
    assert_eq!(ent.faces_uv_data[2].rot, 3);
    assert_eq!(ent.faces_uv_data[3].rot, 1);
    assert_eq!(ent.faces_textures[5].as_deref(), Some("face_0.png"));

    // Обратный поворот (-1) возвращает всё точно в исходное состояние
    TextureUtils::rotate_entity_data(&mut ent, 1, -1);
    for f in 0..6 {
        assert_eq!(ent.faces_uv_data[f].rot, 0);
        assert_eq!(ent.faces_textures[f].as_deref(), Some(format!("face_{}.png", f).as_str()));
    }

    // Поворот вокруг X (+1): грань 3->5 и 5->2 переворачиваются на 180°, 0 -> 3, 1 -> 1
    TextureUtils::rotate_entity_data(&mut ent, 0, 1);
    assert_eq!(ent.faces_uv_data[0].rot, 3);
    assert_eq!(ent.faces_uv_data[1].rot, 1);
    assert_eq!(ent.faces_uv_data[2].rot, 2);
    assert_eq!(ent.faces_uv_data[5].rot, 2);
    TextureUtils::rotate_entity_data(&mut ent, 0, -1);
    for f in 0..6 {
        assert_eq!(ent.faces_uv_data[f].rot, 0);
    }

    // Поворот вокруг Z (+1): грани 0..4 крутятся на 3, грань 5 на 1
    TextureUtils::rotate_entity_data(&mut ent, 2, 1);
    for f in 0..=4 {
        assert_eq!(ent.faces_uv_data[f].rot, 3);
    }
    assert_eq!(ent.faces_uv_data[5].rot, 1);
    TextureUtils::rotate_entity_data(&mut ent, 2, -1);
    for f in 0..6 {
        assert_eq!(ent.faces_uv_data[f].rot, 0);
    }

    // Зеркалирование по Y инвертирует flipv (вертикаль) боковых граней 0,1,4,5 (или fliph, если rot нечетный)
    ent.faces_uv_data[0].rot = 0;
    ent.faces_uv_data[4].rot = 1;
    TextureUtils::mirror_entity_data(&mut ent, 1);
    assert!(ent.faces_uv_data[0].flipv && !ent.faces_uv_data[0].fliph);
    assert!(ent.faces_uv_data[4].fliph && !ent.faces_uv_data[4].flipv);
}

#[test]
fn test_uv_arbitrary_angle_rotation_and_aspect() {
    let mut uv = UvData::default();
    uv.scl = [0.5, 1.0]; // Квадратная текстура 2м x 2м на стене 4м x 2м (aspect = 2.0)

    // Поворот шагами по 5°, 1° и 15°
    uv.rotate_by_deg(5.0);
    assert!((uv.total_angle_deg() - 5.0).abs() < 1e-4);
    uv.rotate_by_deg(1.0);
    assert!((uv.total_angle_deg() - 6.0).abs() < 1e-4);
    uv.rotate_by_deg(-15.0);
    assert!((uv.total_angle_deg() - 351.0).abs() < 1e-4);

    // Доводим до ровно 90° -> автоматически канонизируется в rot = 1, angle = 0
    uv.set_total_angle_deg(90.0);
    assert_eq!(uv.rot, 1);
    assert!(uv.angle.abs() < 1e-5);

    // При повороте на 45° на стене 4м x 2м (aspect = 2.0) квадратная картинка 2x2м сохраняет ортогональность и масштаб 1:1
    uv.set_total_angle_deg(45.0);
    let wall_w = 4.0f32;
    let wall_h = 2.0f32;
    let aspect = wall_w / wall_h;
    // Две перпендикулярные мировые точки на расстоянии 1м от центра вдоль диагонали 45°:
    // Вверх-вправо (cos45, sin45) м -> в долях стены (dx / 4, dy / 2)
    let d = std::f32::consts::FRAC_1_SQRT_2;
    let pt_up_tex = Vec2::new(0.5 + d / wall_w, 0.5 + d / wall_h);
    let pt_right_tex = Vec2::new(0.5 + d / wall_w, 0.5 - d / wall_h);
    let uv_u = uv.transform_face_uv(pt_up_tex, aspect);
    let uv_r = uv.transform_face_uv(pt_right_tex, aspect);
    // Длина векторов от центра (0.5, 0.5) должна быть одинаковой (0.5 в UV-единицах, т.е. ровно 1м от центра)
    assert!(((uv_u - Vec2::splat(0.5)).length() - 0.5).abs() < 1e-4);
    assert!(((uv_r - Vec2::splat(0.5)).length() - 0.5).abs() < 1e-4);
    // И они строго ортогональны друг другу
    assert!((uv_u - Vec2::splat(0.5)).dot(uv_r - Vec2::splat(0.5)).abs() < 1e-4);
}

#[test]
fn test_uv_arbitrary_angle_preserve_on_slice_and_json_compat() {
    let mut old_ent = Entity::new(Vec3::ZERO, Vec3::new(4.0, 2.0, 0.2));
    old_ent.faces_textures[4] = Some("tex.png".to_string());
    old_ent.faces_uv_data[4].scl = [0.5, 1.0];
    old_ent.faces_uv_data[4].set_total_angle_deg(37.0);

    // Разрезали стену пополам (оставили правую половину шириной 2м со сдвигом центра +1м)
    let mut new_ent = Entity::new(Vec3::new(1.0, 0.0, 0.0), Vec3::new(2.0, 2.0, 0.2));
    new_ent.faces_textures[4] = Some("tex.png".to_string());
    new_ent.faces_uv_data[4] = old_ent.faces_uv_data[4].clone();
    TextureUtils::preserve_texture_pos(&old_ent, &mut new_ent);

    // Одна и та же мировая точка на передней грани (+Z): X = 1.5м, Y = 0.4м
    let old_uv = old_ent.faces_uv_data[4].transform_face_uv(
        Vec2::new(0.5 + 1.5 / 4.0, 0.5 + 0.4 / 2.0),
        4.0 / 2.0,
    );
    let new_uv = new_ent.faces_uv_data[4].transform_face_uv(
        Vec2::new(0.5 + (1.5 - 1.0) / 2.0, 0.5 + 0.4 / 2.0),
        2.0 / 2.0,
    );
    assert!((old_uv - new_uv).length() < 1e-4);

    // Проверка обратной совместимости JSON: старый формат без поля angle
    let legacy_json = r#"{"off":[0.1,-0.2],"scl":[0.5,1.0],"rot":2,"fliph":false,"flipv":true}"#;
    let parsed: UvData = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(parsed.rot, 2);
    assert!(parsed.angle.abs() < 1e-6);
    assert!((parsed.total_angle_deg() - 180.0).abs() < 1e-4);

    // Новый формат сохраняет произвольный угол и восстанавливает его после десериализации
    let saved_json = serde_json::to_string(&old_ent.faces_uv_data[4]).unwrap();
    assert!(saved_json.contains("angle"));
    let loaded: UvData = serde_json::from_str(&saved_json).unwrap();
    assert!((loaded.total_angle_deg() - 37.0).abs() < 1e-4);
}