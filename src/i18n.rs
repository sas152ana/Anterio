use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

#[path = "i18n_lang_en_ru.rs"]
mod lang_en_ru;
#[path = "i18n_lang_zh.rs"]
mod lang_zh;
#[path = "i18n_lang_es_pt.rs"]
mod lang_es_pt;
#[path = "i18n_lang_fr_de.rs"]
mod lang_fr_de;
#[path = "i18n_lang_ar_hi.rs"]
mod lang_ar_hi;
#[path = "i18n_lang_ja_ko.rs"]
mod lang_ja_ko;
#[path = "i18n_lang_it_tr.rs"]
mod lang_it_tr;
#[path = "i18n_lang_pl_uk.rs"]
mod lang_pl_uk;
#[path = "i18n_lang_vi_id.rs"]
mod lang_vi_id;
#[path = "i18n_lang_th_bn.rs"]
mod lang_th_bn;

pub const LANGUAGE_SETTINGS_PATH: &str = "settings/language_settings.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Language {
    En,
    Ru,
    ZhHans,
    ZhHant,
    Es,
    Pt,
    Fr,
    De,
    Ar,
    Hi,
    Ja,
    Ko,
    It,
    Tr,
    Pl,
    Uk,
    Vi,
    Id,
    Th,
    Bn,
}

impl Language {
    pub const ALL: [Language; 20] = [
        Language::En,
        Language::Ru,
        Language::ZhHans,
        Language::ZhHant,
        Language::Es,
        Language::Pt,
        Language::Fr,
        Language::De,
        Language::Ar,
        Language::Hi,
        Language::Ja,
        Language::Ko,
        Language::It,
        Language::Tr,
        Language::Pl,
        Language::Uk,
        Language::Vi,
        Language::Id,
        Language::Th,
        Language::Bn,
    ];

    pub const fn index(self) -> usize {
        match self {
            Language::En => 0,
            Language::Ru => 1,
            Language::ZhHans => 2,
            Language::ZhHant => 3,
            Language::Es => 4,
            Language::Pt => 5,
            Language::Fr => 6,
            Language::De => 7,
            Language::Ar => 8,
            Language::Hi => 9,
            Language::Ja => 10,
            Language::Ko => 11,
            Language::It => 12,
            Language::Tr => 13,
            Language::Pl => 14,
            Language::Uk => 15,
            Language::Vi => 16,
            Language::Id => 17,
            Language::Th => 18,
            Language::Bn => 19,
        }
    }

