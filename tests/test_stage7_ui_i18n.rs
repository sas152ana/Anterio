use anterio::i18n::{
    all_translation_pairs, detect_system_language, load_language_setting, save_language_setting,
    tr, Language, LanguageSettings,
};
use anterio::render::{
    measure_text, rasterize_text_badge_rgba, PlayerProfile, TextLabel,
};
use anterio::ui::{
    format_size, Button, FileDialog, PlayerMenuFocus, PlayerSettingsMenu, Slider,
};
use std::collections::{BTreeSet, HashSet};
use winit::keyboard::KeyCode;

fn extract_placeholders(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = s;
    while let Some(open) = rest.find('{') {
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('}') {
            out.insert(after_open[..close].to_string());
            rest = &after_open[close + 1..];
        } else {
            break;
        }
    }
    out
}

#[test]
fn test_i18n_translations_completeness() {
    assert_eq!(Language::ALL.len(), 20);

    let keys = [
        "GAMENAME", "RESUME_PROJECT", "NEW_PROJECT", "LOAD_PROJECT", "QUIT",
        "SAVE_PROJECT", "EXPORT_3D", "CLEAR_SCENE", "MAIN_MENU",
        "FPS_LIMIT_ON", "FPS_LIMIT_OFF", "FOG_DIST", "WALL_THICK",
        "SAVE_EXIT", "DONT_SAVE", "CANCEL", "SAVE_QUESTION",
        "TOOL", "AXIS", "VERT", "SNAP", "SIZE", "CONSTR", "MODE",
        "SELECT", "WALL", "BOX", "ROOM", "STRIP", "CUBE", "CUT", "SLICE", "DOOR_CREATOR",
        "NOTIF_SAVED", "NOTIF_UNDO", "NOTIF_REDO", "NOTIF_MERGED", "NOTIF_COPIED",
        "LANG_MENU_TITLE", "HUD_SUN_HINT_FMT", "HUD_HINT_GAME_FMT", "CAM_HINT_ADD_FMT",
    ];

    for &k in &keys {
        let en_val = tr(Language::En, k);
        let ru_val = tr(Language::Ru, k);

        // Проверяем, что в русском словаре есть перевод и он не равен английскому слову
        assert_ne!(ru_val, k, "Missing RU translation for key {}", k);
        assert_ne!(en_val, ru_val, "EN and RU should differ for key {}", k);
    }

    // Проверяем полноту и согласованность всех 20 словарей с базовым английским словарём
    let en_pairs = all_translation_pairs(Language::En);
    let en_keys: HashSet<&str> = en_pairs.iter().map(|&(k, _)| k).collect();
    assert_eq!(en_keys.len(), en_pairs.len(), "Duplicate keys in EN_PAIRS");

    let mut seen_indices = HashSet::new();
    let mut seen_labels = HashSet::new();
    for &lang in &Language::ALL {
        assert!(seen_indices.insert(lang.index()), "Duplicate language index {:?}", lang);
        assert!(
            seen_labels.insert(lang.native_label()),
            "Duplicate native label {:?}",
            lang
        );

        let pairs = all_translation_pairs(lang);
        let mut lang_keys = HashSet::with_capacity(pairs.len());
        for &(k, v) in pairs {
            assert!(lang_keys.insert(k), "Duplicate key '{}' in {:?}", k, lang);
            assert!(
                !v.trim().is_empty(),
                "Empty translation for key '{}' in {:?}",
                k,
                lang
            );
        }
        for &k in &en_keys {
            assert!(
                lang_keys.contains(k),
                "Missing key '{}' in {:?} dictionary",
                k,
                lang
            );
        }
        for &k in &lang_keys {
            assert!(
                en_keys.contains(k),
                "Extra unknown key '{}' in {:?} dictionary",
                k,
                lang
            );
        }
    }
}

#[test]
fn test_system_language_detection() {
    let lang = detect_system_language();
    assert!(Language::ALL.contains(&lang));

    let cases = [
        ("en_US.UTF-8", Language::En),
        ("ru_RU.UTF-8", Language::Ru),
        ("zh_CN.UTF-8", Language::ZhHans),
        ("zh-Hans", Language::ZhHans),
        ("zh_TW.UTF-8", Language::ZhHant),
        ("zh-HK", Language::ZhHant),
        ("es_ES.UTF-8", Language::Es),
        ("pt_BR.UTF-8", Language::Pt),
        ("fr_FR.UTF-8", Language::Fr),
        ("de_DE.UTF-8", Language::De),
        ("ar_SA.UTF-8", Language::Ar),
        ("hi_IN.UTF-8", Language::Hi),
        ("ja_JP.UTF-8", Language::Ja),
        ("ko_KR.UTF-8", Language::Ko),
        ("it_IT.UTF-8", Language::It),
        ("tr_TR.UTF-8", Language::Tr),
        ("pl_PL.UTF-8", Language::Pl),
        ("uk_UA.UTF-8", Language::Uk),
        ("vi_VN.UTF-8", Language::Vi),
        ("id_ID.UTF-8", Language::Id),
        ("th_TH.UTF-8", Language::Th),
        ("bn_BD.UTF-8", Language::Bn),
    ];
    for (raw, expected) in cases {
        assert_eq!(
            Language::from_locale_str(raw),
            Some(expected),
            "Locale parse mismatch for {}",
            raw
        );
    }
}

#[test]
fn test_file_dialog_size_formatting() {
    assert_eq!(format_size(500), "500.0 B");
    assert_eq!(format_size(1536), "1.5 KB");
    assert_eq!(format_size(10 * 1024 * 1024), "10.0 MB");
    assert_eq!(format_size(2 * 1024 * 1024 * 1024), "2.0 GB");
}

#[test]
fn test_file_dialog_sorting_and_navigation() {
    let mut fd = FileDialog::new(18.0);
    fd.sort_by = "name".to_string();
    fd.sort_reverse = false;
    fd.sort_items();

    // Папки всегда должны предшествовать файлам
    let mut seen_file = false;
    for entry in &fd.file_list {
        if !entry.is_dir {
            seen_file = true;
        } else if seen_file {
            panic!("Folder found after files in sorted list!");
        }
    }

    // Проверка истории путей
    let initial_path = fd.current_path.clone();
    if let Some(parent) = initial_path.parent() {
        fd.go_up(18.0);
        assert_eq!(fd.current_path, parent);

        fd.go_back(18.0);
        assert_eq!(fd.current_path, initial_path);

        fd.go_forward(18.0);
        assert_eq!(fd.current_path, parent);
    }
}

#[test]
fn test_ui_widgets_interaction() {
    // 1. Тест кнопки: хитбокс, наведение и нажатие
    let mut btn = Button::new(100.0, 100.0, 200.0, 50.0, "Test Button", 18.0);
    assert!(btn.check_hover(150.0, 125.0)); // Внутри
    assert!(btn.hovered);
    assert!(!btn.check_hover(50.0, 125.0));  // Слева
    assert!(!btn.hovered);
    assert!(!btn.check_hover(150.0, 200.0)); // Снизу

    // Проверка нажатия мыши
    assert!(btn.handle_mouse_down(150.0, 125.0));
    assert!(btn.pressed);
    assert!(btn.hovered);

    // Отпускание мыши
    assert!(btn.handle_mouse_up());
    assert!(!btn.pressed);

    // 2. Тест слайдера: диапазон и вычисление значений
    let mut slider = Slider::new(
        100.0, 100.0, 200.0, 20.0,
        20.0, 500.0, 100.0,
        "Fog", 18.0,
    );
    assert!((slider.value - 100.0).abs() < 1e-4);

    // Клик на середине слайдера (X = 200 при слайдере от 100 до 300) -> 50% шкалы
    assert!(slider.handle_mouse_down(200.0, 110.0));
    // 20 + (500 - 20) * 0.5 = 260.0
    assert!((slider.value - 260.0).abs() < 1.0);

    // 3. Тест UTF-8 курсора и редактирования в FileDialog
    let mut fd = FileDialog::new(18.0);
    fd.active = true;
    fd.mode = "save".to_string();
    fd.input_focused = true;
    fd.filename_input = "сцена.ant".to_string();
    fd.edit_cursor = 5; // после "сцена"
    fd.handle_char('1');
    assert_eq!(fd.filename_input, "сцена1.ant");
    assert_eq!(fd.edit_cursor, 6);

    fd.handle_backspace();
    assert_eq!(fd.filename_input, "сцена.ant");
    assert_eq!(fd.edit_cursor, 5);
}