    pub const fn native_label(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Ru => "Русский",
            Language::ZhHans => "简体中文 (Chinese)",
            Language::ZhHant => "繁體中文 (Chinese)",
            Language::Es => "Español",
            Language::Pt => "Português",
            Language::Fr => "Français",
            Language::De => "Deutsch",
            Language::Ar => "العربية (Arabic)",
            Language::Hi => "हिन्दी (Hindi)",
            Language::Ja => "日本語 (Japanese)",
            Language::Ko => "한국어 (Korean)",
            Language::It => "Italiano",
            Language::Tr => "Türkçe",
            Language::Pl => "Polski",
            Language::Uk => "Українська",
            Language::Vi => "Tiếng Việt",
            Language::Id => "Bahasa Indonesia",
            Language::Th => "ไทย (Thai)",
            Language::Bn => "বাংলা (Bengali)",
        }
    }

    pub fn from_locale_str(raw: &str) -> Option<Language> {
        let cleaned = raw
            .split('.')
            .next()
            .unwrap_or("")
            .split('@')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-");
        if cleaned.is_empty() || cleaned == "c" || cleaned == "posix" {
            return None;
        }
        let parts: Vec<&str> = cleaned.split('-').filter(|s| !s.is_empty()).collect();
        let base = *parts.first()?;
        match base {
            "zh" => {
                let is_trad = parts.iter().any(|&p| {
                    matches!(p, "hant" | "tw" | "hk" | "mo")
                });
                Some(if is_trad {
                    Language::ZhHant
                } else {
                    Language::ZhHans
                })
            }
            "ru" | "be" | "kk" | "ky" | "tg" | "uz" | "ab" | "os" => Some(Language::Ru),
            "uk" => Some(Language::Uk),
            "en" => Some(Language::En),
            "es" => Some(Language::Es),
            "pt" => Some(Language::Pt),
            "fr" => Some(Language::Fr),
            "de" => Some(Language::De),
            "ar" => Some(Language::Ar),
            "hi" => Some(Language::Hi),
            "ja" => Some(Language::Ja),
            "ko" => Some(Language::Ko),
            "it" => Some(Language::It),
            "tr" => Some(Language::Tr),
            "pl" => Some(Language::Pl),
            "vi" => Some(Language::Vi),
            "id" | "in" => Some(Language::Id),
            "th" => Some(Language::Th),
            "bn" => Some(Language::Bn),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageSettings {
    pub language: Language,
}

impl Default for LanguageSettings {
    fn default() -> Self {
        Self {
            language: detect_system_language(),
        }
    }
}

impl LanguageSettings {
    pub fn load_from_file(path: &str) -> Self {
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Ok(cfg) = serde_json::from_str::<Self>(&content) {
                return cfg;
            }
        }
        if let Some(file_name) = std::path::Path::new(path).file_name() {
            if std::path::Path::new(path) != std::path::Path::new(file_name) {
                if let Ok(content) = std::fs::read_to_string(file_name) {
                    if let Ok(cfg) = serde_json::from_str::<Self>(&content) {
                        return cfg;
                    }
                }
            }
        }
        Self::default()
    }

    pub fn save_to_file(&self, path: &str) -> Result<(), String> {
        if let Some(parent) = std::path::Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }
}

pub fn load_language_setting(path: &str) -> Language {
    LanguageSettings::load_from_file(path).language
}

pub fn save_language_setting(path: &str, lang: Language) -> Result<(), String> {
    LanguageSettings { language: lang }.save_to_file(path)
}

pub fn all_translation_pairs(lang: Language) -> &'static [(&'static str, &'static str)] {
    match lang {
        Language::En => lang_en_ru::EN_PAIRS,
        Language::Ru => lang_en_ru::RU_PAIRS,
        Language::ZhHans => lang_zh::ZH_HANS_PAIRS,
        Language::ZhHant => lang_zh::ZH_HANT_PAIRS,
        Language::Es => lang_es_pt::ES_PAIRS,
        Language::Pt => lang_es_pt::PT_PAIRS,
        Language::Fr => lang_fr_de::FR_PAIRS,
        Language::De => lang_fr_de::DE_PAIRS,
        Language::Ar => lang_ar_hi::AR_PAIRS,
        Language::Hi => lang_ar_hi::HI_PAIRS,
        Language::Ja => lang_ja_ko::JA_PAIRS,
        Language::Ko => lang_ja_ko::KO_PAIRS,
        Language::It => lang_it_tr::IT_PAIRS,
        Language::Tr => lang_it_tr::TR_PAIRS,
        Language::Pl => lang_pl_uk::PL_PAIRS,
        Language::Uk => lang_pl_uk::UK_PAIRS,
        Language::Vi => lang_vi_id::VI_PAIRS,
        Language::Id => lang_vi_id::ID_PAIRS,
        Language::Th => lang_th_bn::TH_PAIRS,
        Language::Bn => lang_th_bn::BN_PAIRS,
    }
}

static TRANSLATION_MAPS: [OnceLock<HashMap<&'static str, &'static str>>; 20] = [
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
    OnceLock::new(),
];

#[inline]
fn get_lang_map(lang: Language) -> &'static HashMap<&'static str, &'static str> {
    TRANSLATION_MAPS[lang.index()].get_or_init(|| {
        let pairs = all_translation_pairs(lang);
        let mut m = HashMap::with_capacity(pairs.len());
        for &(k, v) in pairs {
            m.insert(k, v);
        }
        m
    })
}

#[cfg(target_os = "windows")]
fn detect_windows_ui_language() -> Option<Language> {
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let primary = lang_id & 0x03FF;
    let sub = lang_id >> 10;
    match primary {
        0x09 => Some(Language::En),
        0x19 => Some(Language::Ru),
        0x22 => Some(Language::Uk),
        0x04 => Some(if matches!(sub, 0x01 | 0x03 | 0x04) {
            Language::ZhHant
        } else {
            Language::ZhHans
        }),
        0x0A => Some(Language::Es),
        0x16 => Some(Language::Pt),
        0x0C => Some(Language::Fr),
        0x07 => Some(Language::De),
        0x01 => Some(Language::Ar),
        0x39 => Some(Language::Hi),
        0x11 => Some(Language::Ja),
        0x12 => Some(Language::Ko),
        0x10 => Some(Language::It),
        0x1F => Some(Language::Tr),
        0x15 => Some(Language::Pl),
        0x2A => Some(Language::Vi),
        0x21 => Some(Language::Id),
        0x1E => Some(Language::Th),
        0x45 => Some(Language::Bn),
        _ => None,
    }
}

pub fn detect_system_language() -> Language {
    for var in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            for part in val.split(':') {
                if let Some(lang) = Language::from_locale_str(part) {
                    return lang;
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(lang) = detect_windows_ui_language() {
        return lang;
    }
    Language::En
}

pub fn tr<'a>(lang: Language, key: &'a str) -> &'a str {
    if let Some(&val) = get_lang_map(lang).get(key) {
        return val;
    }
    if lang != Language::En {
        if let Some(&val) = get_lang_map(Language::En).get(key) {
            return val;
        }
    }
    key
}