#[test]
fn test_file_dialog_folder_enter_navigation() {
    let temp_dir = std::env::temp_dir().join("anterio_test_fd_nav");
    let sub_dir = temp_dir.join("sub_folder");
    let _ = std::fs::create_dir_all(&sub_dir);

    let mut fd = FileDialog::new(18.0);
    fd.active = true;
    fd.change_path(temp_dir.clone(), 18.0);

    // Находим созданную папку и имитируем её выбор
    let folder_idx = fd.file_list.iter().position(|e| e.is_dir && e.name == "sub_folder");
    assert!(folder_idx.is_some(), "Subfolder not found in FileDialog");
    fd.selected_index = folder_idx;
    fd.input_focused = false;

    let res = fd.enter_selected_item(18.0);
    assert!(res.is_none());
    assert_eq!(fd.current_path, sub_dir);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_i18n_placeholders_and_sun_info_formatting() {
    let en_pairs = all_translation_pairs(Language::En);

    for &lang in &Language::ALL {
        let sun_raw = tr(lang, "SUN_INFO");
        assert!(!sun_raw.contains(":.1f"), "Python format specifier left in SUN_INFO for {:?}", lang);

        let sun_formatted = sun_raw
            .replace("{time}", "202")
            .replace("{rot}", "45")
            .replace("{speed}", "2.5");
        assert!(
            !sun_formatted.contains('{') && !sun_formatted.contains('}'),
            "Unreplaced braces in SUN_INFO for {:?}: {}",
            lang,
            sun_formatted
        );
        assert!(sun_formatted.contains("2.5"));

        let cam_formatted = tr(lang, "CAM_SEL_MANY").replace("{count}", "3");
        assert!(!cam_formatted.contains('{') && !cam_formatted.contains('}'));

        let export_formatted = tr(lang, "NOTIF_EXPORT_OK").replace("{name}", "scene.glb");
        assert!(!export_formatted.contains('{') && !export_formatted.contains('}'));

        // Все плейсхолдеры каждого ключа должны строго совпадать с эталонным EN-ключом
        for &(k, en_val) in en_pairs {
            let expected_ph = extract_placeholders(en_val);
            let actual_val = tr(lang, k);
            let actual_ph = extract_placeholders(actual_val);
            assert_eq!(
                actual_ph, expected_ph,
                "Placeholder mismatch for key '{}' in {:?}: '{}' vs '{}'",
                k, lang, actual_val, en_val
            );
        }

        let lang_lbl = tr(lang, "LANGUAGE");
        assert!(
            lang_lbl.contains('🌐'),
            "LANGUAGE button label must contain globe symbol for {:?}: {}",
            lang,
            lang_lbl
        );
    }
}

#[test]
fn test_language_settings_json_persistence() {
    let tmp = std::env::temp_dir().join("anterio_test_language_settings.json");
    let _ = std::fs::remove_file(&tmp);
    let tmp_str = tmp.to_string_lossy().to_string();

    // При отсутствии файла должен возвращаться детектированный язык без ошибки
    let fallback = load_language_setting(&tmp_str);
    assert!(Language::ALL.contains(&fallback));

    for &lang in &[
        Language::Ja,
        Language::Ar,
        Language::ZhHant,
        Language::Hi,
        Language::Ru,
        Language::En,
    ] {
        save_language_setting(&tmp_str, lang).expect("Failed to save language_settings.json");
        let loaded = load_language_setting(&tmp_str);
        assert_eq!(loaded, lang);
        let parsed = LanguageSettings::load_from_file(&tmp_str);
        assert_eq!(parsed.language, lang);
    }

    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_multilingual_cosmic_text_shaping_rtl_indic_cjk_and_globe() {
    let mut lbl = TextLabel::new(24.0, glam::Vec4::ONE);

    // Проверка всех 20 языков (нативные подписи и кнопка 🌐)
    for &lang in &Language::ALL {
        lbl.set_text(lang.native_label());
        assert!(
            lbl.width > 12 && lbl.height > 10 && !lbl.glyphs.is_empty(),
            "Failed to shape native label for {:?}: '{}'",
            lang,
            lang.native_label()
        );

        let lang_btn_text = tr(lang, "LANGUAGE");
        lbl.set_text(lang_btn_text);
        assert!(
            lbl.width > 20 && lbl.height > 10 && !lbl.glyphs.is_empty(),
            "Failed to shape LANGUAGE text for {:?}: '{}'",
            lang,
            lang_btn_text
        );
    }

    // Специальная проверка сложных скриптов (арабский RTL, деванагари, бенгальский, тайский, CJK, вьетнамский)
    let complex_samples = [
        "العربية: وضع كاميرا السينما",
        "हिन्दी: खिलाड़ी प्रोफ़ाइल और रूप",
        "বাংলা: খেলোয়াড় প্রোফাইল ও রূপ",
        "ไทย: โปรไฟล์และรูปลักษณ์ผู้เล่น",
        "简体中文: 玩家资料与外观",
        "日本語: プレイヤープロフィール＆外見",
        "한국어: 플레이어 프로필 및 외형",
        "Tiếng Việt: HỒ SƠ & NGOẠI HÌNH",
    ];
    for sample in complex_samples {
        let (mw, mh) = measure_text(sample, 24.0);
        assert!(mw > 15.0 && mh > 10.0, "measure_text failed for '{}'", sample);

        lbl.set_text(sample);
        assert!(
            lbl.width > 15 && lbl.height > 10 && !lbl.glyphs.is_empty(),
            "TextLabel shaping failed for '{}'",
            sample
        );

        let (bw, bh, rgba) = rasterize_text_badge_rgba(
            sample,
            24.0,
            [20, 24, 32, 245],
            [60, 180, 255, 255],
            [250, 252, 255, 255],
        );
        assert!(bw > 20 && bh > 12);
        assert_eq!(rgba.len(), (bw * bh * 4) as usize);
        let has_bright_text_px = rgba
            .chunks_exact(4)
            .any(|px| px[0] > 200 && px[1] > 200 && px[2] > 200);
        assert!(
            has_bright_text_px,
            "Badge rasterization produced no bright text pixels for '{}'",
            sample
        );
    }
}

#[test]
fn test_player_settings_menu_unicode_input_and_password_mask() {
    let mut profile = PlayerProfile::default();
    let mut menu = PlayerSettingsMenu::new(1600.0, 900.0, 20.0, &profile);

    // Фокусируемся на никнейме и вводим смешанный ник: латиница + кириллица + китайский
    menu.focus = PlayerMenuFocus::Nickname;
    menu.nick_cursor = profile.nickname.chars().count();
    for ch in "_Юни玩家".chars() {
        let _ = menu.handle_char(ch, &mut profile);
    }
    assert!(profile.nickname.contains("Ю"));
    assert!(profile.nickname.contains("玩家"));

    // Backspace корректно удаляет последний UTF-8 иероглиф
    menu.handle_backspace(&mut profile);
    assert!(profile.nickname.ends_with('玩'));

    // Обычные символьные клавиши не должны поглощаться handle_key, чтобы передаваться в handle_char
    let (handled_char_key, _) = menu.handle_key(KeyCode::KeyA, false, &mut profile);
    assert!(!handled_char_key, "Character keys must return handled=false to allow text processing");

    // Tab переключает фокус на пароль, а пароль маскируется звёздочками при show_password == false
    let (handled, _) = menu.handle_key(KeyCode::Tab, false, &mut profile);
    assert!(handled);
    assert_eq!(menu.focus, PlayerMenuFocus::Password);

    for ch in "Pass123!".chars() {
        menu.handle_char(ch, &mut profile);
    }
    assert_eq!(profile.password, "Pass123!");
    assert_eq!(menu.masked_pass_cache, "********");

    // Проверка динамического ограничения ника до 4 строчек (больше 20 символов свободно влезает) + автовосстановление "Player"
    menu.focus = PlayerMenuFocus::Nickname;
    profile.nickname.clear();
    menu.nick_cursor = 0;
    for ch in "Player_One_Two_Three_Four_Five_Six_Seven_Eight_Nine_Ten_Overflow_Extra_Text".chars() {
        let _ = menu.handle_char(ch, &mut profile);
    }
    assert!(
        profile.nickname.chars().count() > 25,
        "4-line nameplate should allow nicknames longer than 20 chars, got len={}",
        profile.nickname.chars().count()
    );
    assert!(anterio::render::fits_in_nameplate(
        &profile.nickname,
        anterio::render::NAMEPLATE_BASE_FONT_SIZE,
        anterio::render::NAMEPLATE_MAX_LINES
    ));

    // Проверка постановки курсора мышкой в полях ввода FileDialog и PlayerSettingsMenu
    let mut fd = FileDialog::new(20.0);
    fd.active = true;
    fd.mode = "save".to_string();
    fd.filename_input = "my_scene_file.ant".to_string();
    fd.edit_cursor = fd.filename_input.chars().count();
    fd.input_focused = true;
    let (_, _, rw, rh) = fd.rect;
    let inp_x = fd.rect.0 + 185.0 + 10.0;
    let footer_y = fd.rect.1 + rh - 58.0;
    let _ = rw;
    // Клик в начале строки и в середине имени файла переставляет edit_cursor
    fd.handle_mouse_down(inp_x + 12.0, footer_y + 25.0, 20.0);
    assert!(fd.edit_cursor <= 2, "Mouse click near start should move cursor to start, got {}", fd.edit_cursor);
    fd.handle_mouse_down(inp_x + 65.0, footer_y + 25.0, 20.0);
    assert!(
        fd.edit_cursor >= 3 && fd.edit_cursor < fd.filename_input.chars().count(),
        "Mouse click in middle should position cursor inside text, got {}",
        fd.edit_cursor
    );

    // Клик по нику в PlayerSettingsMenu переставляет nick_cursor
    profile.nickname = "ABCDEFGHIJKLMN".to_string();
    menu.sync_from_profile(&profile);
    let _ = menu.handle_mouse_down(menu.nick_rect.0 + 12.0, menu.nick_rect.1 + 12.0, &mut profile);
    assert!(menu.nick_cursor <= 2);
    let _ = menu.handle_mouse_down(menu.nick_rect.0 + 75.0, menu.nick_rect.1 + 12.0, &mut profile);
    assert!(menu.nick_cursor >= 3 && menu.nick_cursor < profile.nickname.chars().count());

    profile.nickname.clear();
    menu.nick_cursor = 0;
    let (_, act) = menu.handle_key(KeyCode::Enter, false, &mut profile);
    assert_eq!(profile.nickname, "Player");
    assert_eq!(act, anterio::ui::PlayerMenuAction::NicknameChanged);
}

#[test]
fn test_text_caret_position_accuracy_and_click_roundtrip() {
    use anterio::render::{find_char_index_at_x_ex, measure_caret_x};
    use anterio::ui::{TextInputBox, WorldsMenu};

    let samples = [
        "new_file.ant",
        "Новый мир 1",
        "Test_Name_ЙЦУ",
        "AVTo",
        "f_j_W",
        "World ",
        "🌐 Мир",
    ];
    let font_sizes = [18.7f32, 23.52, 28.0 * 0.84, 24.0];

    for &fs in &font_sizes {
        for &s in &samples {
            let mut lbl = TextLabel::new(fs, glam::Vec4::ONE);
            lbl.set_text(s);
            let chars_len = s.chars().count();
            let end_caret = lbl.caret_offset_x(chars_len);

            // Правый край нарисованного битмапа каждого глифа (без правого пустого pad=2)
            // не должен выступать правее каретки в конце строки.
            let pad = if lbl.outline { 2.0 } else { 0.0 };
            for g in &lbl.glyphs {
                let glyph_bitmap_right = g.local_x + g.local_w - pad;
                assert!(
                    end_caret + 0.05 >= glyph_bitmap_right,
                    "Caret at end ({}) fell inside glyph bitmap right ({}) for '{}' at fs={}",
                    end_caret,
                    glyph_bitmap_right,
                    s,
                    fs
                );
            }

            // Позиция 0 должна быть не правее начала первого глифа
            if let Some(first_g) = lbl.glyphs.first() {
                let first_bitmap_left = first_g.local_x + pad;
                assert!(
                    lbl.caret_offset_x(0) <= first_bitmap_left + 1.0,
                    "Caret at 0 ({}) shifted right inside first glyph ({}) for '{}'",
                    lbl.caret_offset_x(0),
                    first_bitmap_left,
                    s
                );
            }

            // Независимая функция measure_caret_x должна точно совпадать с TextLabel::caret_offset_x
            for ci in 0..=chars_len {
                let c_lbl = lbl.caret_offset_x(ci);
                let c_fn = measure_caret_x(s, fs, true, ci);
                assert!(
                    (c_lbl - c_fn).abs() < 0.1,
                    "Mismatch between label caret ({}) and measure_caret_x ({}) at idx={} for '{}'",
                    c_lbl,
                    c_fn,
                    ci,
                    s
                );
                let hit_lbl = lbl.char_index_at_local_x(c_lbl);
                let hit_fn = find_char_index_at_x_ex(s, fs, true, c_fn);
                assert_eq!(hit_lbl, ci, "Roundtrip hit failed in TextLabel at idx={} for '{}'", ci, s);
                assert_eq!(hit_fn, ci, "Roundtrip hit failed in find_char_index_at_x_ex at idx={} for '{}'", ci, s);
            }
        }
    }

    // Проверка клика в WorldsMenu -> TextInputBox
    let mut wm = WorldsMenu::new(1280.0, 720.0, 28.0);
    wm.input_new_name.focused = true;
    wm.input_new_name.set_text("My_Cool_World");
    let (ix, iy, _, ih) = wm.input_new_name.rect;
    for target_idx in [0usize, 3, 8, 13] {
        let caret_local = measure_caret_x(
            &wm.input_new_name.text,
            anterio::render::quantize_atlas_font_size(28.0 * 0.84),
            true,
            target_idx,
        );
        wm.input_new_name.focused = true;
        wm.input_new_name.cursor = 0;
        assert!(wm.input_new_name.handle_mouse_down(ix + 8.0 + caret_local, iy + ih * 0.5));
        assert_eq!(
            wm.input_new_name.cursor, target_idx,
            "WorldsMenu TextInputBox click mismatch at idx={}",
            target_idx
        );
    }

    // Проверка FileDialog после update_rect(1280, 720) и вызове handle_mouse_down с font_size=28.0 (как в App)
    let mut fd = FileDialog::new(28.0);
    fd.update_rect(1280.0, 720.0);
    fd.active = true;
    fd.mode = "save".to_string();
    fd.input_focused = true;
    fd.filename_input = "project_test_world.ant".to_string();
    fd.filename_label.set_text(&fd.filename_input);
    let (_, _, _, rh) = fd.rect;
    let inp_x = fd.rect.0 + 195.0 + 10.0;
    let footer_y = fd.rect.1 + rh - 58.0;
    for target_idx in [0usize, 5, 12, 22] {
        fd.edit_cursor = 0;
        let caret_local = fd.filename_label.caret_offset_x(target_idx);
        fd.handle_mouse_down(inp_x + 10.0 + caret_local, footer_y + 25.0, 28.0);
        assert_eq!(
            fd.edit_cursor, target_idx,
            "FileDialog click with App font_size=28.0 mismatch at idx={}",
            target_idx
        );
    }

    // Проверка TextInputBox с прокруткой длинного текста
    let mut tb = TextInputBox::new("World", 28.0, false, 64);
    tb.rect = (100.0, 100.0, 140.0, 38.0);
    tb.set_text("Very_Long_World_Name_For_Scroll_Testing");
    tb.focused = true;
    let end_idx = tb.text.chars().count();
    let end_caret = measure_caret_x(
        &tb.text,
        anterio::render::quantize_atlas_font_size(28.0 * 0.84),
        true,
        end_idx,
    );
    let scroll_x = (end_caret - (tb.rect.2 - 18.0)).max(0.0);
    assert!(scroll_x > 10.0);
    let rendered_caret_x = tb.rect.0 + 8.0 + end_caret - scroll_x;
    assert!(tb.handle_mouse_down(rendered_caret_x, tb.rect.1 + 19.0));
    assert_eq!(tb.cursor, end_idx);
}

#[test]
fn test_file_dialog_column_reordering_and_independent_resizing() {
    let mut fd = FileDialog::new(18.0);
    fd.active = true;
    fd.update_rect(1000.0, 700.0);

    // 1. Проверяем начальный порядок колонок: Name(0), Date(1), Type(2), Size(3)
    assert_eq!(fd.col_order, [0, 1, 2, 3]);

    // 2. Имитируем drag-and-drop перетаскивание шапки колонки Size(3) на первое место (слот 0)
    let (rx, ry, _rw, _) = fd.rect;
    let sb_w = 195.0;
    let list_x = rx + sb_w;
    let header_y = ry + 44.0 + 10.0;

    // Находим координату X колонки Size (слот 3)
    let mut col_x = list_x;
    for slot in 0..3 {
        col_x += fd.col_widths[fd.col_order[slot]];
    }
    let size_mid_x = col_x + fd.col_widths[fd.col_order[3]] * 0.5;

    // Зажимаем ЛКМ на шапке Size
    fd.handle_mouse_down(size_mid_x, header_y, 18.0);
    assert_eq!(fd.dragging_col_header, Some(3));

    // Тянем мышь влево в начало первого слота (x = list_x + 10.0)
    fd.handle_mouse_motion(list_x + 10.0, header_y);
    assert!(fd.is_header_dragging);
    // Колонка Size переместилась в слот 0, а остальные сдвинулись вправо
    assert_eq!(fd.col_order[0], 3); // Size теперь первый
    assert_eq!(fd.col_order[1], 0); // Name теперь второй

    // Отпускаем мышь
    fd.handle_mouse_up();
    assert_eq!(fd.dragging_col_header, None);
    assert!(!fd.is_header_dragging);
    assert_eq!(fd.col_order, [3, 0, 1, 2]);

    // 3. Проверяем независимый ресайз колонок влево и вправо (без захвата места первой колонкой)
    // Уменьшаем колонку Name (сейчас в слоте 1):
    let name_col_id = 0;
    let orig_name_w = fd.col_widths[name_col_id];

    // Разделитель после слота 1:
    let div_1_x = list_x + fd.col_widths[fd.col_order[0]] + fd.col_widths[fd.col_order[1]];
    fd.handle_mouse_down(div_1_x, header_y, 18.0);
    assert_eq!(fd.resizing_col, Some(1));

    // Тянем разделитель влево на 50px (уменьшаем Name)
    fd.handle_mouse_motion(div_1_x - 50.0, header_y);
    assert!((fd.col_widths[name_col_id] - (orig_name_w - 50.0)).abs() < 1.0);
    fd.handle_mouse_up();

    // Проверяем, что колонка Name осталась уменьшенной и не раздулась обратно
    let reduced_name_w = fd.col_widths[name_col_id];
    assert!((reduced_name_w - (orig_name_w - 50.0)).abs() < 1.0);

    // 4. Проверяем ресайз разделителя после последней колонки (слот 3):
    let last_col_id = fd.col_order[3];
    let orig_last_w = fd.col_widths[last_col_id];
    let mut total_w = list_x;
    for slot in 0..4 {
        total_w += fd.col_widths[fd.col_order[slot]];
    }
    fd.handle_mouse_down(total_w, header_y, 18.0);
    assert_eq!(fd.resizing_col, Some(3));
    // Расширяем последнюю колонку вправо на 40px
    fd.handle_mouse_motion(total_w + 40.0, header_y);
    assert!((fd.col_widths[last_col_id] - (orig_last_w + 40.0)).abs() < 1.0);
    fd.handle_mouse_up();
    assert!((fd.col_widths[last_col_id] - (orig_last_w + 40.0)).abs() < 1.0);
}

#[test]
fn test_file_dialog_window_resize_preserves_column_proportions_fullscreen_and_windowed() {
    let mut fd = FileDialog::new(18.0);
    fd.active = true;

    // Стартуем в оконном режиме (800x600)
    fd.update_rect(800.0, 600.0);
    fd.user_has_resized_cols = true; // Пользователь настроил свои ширины
    fd.col_widths = [220.0, 140.0, 80.0, 100.0]; // Total = 540.0
    let initial_ratios = [
        fd.col_widths[0] / 540.0,
        fd.col_widths[1] / 540.0,
        fd.col_widths[2] / 540.0,
        fd.col_widths[3] / 540.0,
    ];

    // Разворачиваем в полноэкранный режим (1920x1080)
    fd.update_rect(1920.0, 1080.0);
    let fullscreen_total: f32 = fd.col_widths.iter().sum();
    // Ширина таблицы выросла, колонки пропорционально масштабировались
    assert!(fullscreen_total > 540.0);
    for i in 0..4 {
        let current_ratio = fd.col_widths[i] / fullscreen_total;
        assert!(
            (current_ratio - initial_ratios[i]).abs() < 0.05,
            "Fullscreen column {} ratio mismatch: {} vs {}",
            i, current_ratio, initial_ratios[i]
        );
    }

    // Сворачиваем обратно в компактный оконный режим (800x600)
    fd.update_rect(800.0, 600.0);
    let restored_total: f32 = fd.col_widths.iter().sum();
    // Колонки корректно уменьшились и не улетели за пределы видимой области таблицы!
    assert!(
        restored_total <= fd.rect.2 - 195.0 + 35.0,
        "Columns must not blow past windowed width on restore, got total={} vs max={}",
        restored_total, fd.rect.2 - 195.0
    );
    // Первая колонка Name не осталась гигантской (пропорции сохранены)
    for i in 0..4 {
        let current_ratio = fd.col_widths[i] / restored_total;
        assert!(
            (current_ratio - initial_ratios[i]).abs() < 0.05,
            "Restored column {} ratio mismatch: {} vs {}",
            i, current_ratio, initial_ratios[i]
        );
    }
}

#[test]
fn test_file_dialog_text_truncation_accurate_across_screen_sizes() {
    let mut fd = FileDialog::new(18.0);
    fd.active = true;

    // Создаём файл с длинным именем
    let long_name = "very_long_project_scene_archive_model_2026_test_final_v4.ant";
    let temp_dir = std::env::temp_dir().join("anterio_test_truncation_dir");
    let _ = std::fs::create_dir_all(&temp_dir);
    let test_file = temp_dir.join(long_name);
    let _ = std::fs::write(&test_file, b"test");

    fd.change_path(temp_dir.clone(), 18.0);
    let item_idx = fd.file_list.iter().position(|e| e.name == long_name);
    assert!(item_idx.is_some(), "Long file entry not loaded");
    let idx = item_idx.unwrap();

    // 1. Тестируем в компактном окне (640x480)
    fd.update_rect(640.0, 480.0);
    let small_font_size = anterio::render::quantize_atlas_font_size(fd.font_size * 0.78);
    let disp_name_small = fd.item_labels[idx].0.text.clone();
    assert!(
        disp_name_small.ends_with("..."),
        "Long filename should be truncated in small window, got: {}",
        disp_name_small
    );
    let (meas_w_small, _) = measure_text(&disp_name_small, small_font_size);
    let max_avail_small = (fd.col_widths[0] - 34.0).max(10.0);
    assert!(
        meas_w_small <= max_avail_small + 1.5,
        "Truncated text width {} must fit in column max width {}",
        meas_w_small, max_avail_small
    );

    // 2. Тестируем в огромном разрешении (2560x1440)
    fd.update_rect(2560.0, 1440.0);
    let large_font_size = anterio::render::quantize_atlas_font_size(fd.font_size * 0.78);
    let disp_name_large = fd.item_labels[idx].0.text.clone();
    let (meas_w_large, _) = measure_text(&disp_name_large, large_font_size);
    let max_avail_large = (fd.col_widths[0] - 34.0).max(10.0);
    assert!(
        meas_w_large <= max_avail_large + 1.5,
        "Truncated text width {} must fit in large column max width {}",
        meas_w_large, max_avail_large
    );

    // В большом окне влезает существенно больше символов, чем в маленьком
    assert!(
        disp_name_large.chars().count() >= disp_name_small.chars().count(),
        "Large window must display at least as many characters: '{}' vs '{}'",
        disp_name_large, disp_name_small
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_worlds_menu_selection_double_click_and_enter_launch() {
    let tmp_dir = std::env::temp_dir().join("anterio_test_worlds_menu_actions");
    let _ = std::fs::create_dir_all(&tmp_dir);
    let world1 = tmp_dir.join("alpha.ant");
    let world2 = tmp_dir.join("beta.ant");
    let _ = std::fs::write(&world1, b"world1");
    let _ = std::fs::write(&world2, b"world2");

    let mut menu = anterio::ui::WorldsMenu::new(1200.0, 800.0, 22.0);
    menu.store.worlds.clear();
    menu.store.touch(&world1.to_string_lossy());
    menu.store.touch(&world2.to_string_lossy());
    menu.rebuild_card_labels();
    menu.update_layout(1200.0, 800.0);

    // 1. По умолчанию при открытии выбран первый мир
    menu.selected_index = Some(0);
    assert_eq!(menu.store.worlds.len(), 2);

    // Нажатие клавиши Enter при выбранном мире немедленно возвращает PlayWorld для этого мира
    let action_enter = menu.handle_key(KeyCode::Enter, false);
    match action_enter {
        anterio::ui::WorldsMenuAction::PlayWorld { path } => {
            assert!(path.contains("beta.ant") || path.contains("alpha.ant"));
        }
        other => panic!("Expected PlayWorld on Enter, got {:?}", other),
    }

    // Проверка наличия стандартных папок (включая Домашнюю папку, Изображения, Видео, Музыку) в боковой панели проводника
    // и отсутствия устаревшего термина "проход" вместо "портал" в RU и UK.
    let fd = FileDialog::new(18.0);
    for key in [
        "FD_HOME",
        "FD_DESKTOP",
        "FD_DOCS",
        "FD_DOWN",
        "FD_PICTURES",
        "FD_VIDEOS",
        "FD_MUSIC",
    ] {
        assert!(
            fd.sidebar_items.iter().any(|(k, _, _)| k == key),
            "Sidebar must include standard folder key {}",
            key
        );
        assert_ne!(tr(Language::En, key), key);
        assert_ne!(tr(Language::Ru, key), key);
    }
    assert_eq!(tr(Language::Ru, "PORTAL"), "ПОРТАЛ");
    assert_eq!(tr(Language::Uk, "PORTAL"), "ПОРТАЛ");
    for (k, v) in all_translation_pairs(Language::Ru) {
        assert!(
            !v.to_lowercase().contains("проход"),
            "RU translation for {} still contains 'проход': {}",
            k,
            v
        );
    }
    for (k, v) in all_translation_pairs(Language::Uk) {
        assert!(
            !v.to_lowercase().contains("прохід") && !v.to_lowercase().contains("проход"),
            "UK translation for {} still contains 'прохід/проход': {}",
            k,
            v
        );
    }

    // 2. Навигация стрелками вниз/вверх переключает выбранный мир
    let act_down = menu.handle_key(KeyCode::ArrowDown, false);
    assert!(matches!(act_down, anterio::ui::WorldsMenuAction::None));
    assert_eq!(menu.selected_index, Some(1));

    let action_enter_second = menu.handle_key(KeyCode::NumpadEnter, false);
    match action_enter_second {
        anterio::ui::WorldsMenuAction::PlayWorld { path } => {
            assert_eq!(path, menu.store.worlds[1].path);
        }
        other => panic!("Expected PlayWorld on NumpadEnter, got {:?}", other),
    }

    // 3. Тестируем одинарный и двойной клик мышью по карточке мира
    let (lx, ly, lw, _) = menu.list_rect;
    let card_click_x = lx + lw * 0.3; // Клик в теле карточки (вне кнопок справа)
    let card_click_y = ly + 20.0;

    // Первый одиночный клик — выделяет карточку мира 0
    let act_click1 = menu.handle_mouse_down(card_click_x, card_click_y);
    assert!(matches!(act_click1, anterio::ui::WorldsMenuAction::None));
    assert_eq!(menu.selected_index, Some(0));

    // Второй быстрый клик в ту же точку (< 400 мс) — Double Click -> PlayWorld!
    let act_click2 = menu.handle_mouse_down(card_click_x, card_click_y);
    match act_click2 {
        anterio::ui::WorldsMenuAction::PlayWorld { path } => {
            assert_eq!(path, menu.store.worlds[0].path);
        }
        other => panic!("Expected PlayWorld on double click, got {:?}", other),
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn test_file_dialog_linux_xdg_mounts_and_tilde_support() {
    use anterio::ui::{
        decode_proc_mounts_escape, expand_tilde_path, parse_linux_mounts_str,
        parse_xdg_user_dirs_str,
    };
    use std::path::Path;

    let home = Path::new("/home/alex");

    // 1. Парсинг локализованных Linux XDG папок из user-dirs.dirs
    let xdg_sample = r#"
# Generated by xdg-user-dirs-update
XDG_DESKTOP_DIR="$HOME/Рабочий стол"
XDG_DOWNLOAD_DIR="$HOME/Загрузки"
XDG_DOCUMENTS_DIR="$HOME/Документы"
XDG_MUSIC_DIR="$HOME/"
XDG_PICTURES_DIR="${HOME}/Изображения"
XDG_VIDEOS_DIR="/mnt/media/My\ Videos"
"#;
    let map = parse_xdg_user_dirs_str(xdg_sample, home);
    assert_eq!(map.get("XDG_DESKTOP_DIR").unwrap(), &home.join("Рабочий стол"));
    assert_eq!(map.get("XDG_DOWNLOAD_DIR").unwrap(), &home.join("Загрузки"));
    assert_eq!(map.get("XDG_DOCUMENTS_DIR").unwrap(), &home.join("Документы"));
    assert_eq!(map.get("XDG_PICTURES_DIR").unwrap(), &home.join("Изображения"));
    assert_eq!(
        map.get("XDG_VIDEOS_DIR").unwrap(),
        Path::new("/mnt/media/My Videos")
    );
    // Отключённая папка ("$HOME/") не должна заменять Домашнюю папку
    assert!(!map.contains_key("XDG_MUSIC_DIR"));

    // 2. Декодирование escape-последовательностей /proc/mounts
    assert_eq!(
        decode_proc_mounts_escape(r"/media/alex/My\040USB\040Drive"),
        "/media/alex/My USB Drive"
    );

    // 3. Парсинг /proc/mounts: системные/snap игнорируются, флешки/диски/WSL добавляются
    let proc_mounts_sample = r#"
sysfs /sys sysfs rw,nosuid,nodev,noexec,relatime 0 0
proc /proc proc rw,nosuid,nodev,noexec,relatime 0 0
tmpfs /run tmpfs rw,nosuid,nodev,noexec,relatime 0 0
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
/dev/nvme0n1p1 /boot/efi vfat rw,relatime 0 0
/dev/loop0 /snap/core22/1380 squashfs ro,nodev,relatime 0 0
/dev/sdb1 /media/alex/USB\040Flash exfat rw,nosuid,nodev 0 0
/dev/sdc1 /run/media/alex/GamesSSD btrfs rw,relatime 0 0
C:\134 /mnt/c drvfs rw,noatime 0 0
//nas/share /mnt/nas cifs rw,relatime 0 0
"#;
    let vols = parse_linux_mounts_str(proc_mounts_sample, Some(home));
    assert_eq!(vols.len(), 4);
    assert_eq!(vols[0].0, "USB Flash");
    assert_eq!(vols[0].1, Path::new("/media/alex/USB Flash"));
    assert_eq!(vols[1].0, "GamesSSD");
    assert_eq!(vols[1].1, Path::new("/run/media/alex/GamesSSD"));
    assert_eq!(vols[2].0, "mnt: c");
    assert_eq!(vols[2].1, Path::new("/mnt/c"));
    assert_eq!(vols[3].0, "mnt: nas");
    assert_eq!(vols[3].1, Path::new("/mnt/nas"));

    // 4. Раскрытие тильды '~' для адресной строки и проверка прокрутки сайдбара при множестве дисков
    let expanded = expand_tilde_path("~");
    assert_ne!(expanded.to_string_lossy(), "~");

    let mut fd = FileDialog::new(20.0);
    fd.active = true;
    fd.update_rect(1280.0, 720.0);
    for i in 0..20 {
        fd.sidebar_items
            .push((format!("Drive_{}", i), std::path::PathBuf::from(format!("/mnt/d{}", i)), false));
    }
    let (rx, ry, _, _) = fd.rect;
    let (_, sb_item_h, sb_bottom, preview_y, preview_h) = fd.sidebar_layout();
    assert!(preview_h > 0.0);
    assert!(
        sb_bottom <= preview_y - 20.0,
        "Sidebar bottom {} must stay well above preview area {}",
        sb_bottom,
        preview_y
    );

    fd.handle_mouse_wheel_ex(0.0, -3.0, false, (rx + 50.0, ry + 100.0));
    assert!(fd.sidebar_scroll_offset > 0, "Sidebar must scroll when overflowed");

    // Прокручиваем до самого конца и проверяем, что последний диск виден и не скрыт под окном предпросмотра
    fd.handle_mouse_wheel_ex(0.0, -50.0, false, (rx + 50.0, ry + 100.0));
    let vis_cnt = fd.sidebar_visible_count();
    let total_items = fd.sidebar_items.len();
    assert_eq!(
        fd.sidebar_scroll_offset + vis_cnt,
        total_items,
        "Scrolling to bottom must reveal the very last item"
    );
    let last_sy = ry + 48.0 + (vis_cnt.saturating_sub(1)) as f32 * sb_item_h;
    assert!(
        last_sy + sb_item_h <= sb_bottom + 0.5,
        "Last sidebar item bottom ({}) must not overlap preview boundary ({})",
        last_sy + sb_item_h,
        sb_bottom
    );

    // Колёсико и клик над самой областью предпросмотра не должны прокручивать или кликать сайдбар
    let saved_scroll = fd.sidebar_scroll_offset;
    fd.handle_mouse_wheel_ex(0.0, 5.0, false, (rx + 50.0, preview_y + 20.0));
    assert_eq!(fd.sidebar_scroll_offset, saved_scroll);
    fd.clicked_ui = false;
    fd.handle_mouse_down(rx + 50.0, preview_y + 20.0, 20.0);
    assert!(!fd.clicked_ui);

    // При сжатии окна до малого размера скролл корректно адаптируется
    fd.update_rect(900.0, 520.0);
    let vis_small = fd.sidebar_visible_count();
    assert!(fd.sidebar_scroll_offset + vis_small <= total_items);

    fd.update_rect(1280.0, 720.0);
    let (rx2, ry2, _, _) = fd.rect;
    fd.handle_mouse_wheel_ex(0.0, 50.0, false, (rx2 + 50.0, ry2 + 100.0));
    assert_eq!(fd.sidebar_scroll_offset, 0);

    // Проверка устойчивости к сворачиванию окна (размер 0x0 или малый размер)
    fd.update_rect(0.0, 0.0);
    assert!(fd.rect.2 >= 200.0);
    assert!(fd.rect.3 >= 180.0);
}

#[test]
fn test_embedded_default_citadel_world_seeding_and_user_freedom() {
    use anterio::camera::CameraManager;
    use anterio::io::ProjectFile;
    use anterio::render::TextureManager;
    use anterio::scene::Scene;
    use anterio::ui::{
        embedded_default_world_bytes, embedded_default_world_name,
        seed_default_world_from_bytes, seed_default_worlds, RecentWorldsStore,
    };

    assert_eq!(embedded_default_world_name(), "Citadel.ant");
    let embedded_bytes = embedded_default_world_bytes();
    assert!(
        !embedded_bytes.is_empty(),
        "Citadel.ant from repository root must be embedded into the binary"
    );

    let root = std::env::temp_dir().join(format!(
        "anterio_test_seed_citadel_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let worlds_dir = root.join("worlds");
    let settings_file = root.join("settings").join("recent_worlds.json");
    let settings_str = settings_file.to_string_lossy().to_string();

    // 1. Первый запуск: мир разворачивается на диск, загружается с preview.jpg и попадает в recent_worlds.json
    assert!(seed_default_worlds(&settings_str, &worlds_dir));
    let seeded_path = worlds_dir.join("Citadel.ant");
    assert!(seeded_path.is_file());
    assert_eq!(std::fs::read(&seeded_path).unwrap(), embedded_bytes);

    let preview = ProjectFile::extract_preview_jpg(&seeded_path.to_string_lossy());
    assert!(
        preview.as_ref().map_or(false, |b| !b.is_empty()),
        "Embedded Citadel.ant must include preview.jpg"
    );

    let mut scene = Scene::new();
    let mut tm = TextureManager::new();
    let mut cine = CameraManager::new();
    let loaded = ProjectFile::load_project(
        &seeded_path.to_string_lossy(),
        &mut scene,
        &mut tm,
        &mut cine,
    )
    .expect("Embedded Citadel.ant must load cleanly");
    assert!(!loaded.entities.is_empty());

    let store1 = RecentWorldsStore::load_from_file(&settings_str);
    assert_eq!(store1.worlds.len(), 1);
    assert_eq!(store1.seeded_default_worlds, vec!["Citadel.ant".to_string()]);

    // 2. Повторный запуск ничего не перезаписывает
    assert!(!seed_default_worlds(&settings_str, &worlds_dir));

    // 3. Пользователь переименовал мир -> при следующем запуске Citadel.ant не появляется повторно
    let renamed_path = ProjectFile::rename_project_file(&store1.worlds[0].path, "MyCitadel")
        .expect("Rename must succeed");
    let mut store_ren = RecentWorldsStore::load_from_file(&settings_str);
    store_ren.rename(&store1.worlds[0].path, &renamed_path);
    store_ren.save_to_file(&settings_str).unwrap();

    assert!(!seed_default_worlds(&settings_str, &worlds_dir));
    assert!(!seeded_path.exists());
    assert!(std::path::Path::new(&renamed_path).is_file());

    // 4. Пользователь удалил файл и скрыл запись -> при следующем запуске не восстанавливается
    std::fs::remove_file(&renamed_path).unwrap();
    let mut store_del = RecentWorldsStore::load_from_file(&settings_str);
    store_del.remove(&renamed_path);
    store_del.save_to_file(&settings_str).unwrap();

    assert!(!seed_default_worlds(&settings_str, &worlds_dir));
    assert!(!seeded_path.exists());
    assert!(RecentWorldsStore::load_from_file(&settings_str).worlds.is_empty());

    // 5. Если файл Citadel.ant уже существовал на диске до первого seeding, пользовательский файл не затирается
    let root2 = root.join("existing_case");
    let worlds2 = root2.join("worlds");
    let settings2 = root2.join("settings").join("recent_worlds.json");
    let settings2_str = settings2.to_string_lossy().to_string();
    std::fs::create_dir_all(&worlds2).unwrap();
    let custom_file = worlds2.join("Citadel.ant");
    std::fs::write(&custom_file, b"user_custom_world_bytes").unwrap();

    assert!(seed_default_world_from_bytes(
        &settings2_str,
        &worlds2,
        "Citadel.ant",
        embedded_bytes
    ));
    assert_eq!(
        std::fs::read(&custom_file).unwrap(),
        b"user_custom_world_bytes"
    );
    assert_eq!(
        RecentWorldsStore::load_from_file(&settings2_str).worlds.len(),
        1
    );
    assert!(!seed_default_world_from_bytes(
        &settings2_str,
        &worlds2,
        "Citadel.ant",
        embedded_bytes
    ));

    let _ = std::fs::remove_dir_all(&root);
}