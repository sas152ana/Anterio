use cosmic_text::{
    Attrs, Buffer, CacheKey, Metrics, Shaping, SwashCache, SwashContent, Wrap, FontSystem,
};
use glam::{Mat4, Vec4};
use parking_lot::Mutex;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use super::SpriteRenderer;

#[inline]
pub fn quantize_atlas_font_size(font_size: f32) -> f32 {
    let clamped = font_size.clamp(8.0, 256.0);
    if clamped <= 32.0 {
        clamped.round()
    } else {
        (clamped * 0.5).round() * 2.0
    }
}

struct TextEngine {
    font_system: FontSystem,
    swash_cache: SwashCache,
}

static TEXT_ENGINE: OnceLock<Mutex<TextEngine>> = OnceLock::new();
static GLOBAL_ATLAS: OnceLock<Mutex<GlyphAtlas>> = OnceLock::new();
static TEXT_ATLAS_EPOCH: AtomicU64 = AtomicU64::new(1);

fn try_load_font_file_into_db(path: &str, font_system: &mut FontSystem) {
    if let Ok(bytes) = std::fs::read(path) {
        font_system.db_mut().load_font_data(bytes);
    }
}

fn find_font_recursive(
    dir: &std::path::Path,
    keywords: &[&str],
    depth: usize,
) -> Option<std::path::PathBuf> {
    if depth > 4 {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_font_recursive(&path, keywords, depth + 1) {
                return Some(found);
            }
        } else if path.is_file() {
            let ext_ok = path
                .extension()
                .and_then(|e| e.to_str())
                .map_or(false, |e| {
                    matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")
                });
            if ext_ok {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if keywords.is_empty() || keywords.iter().any(|k| name.contains(k)) {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn ensure_fallback_fonts(font_system: &mut FontSystem) {
    if !font_system.db().is_empty() {
        return;
    }
    let fallback_paths = [
        "C:\\Windows\\Fonts\\arial.ttf",
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\tahoma.ttf",
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\nirmala.ttf",
        "C:\\Windows\\Fonts\\seguiemj.ttf",
        "C:\\Windows\\Fonts\\seguisym.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansDevanagari-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoEmoji-Regular.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
    ];
    for p in fallback_paths {
        try_load_font_file_into_db(p, font_system);
    }
    if font_system.db().is_empty() {
        if let Some(found) = find_font_recursive(std::path::Path::new("/usr/share/fonts"), &[], 0) {
            try_load_font_file_into_db(&found.to_string_lossy(), font_system);
        }
    }
}

fn get_text_engine() -> &'static Mutex<TextEngine> {
    TEXT_ENGINE.get_or_init(|| {
        let mut font_system = FontSystem::new();
        ensure_fallback_fonts(&mut font_system);
        Mutex::new(TextEngine {
            font_system,
            swash_cache: SwashCache::new(),
        })
    })
}

#[inline]
pub fn is_ignorable_format_char(ch: char) -> bool {
    matches!(ch, '\u{200B}'..='\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}')
}

#[inline]
fn globe_metrics(font_size: f32) -> (usize, i32, f32) {
    let sz = font_size.round().clamp(10.0, 256.0) as usize;
    let ymin = -((sz as f32 * 0.14).round() as i32);
    let adv = sz as f32 + (font_size * 0.12).max(1.5);
    (sz, ymin, adv)
}

fn rasterize_globe_glyph(font_size: f32) -> (usize, usize, i32, i32, f32, Vec<u8>) {
    let (sz, ymin, adv) = globe_metrics(font_size);
    let mut bitmap = vec![0u8; sz * sz];
    let cx = (sz as f32 - 1.0) * 0.5;
    let cy = (sz as f32 - 1.0) * 0.5;
    let r = (sz as f32 * 0.42).max(3.5);
    let hw = (sz as f32 * 0.045).clamp(0.65, 2.2);

    for py in 0..sz {
        let dy = py as f32 - cy;
        let max_x = (r * r - dy * dy).max(0.0).sqrt();
        for px in 0..sz {
            let dx = px as f32 - cx;
            let dist_c = (dx * dx + dy * dy).sqrt();
            if dist_c > r + hw + 1.2 {
                continue;
            }
            let d_ring = (dist_c - r).abs();
            let mut d_min = d_ring;
            if dist_c <= r + 0.5 {
                let d_eq = dy.abs();
                let d_par = (dy.abs() - r * 0.48).abs();
                let d_v = dx.abs();
                let slope_corr = if max_x > 0.5 {
                    (1.0 + (0.52 * dy / max_x).powi(2)).sqrt()
                } else {
                    1.0
                };
                let d_ell = ((dx.abs() - 0.52 * max_x) / slope_corr).abs();
                let d_inner = d_eq.min(d_par).min(d_v).min(d_ell);
                let clip_mask = (dist_c - r).max(0.0);
                d_min = d_min.min(d_inner.max(clip_mask));
            }
            let cov = (1.0 - (d_min - hw + 0.5)).clamp(0.0, 1.0);
            if cov > 0.0 {
                bitmap[py * sz + px] = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    (sz, sz, 0, ymin, adv, bitmap)
}

enum TextSeg<'a> {
    Text(&'a str),
    Globe,
}

fn split_globe_segments(text: &str) -> Vec<TextSeg<'_>> {
    let mut out = Vec::new();
    let mut last_idx = 0usize;
    for (idx, ch) in text.char_indices() {
        if ch == '🌐' {
            if idx > last_idx {
                out.push(TextSeg::Text(&text[last_idx..idx]));
            }
            out.push(TextSeg::Globe);
            last_idx = idx + ch.len_utf8();
        }
    }
    if last_idx < text.len() {
        out.push(TextSeg::Text(&text[last_idx..]));
    }
    out
}

#[inline]
fn line_metrics_for(font_size: f32) -> Metrics {
    let f = font_size.clamp(8.0, 256.0);
    let lh = (f * 1.25).ceil().max(f + 2.0);
    Metrics::new(f, lh)
}

fn fill_text_seg_char_xs(
    sub: &str,
    buf: &Buffer,
    seg_w: f32,
    base_advance: f32,
    out_slice: &mut [f32],
) {
    let sub_char_cnt = sub.chars().count();
    debug_assert_eq!(out_slice.len(), sub_char_cnt + 1);
    let mut sub_bytes = Vec::with_capacity(sub_char_cnt + 1);
    for (b, _) in sub.char_indices() {
        sub_bytes.push(b);
    }
    sub_bytes.push(sub.len());

    let run_opt = buf.layout_runs().next();
    for (local_ci, &b) in sub_bytes.iter().enumerate() {
        let x_in_seg = if local_ci == 0 {
            0.0
        } else if local_ci == sub_char_cnt {
            seg_w
        } else if let Some(ref run) = run_opt {
            let mut exact_x: Option<f32> = None;
            let mut max_passed_x = 0.0f32;
            let mut has_passed = false;
            for g in run.glyphs.iter() {
                if g.start < b && b < g.end {
                    let frac = (b - g.start) as f32 / (g.end - g.start).max(1) as f32;
                    let gx = if g.level.is_rtl() {
                        g.x + g.w * (1.0 - frac)
                    } else {
                        g.x + g.w * frac
                    };
                    exact_x = Some(gx);
                    break;
                }
                if g.start == b {
                    let gx = if g.level.is_rtl() { g.x + g.w } else { g.x };
                    exact_x = Some(gx);
                    break;
                }
                if g.end <= b {
                    let end_x = if g.level.is_rtl() { g.x } else { g.x + g.w };
                    if !has_passed || end_x > max_passed_x {
                        max_passed_x = end_x;
                        has_passed = true;
                    }
                }
            }
            exact_x.unwrap_or_else(|| if has_passed { max_passed_x } else { 0.0 })
        } else {
            0.0
        };
        out_slice[local_ci] = base_advance + x_in_seg;
    }
}

fn compute_caret_metrics_no_atlas(text: &str, font_size: f32, outline: bool) -> (f32, Vec<f32>) {
    let pad: i32 = if outline { 2 } else { 0 };
    if text.is_empty() {
        return ((pad + 1) as f32, vec![(pad + 1) as f32]);
    }

    let quant_size = quantize_atlas_font_size(font_size);
    let metrics = line_metrics_for(quant_size);
    let char_count = text.chars().count();
    let mut raw_char_xs = vec![0.0f32; char_count + 1];

    let mut engine_guard = get_text_engine().lock();
    let engine: &mut TextEngine = &mut *engine_guard;

    let mut total_advance = 0.0f32;
    let mut min_x = 0i32;
    let mut max_bitmap_right = 0.0f32;
    let mut baseline_ref: Option<f32> = None;
    let mut char_cursor = 0usize;

    for seg in split_globe_segments(text) {
        match seg {
            TextSeg::Globe => {
                let (sz, _, adv) = globe_metrics(quant_size);
                raw_char_xs[char_cursor] = total_advance;
                raw_char_xs[char_cursor + 1] = total_advance + adv;
                max_bitmap_right = max_bitmap_right.max(total_advance + sz as f32);
                total_advance += adv;
                char_cursor += 1;
            }
            TextSeg::Text(sub) => {
                if sub.is_empty() {
                    continue;
                }
                let sub_chars = sub.chars().count();
                let mut buf = Buffer::new(&mut engine.font_system, metrics);
                buf.set_wrap(Wrap::None);
                buf.set_text(sub, &Attrs::new(), Shaping::Advanced, None);
                buf.shape_until_scroll(&mut engine.font_system, false);

                let mut seg_w = 0.0f32;
                for run in buf.layout_runs() {
                    seg_w = seg_w.max(run.line_w);
                    if baseline_ref.is_none() {
                        baseline_ref = Some(run.line_y);
                    }
                    let run_bl = baseline_ref.unwrap_or(run.line_y);
                    for g in run.glyphs.iter() {
                        seg_w = seg_w.max(g.x + g.w);
                        let phys = g.physical((total_advance, run_bl), 1.0);
                        if let Some(img) = engine.swash_cache.get_image(&mut engine.font_system, phys.cache_key) {
                            let gw = img.placement.width as i32;
                            let gh = img.placement.height as i32;
                            if gw > 0 && gh > 0 {
                                let gx = phys.x + img.placement.left;
                                min_x = min_x.min(gx);
                                max_bitmap_right = max_bitmap_right.max((gx + gw) as f32);
                            }
                        }
                    }
                }

                fill_text_seg_char_xs(
                    sub,
                    &buf,
                    seg_w,
                    total_advance,
                    &mut raw_char_xs[char_cursor..=char_cursor + sub_chars],
                );
                total_advance += seg_w;
                char_cursor += sub_chars;
            }
        }
    }

    let pen_origin_x = (-min_x + pad + 1) as f32;
    for x in &mut raw_char_xs {
        *x += pen_origin_x;
    }
    let end_min_x = pen_origin_x + max_bitmap_right + if outline { 0.5 } else { 0.0 };
    if raw_char_xs[char_count] < end_min_x {
        raw_char_xs[char_count] = end_min_x;
    }

    (pen_origin_x, raw_char_xs)
}

#[inline]
fn char_idx_from_caret_xs(caret_xs: &[f32], local_x: f32) -> usize {
    for i in 0..caret_xs.len().saturating_sub(1) {
        let mid = 0.5 * (caret_xs[i] + caret_xs[i + 1]);
        if local_x < mid {
            return i;
        }
    }
    caret_xs.len().saturating_sub(1)
}

pub fn measure_caret_x(text: &str, font_size: f32, outline: bool, char_idx: usize) -> f32 {
    let (_, caret_xs) = compute_caret_metrics_no_atlas(text, font_size, outline);
    caret_xs[char_idx.min(caret_xs.len().saturating_sub(1))]
}

pub fn find_char_index_at_x_ex(text: &str, font_size: f32, outline: bool, local_x: f32) -> usize {
    if text.is_empty() {
        return 0;
    }
    let (_, caret_xs) = compute_caret_metrics_no_atlas(text, font_size, outline);
    char_idx_from_caret_xs(&caret_xs, local_x)
}

#[inline]
fn swash_bitmap_to_alpha(content: SwashContent, data: &[u8]) -> Vec<u8> {
    match content {
        SwashContent::Mask => data.to_vec(),
        SwashContent::Color => data.chunks_exact(4).map(|px| px[3]).collect(),
        SwashContent::SubpixelMask => data
            .chunks_exact(3)
            .map(|px| ((px[0] as u16 + px[1] as u16 + px[2] as u16) / 3) as u8)
            .collect(),
    }
}

pub const NAMEPLATE_BASE_FONT_SIZE: f32 = 42.0;
pub const NAMEPLATE_MAX_LINES: usize = 4;

#[inline]
pub fn nameplate_max_line_width(_font_size: f32) -> f32 {
    228.0
}

pub fn measure_text(text: &str, font_size: f32) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, font_size);
    }

    let mut engine_guard = get_text_engine().lock();
    let engine: &mut TextEngine = &mut *engine_guard;
    let metrics = line_metrics_for(font_size);
    let mut width = 0.0f32;
    let mut max_height = 0.0f32;

    for seg in split_globe_segments(text) {
        match seg {
            TextSeg::Globe => {
                let (sz, _, adv) = globe_metrics(font_size);
                width += adv;
                if (sz as f32) > max_height {
                    max_height = sz as f32;
                }
            }
            TextSeg::Text(sub) => {
                if sub.is_empty() {
                    continue;
                }
                let mut buf = Buffer::new(&mut engine.font_system, metrics);
                buf.set_wrap(Wrap::None);
                buf.set_text(sub, &Attrs::new(), Shaping::Advanced, None);
                buf.shape_until_scroll(&mut engine.font_system, false);

                let mut seg_w = 0.0f32;
                let mut seg_has_visible = false;
                let mut min_y = i32::MAX;
                let mut max_y = i32::MIN;
                for run in buf.layout_runs() {
                    seg_w = seg_w.max(run.line_w);
                    for g in run.glyphs.iter() {
                        seg_w = seg_w.max(g.x + g.w);
                        let phys = g.physical((0.0, run.line_y), 1.0);
                        if let Some(img) = engine.swash_cache.get_image(&mut engine.font_system, phys.cache_key) {
                            let gh = img.placement.height as i32;
                            if img.placement.width > 0 && gh > 0 {
                                seg_has_visible = true;
                                let top = phys.y - img.placement.top;
                                min_y = min_y.min(top);
                                max_y = max_y.max(top + gh);
                            }
                        }
                    }
                }
                width += seg_w;
                if seg_has_visible && max_y > min_y {
                    max_height = max_height.max((max_y - min_y) as f32);
                }
            }
        }
    }

    if max_height == 0.0 {
        max_height = font_size;
    }

    (width, max_height)
}

pub fn wrap_badge_lines(clean: &str, f_size: f32, max_line_w: f32) -> Vec<String> {
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return vec!["Player".to_string()];
    }

    let mut engine = get_text_engine().lock();
    let metrics = line_metrics_for(f_size);
    let mut buf = Buffer::new(&mut engine.font_system, metrics);
    buf.set_wrap(Wrap::WordOrGlyph);
    buf.set_size(Some(max_line_w.max(16.0)), None);
    buf.set_text(trimmed, &Attrs::new(), Shaping::Advanced, None);
    buf.shape_until_scroll(&mut engine.font_system, false);

    let mut lines = Vec::new();
    for run in buf.layout_runs() {
        if run.glyphs.is_empty() {
            continue;
        }
        let min_s = run.glyphs.iter().map(|g| g.start).min().unwrap_or(0);
        let max_e = run.glyphs.iter().map(|g| g.end).max().unwrap_or(min_s);
        let s = min_s.min(run.text.len());
        let e = max_e.min(run.text.len()).max(s);
        if run.text.is_char_boundary(s) && run.text.is_char_boundary(e) {
            let slice = run.text[s..e].trim();
            if !slice.is_empty() {
                lines.push(slice.to_string());
            }
        }
    }

    if lines.is_empty() {
        lines.push(trimmed.to_string());
    }
    lines
}

pub fn fits_in_nameplate(nickname: &str, font_size: f32, max_lines: usize) -> bool {
    let filtered: String = nickname
        .chars()
        .filter(|&c| !c.is_control() && !is_ignorable_format_char(c))
        .collect();
    if filtered.chars().count() > 120 {
        return false;
    }
    let trimmed = filtered.trim();
    if trimmed.is_empty() {
        return true;
    }
    let max_line_w = nameplate_max_line_width(font_size);
    let lines = wrap_badge_lines(trimmed, font_size, max_line_w);
    if lines.len() > max_lines {
        return false;
    }
    let trailing_ws = filtered.chars().rev().take_while(|c| c.is_whitespace()).count();
    if trailing_ws > 1 && lines.len() >= max_lines {
        return false;
    }
    if trailing_ws > 0 && lines.len() >= max_lines {
        let (space_w, _) = measure_text(" ", font_size);
        if let Some(last) = lines.last() {
            let (lw, _) = measure_text(last, font_size);
            if lw + space_w * trailing_ws as f32 > max_line_w + space_w {
                return false;
            }
        }
    }
    true
}

/// Растеризует текстовый бейдж (табличку с ником) в буфер RGBA (верхняя строка = y=0).
/// Сохраняет исходный размер шрифта, поддерживает BiDi/HarfRust/эмодзи и переносит текст до 4 строчек.
pub fn rasterize_text_badge_rgba(
    text: &str,
    font_size: f32,
    bg_rgba: [u8; 4],
    border_rgba: [u8; 4],
    text_rgba: [u8; 4],
) -> (u32, u32, Vec<u8>) {
    let filtered: String = text
        .trim()
        .chars()
        .filter(|&c| !is_ignorable_format_char(c))
        .collect();
    let clean = if filtered.trim().is_empty() {
        "Player"
    } else {
        filtered.trim()
    };

    let pad_x = 12i32;
    let pad_y = 6i32;
    let line_gap = 4i32;
    let max_line_w = nameplate_max_line_width(font_size);
    let chosen_font_size = font_size.clamp(8.0, 256.0);
    let fixed_line_h = chosen_font_size.round() as i32;

    enum BadgeGlyphKind {
        Mask {
            x: f32,
            y_from_top: f32,
            w: usize,
            h: usize,
            alpha: Vec<u8>,
        },
        Color {
            x: f32,
            y_from_top: f32,
            w: usize,
            h: usize,
            rgba: Vec<u8>,
        },
    }

    struct BadgeLineRaster {
        line_w: f32,
        glyphs: Vec<BadgeGlyphKind>,
    }

    let mut engine_guard = get_text_engine().lock();
    let engine: &mut TextEngine = &mut *engine_guard;
    let metrics = Metrics::new(chosen_font_size, (chosen_font_size * 1.15).ceil());
    let mut buf = Buffer::new(&mut engine.font_system, metrics);
    buf.set_wrap(Wrap::WordOrGlyph);
    buf.set_size(Some(max_line_w), None);
    buf.set_text(clean, &Attrs::new(), Shaping::Advanced, None);
    buf.shape_until_scroll(&mut engine.font_system, false);

    let mut line_rasters: Vec<BadgeLineRaster> = Vec::new();
    let mut max_line_adv = 0.0f32;

    for run in buf.layout_runs() {
        if line_rasters.len() >= NAMEPLATE_MAX_LINES {
            break;
        }
        if run.glyphs.is_empty() {
            continue;
        }
        let mut glyphs = Vec::with_capacity(run.glyphs.len());
        let mut rw = run.line_w;
        for g in run.glyphs.iter() {
            rw = rw.max(g.x + g.w);
            let phys = g.physical((0.0, run.line_y), 1.0);
            let Some(img) = engine.swash_cache.get_image(&mut engine.font_system, phys.cache_key) else {
                continue;
            };
            let gw = img.placement.width as usize;
            let gh = img.placement.height as usize;
            if gw == 0 || gh == 0 {
                continue;
            }
            let x = (phys.x + img.placement.left) as f32;
            let y_from_top = (chosen_font_size * 0.80) - img.placement.top as f32;
            match img.content {
                SwashContent::Color => {
                    glyphs.push(BadgeGlyphKind::Color {
                        x,
                        y_from_top,
                        w: gw,
                        h: gh,
                        rgba: img.data.clone(),
                    });
                }
                SwashContent::Mask | SwashContent::SubpixelMask => {
                    glyphs.push(BadgeGlyphKind::Mask {
                        x,
                        y_from_top,
                        w: gw,
                        h: gh,
                        alpha: swash_bitmap_to_alpha(img.content, &img.data),
                    });
                }
            }
        }
        max_line_adv = max_line_adv.max(rw);
        line_rasters.push(BadgeLineRaster { line_w: rw, glyphs });
    }

    if line_rasters.is_empty() {
        line_rasters.push(BadgeLineRaster {
            line_w: 0.0,
            glyphs: Vec::new(),
        });
    }

    let num_lines = line_rasters.len() as i32;
    let total_text_h = num_lines * fixed_line_h + (num_lines - 1).max(0) * line_gap;

    let raw_w = (max_line_adv.ceil() as i32 + pad_x * 2).max(64);
    let h = (total_text_h + pad_y * 2).max(24) as u32;
    let w = raw_w.max(((h as f32 * 1.45).ceil() as i32).max(64)) as u32;

    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let is_border = x < 2 || x >= w - 2 || y < 2 || y >= h - 2;
            let px = if is_border { border_rgba } else { bg_rgba };
            let idx = ((y * w + x) * 4) as usize;
            rgba[idx..idx + 4].copy_from_slice(&px);
        }
    }

    let mut cur_top = ((h as i32 - total_text_h) / 2).max(pad_y);
    for lr in line_rasters {
        let pen_x = ((w as f32 - lr.line_w) * 0.5).max(pad_x as f32);
        for g in lr.glyphs {
            match g {
                BadgeGlyphKind::Mask { x, y_from_top, w: gw, h: gh, alpha } => {
                    let gx = (pen_x + x).round() as i32;
                    let gy = cur_top + y_from_top.round() as i32;
                    for sy in 0..gh {
                        let py = gy + sy as i32;
                        if py < 0 || py >= h as i32 {
                            continue;
                        }
                        for sx in 0..gw {
                            let px = gx + sx as i32;
                            if px < 0 || px >= w as i32 {
                                continue;
                            }
                            let cov = alpha[sy * gw + sx] as f32 / 255.0;
                            if cov <= 0.01 {
                                continue;
                            }
                            let a = cov * (text_rgba[3] as f32 / 255.0);
                            let idx = ((py as u32 * w + px as u32) * 4) as usize;
                            for c in 0..3 {
                                let dst = rgba[idx + c] as f32;
                                let src = text_rgba[c] as f32;
                                rgba[idx + c] = (dst * (1.0 - a) + src * a).clamp(0.0, 255.0) as u8;
                            }
                            rgba[idx + 3] = rgba[idx + 3].max((a * 255.0) as u8);
                        }
                    }
                }
                BadgeGlyphKind::Color { x, y_from_top, w: gw, h: gh, rgba: g_rgba } => {
                    let gx = (pen_x + x).round() as i32;
                    let gy = cur_top + y_from_top.round() as i32;
                    for sy in 0..gh {
                        let py = gy + sy as i32;
                        if py < 0 || py >= h as i32 {
                            continue;
                        }
                        for sx in 0..gw {
                            let px = gx + sx as i32;
                            if px < 0 || px >= w as i32 {
                                continue;
                            }
                            let s_idx = (sy * gw + sx) * 4;
                            let a = g_rgba[s_idx + 3] as f32 / 255.0;
                            if a <= 0.01 {
                                continue;
                            }
                            let idx = ((py as u32 * w + px as u32) * 4) as usize;
                            for c in 0..3 {
                                let dst = rgba[idx + c] as f32;
                                let src = g_rgba[s_idx + c] as f32;
                                rgba[idx + c] = (dst * (1.0 - a) + src * a).clamp(0.0, 255.0) as u8;
                            }
                            rgba[idx + 3] = rgba[idx + 3].max((a * 255.0) as u8);
                        }
                    }
                }
            }
        }
        cur_top += fixed_line_h + line_gap;
    }

    (w, h, rgba)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum AtlasKey {
    Cosmic { key: CacheKey, outline: bool },
    Globe { size_tenths: u32, outline: bool },
}

#[derive(Debug, Clone, Copy)]
struct AtlasGlyph {
    uv_min: [f32; 2],
    uv_max: [f32; 2],
    cell_w: f32,
    cell_h: f32,
    pad: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct PositionedGlyph {
    pub local_x: f32,
    pub local_y: f32,
    pub local_w: f32,
    pub local_h: f32,
    pub uv_min: [f32; 2],
    pub uv_max: [f32; 2],
}

pub struct GlyphAtlas {
    pub tex_id: Option<u32>,
    width: u32,
    height: u32,
    pen_x: u32,
    pen_y: u32,
    row_h: u32,
    glyphs: HashMap<AtlasKey, AtlasGlyph>,
    scratch_rg: Vec<u8>,
}

impl GlyphAtlas {
    fn new() -> Self {
        Self {
            tex_id: None,
            width: 2048,
            height: 1024,
            pen_x: 2,
            pen_y: 2,
            row_h: 0,
            glyphs: HashMap::with_capacity(512),
            scratch_rg: Vec::new(),
        }
    }

    fn ensure_texture(&mut self) -> Option<u32> {
        if let Some(id) = self.tex_id {
            return Some(id);
        }
        if !gl::GenTextures::is_loaded() {
            return None;
        }
        let mut tex_id = 0u32;
        let zeros = vec![0u8; (self.width * self.height * 2) as usize];
        unsafe {
            gl::GenTextures(1, &mut tex_id);
            gl::BindTexture(gl::TEXTURE_2D, tex_id);
            gl::PixelStorei(gl::UNPACK_ALIGNMENT, 1);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::RG8 as i32,
                self.width as i32,
                self.height as i32,
                0,
                gl::RG,
                gl::UNSIGNED_BYTE,
                zeros.as_ptr() as *const c_void,
            );
            gl::BindTexture(gl::TEXTURE_2D, 0);
        }
        self.tex_id = Some(tex_id);
        Some(tex_id)
    }

    fn clear_and_reset_texture(&mut self) {
        self.glyphs.clear();
        self.pen_x = 2;
        self.pen_y = 2;
        self.row_h = 0;
        TEXT_ATLAS_EPOCH.fetch_add(1, Ordering::Relaxed);
        if let Some(id) = self.tex_id {
            if gl::GenTextures::is_loaded() {
                let zeros = vec![0u8; (self.width * self.height * 2) as usize];
                unsafe {
                    gl::BindTexture(gl::TEXTURE_2D, id);
                    gl::PixelStorei(gl::UNPACK_ALIGNMENT, 1);
                    gl::TexSubImage2D(
                        gl::TEXTURE_2D,
                        0,
                        0,
                        0,
                        self.width as i32,
                        self.height as i32,
                        gl::RG,
                        gl::UNSIGNED_BYTE,
                        zeros.as_ptr() as *const c_void,
                    );
                    gl::BindTexture(gl::TEXTURE_2D, 0);
                }
            }
        }
    }

    fn upload_bitmap(&mut self, key: AtlasKey, gw: usize, gh: usize, bitmap: &[u8], outline: bool) -> AtlasGlyph {
        let pad: i32 = if outline { 2 } else { 0 };
        if gw == 0 || gh == 0 {
            let g = AtlasGlyph {
                uv_min: [0.0, 0.0],
                uv_max: [0.0, 0.0],
                cell_w: 0.0,
                cell_h: 0.0,
                pad,
            };
            self.glyphs.insert(key, g);
            return g;
        }

        let cell_w = gw as u32 + (pad * 2) as u32;
        let cell_h = gh as u32 + (pad * 2) as u32;
        let border = 2u32;

        if self.pen_x + cell_w + border > self.width {
            self.pen_x = 2;
            self.pen_y += self.row_h + border;
            self.row_h = 0;
        }
        if self.pen_y + cell_h + border > self.height {
            self.clear_and_reset_texture();
        }

        let ax = self.pen_x;
        let ay = self.pen_y;
        self.pen_x += cell_w + border;
        if cell_h > self.row_h {
            self.row_h = cell_h;
        }

        let tex_id = self.ensure_texture();
        if let Some(tid) = tex_id {
            let buf_len = (cell_w * cell_h * 2) as usize;
            self.scratch_rg.clear();
            self.scratch_rg.resize(buf_len, 0);

            if outline {
                let offsets = [
                    (-1i32, -1i32), (1, -1), (-1, 1), (1, 1),
                    (0, -1), (0, 1), (-1, 0), (1, 0),
                ];
                for sy in 0..gh {
                    for sx in 0..gw {
                        let raw = bitmap[sy * gw + sx] as f32 / 255.0;
                        let src_a = raw * 0.8;
                        if src_a <= 0.01 {
                            continue;
                        }
                        for &(dx, dy) in &offsets {
                            let tx = (sx as i32 + pad + dx) as usize;
                            let ty = (sy as i32 + pad + dy) as usize;
                            let idx = (ty * cell_w as usize + tx) * 2 + 1;
                            let dst_a = self.scratch_rg[idx] as f32 / 255.0;
                            let out_a = src_a + dst_a * (1.0 - src_a);
                            self.scratch_rg[idx] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }

            for sy in 0..gh {
                for sx in 0..gw {
                    let tx = sx + pad as usize;
                    let ty = sy + pad as usize;
                    let idx = (ty * cell_w as usize + tx) * 2;
                    self.scratch_rg[idx] = bitmap[sy * gw + sx];
                }
            }

            unsafe {
                gl::BindTexture(gl::TEXTURE_2D, tid);
                gl::PixelStorei(gl::UNPACK_ALIGNMENT, 1);
                gl::TexSubImage2D(
                    gl::TEXTURE_2D,
                    0,
                    ax as i32,
                    ay as i32,
                    cell_w as i32,
                    cell_h as i32,
                    gl::RG,
                    gl::UNSIGNED_BYTE,
                    self.scratch_rg.as_ptr() as *const c_void,
                );
                gl::BindTexture(gl::TEXTURE_2D, 0);
            }
        }

        let inv_w = 1.0 / self.width as f32;
        let inv_h = 1.0 / self.height as f32;
        let g = AtlasGlyph {
            uv_min: [ax as f32 * inv_w, ay as f32 * inv_h],
            uv_max: [(ax + cell_w) as f32 * inv_w, (ay + cell_h) as f32 * inv_h],
            cell_w: cell_w as f32,
            cell_h: cell_h as f32,
            pad,
        };
        self.glyphs.insert(key, g);
        g
    }

    fn get_or_insert_globe(&mut self, quant_size: f32, outline: bool) -> (AtlasGlyph, i32, i32, f32) {
        let size_tenths = (quant_size * 10.0).round().max(80.0) as u32;
        let key = AtlasKey::Globe { size_tenths, outline };
        let (sz, ymin, adv) = globe_metrics(quant_size);
        if let Some(&g) = self.glyphs.get(&key) {
            return (g, 0, ymin + sz as i32, adv);
        }
        let (gw, gh, g_xmin, g_ymin, g_adv, bitmap) = rasterize_globe_glyph(quant_size);
        let g = self.upload_bitmap(key, gw, gh, &bitmap, outline);
        (g, g_xmin, g_ymin + gh as i32, g_adv)
    }

    fn get_or_insert_cosmic(
        &mut self,
        engine: &mut TextEngine,
        cache_key: CacheKey,
        outline: bool,
    ) -> Option<(AtlasGlyph, i32, i32)> {
        let key = AtlasKey::Cosmic { key: cache_key, outline };
        let img = engine
            .swash_cache
            .get_image(&mut engine.font_system, cache_key)
            .as_ref()?;
        let gw = img.placement.width as usize;
        let gh = img.placement.height as usize;
        if gw == 0 || gh == 0 {
            return None;
        }
        let left = img.placement.left;
        let top = img.placement.top;
        if let Some(&g) = self.glyphs.get(&key) {
            return Some((g, left, top));
        }
        let bitmap = swash_bitmap_to_alpha(img.content, &img.data);
        let g = self.upload_bitmap(key, gw, gh, &bitmap, outline);
        Some((g, left, top))
    }
}

pub fn get_text_atlas_id() -> Option<u32> {
    let atlas = GLOBAL_ATLAS.get_or_init(|| Mutex::new(GlyphAtlas::new()));
    atlas.lock().ensure_texture()
}

pub fn flush_text_batch(sprite_renderer: &mut SpriteRenderer, proj_mat: Mat4) {
    if sprite_renderer.vertices.is_empty() {
        return;
    }
    if let Some(atlas_id) = get_text_atlas_id() {
        sprite_renderer.flush(Mat4::IDENTITY, proj_mat, atlas_id, 3);
    } else {
        sprite_renderer.vertices.clear();
    }
}

#[derive(Debug, Clone)]
struct FallbackTextLayout {
    epoch: u64,
    font_size_q: u32,
    width: u32,
    height: u32,
    caret_xs: Vec<f32>,
    glyphs: Vec<PositionedGlyph>,
}

struct BuiltGlyphLayout {
    tex_id: Option<u32>,
    width: u32,
    height: u32,
    pen_origin_x: f32,
    caret_xs: Vec<f32>,
    glyphs: Vec<PositionedGlyph>,
    epoch: u64,
}

fn build_glyph_layout(
    text: &str,
    font_size: f32,
    outline: bool,
) -> BuiltGlyphLayout {
    let pad: i32 = if outline { 2 } else { 0 };
    if text.is_empty() {
        let orig = (pad + 1) as f32;
        return BuiltGlyphLayout {
            tex_id: None,
            width: 0,
            height: 0,
            pen_origin_x: orig,
            caret_xs: vec![orig],
            glyphs: Vec::new(),
            epoch: TEXT_ATLAS_EPOCH.load(Ordering::Relaxed),
        };
    }

    let mut engine = get_text_engine().lock();
    let atlas_lock = GLOBAL_ATLAS.get_or_init(|| Mutex::new(GlyphAtlas::new()));
    let mut atlas = atlas_lock.lock();
    let tid = atlas.ensure_texture();

    let quant_size = quantize_atlas_font_size(font_size);
    let metrics = line_metrics_for(quant_size);

    struct RawPlaced {
        atlas_g: AtlasGlyph,
        gx: i32,
        gy: i32,
    }

    let char_count = text.chars().count();
    let mut placed: Vec<RawPlaced> = Vec::with_capacity(char_count);
    let mut raw_char_xs = vec![0.0f32; char_count + 1];
    let mut total_advance = 0.0f32;
    let mut min_x = 0i32;
    let mut min_y = 0i32;
    let mut max_x = 0i32;
    let mut max_y = metrics.line_height.ceil() as i32;
    let mut max_bitmap_right = 0.0f32;
    let mut final_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);

    let segments = split_globe_segments(text);

    for _attempt in 0..2 {
        placed.clear();
        raw_char_xs.fill(0.0);
        total_advance = 0.0;
        min_x = 0;
        min_y = 0;
        max_x = 0;
        max_y = metrics.line_height.ceil() as i32;
        max_bitmap_right = 0.0;
        let epoch_start = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
        let mut baseline_ref: Option<f32> = None;
        let mut char_cursor = 0usize;

        for seg in &segments {
            match seg {
                TextSeg::Globe => {
                    let bl = baseline_ref.unwrap_or(quant_size * 0.85);
                    let (g, xmin, top, adv) = atlas.get_or_insert_globe(quant_size, outline);
                    if g.cell_w > 0.0 && g.cell_h > 0.0 {
                        let gx = total_advance.round() as i32 + xmin;
                        let gy = bl.round() as i32 - top;
                        let img_w = g.cell_w as i32 - pad * 2;
                        let img_h = g.cell_h as i32 - pad * 2;
                        min_x = min_x.min(gx);
                        min_y = min_y.min(gy);
                        max_x = max_x.max(gx + img_w);
                        max_y = max_y.max(gy + img_h);
                        max_bitmap_right = max_bitmap_right.max((gx + img_w) as f32);
                        placed.push(RawPlaced { atlas_g: g, gx, gy });
                    }
                    raw_char_xs[char_cursor] = total_advance;
                    raw_char_xs[char_cursor + 1] = total_advance + adv;
                    total_advance += adv;
                    char_cursor += 1;
                }
                TextSeg::Text(sub) => {
                    if sub.is_empty() {
                        continue;
                    }
                    let sub_chars = sub.chars().count();
                    let mut buf = Buffer::new(&mut engine.font_system, metrics);
                    buf.set_wrap(Wrap::None);
                    buf.set_text(sub, &Attrs::new(), Shaping::Advanced, None);
                    buf.shape_until_scroll(&mut engine.font_system, false);

                    let mut seg_w = 0.0f32;
                    for run in buf.layout_runs() {
                        seg_w = seg_w.max(run.line_w);
                        if baseline_ref.is_none() {
                            baseline_ref = Some(run.line_y);
                        }
                        let run_bl = baseline_ref.unwrap_or(run.line_y);
                        for g in run.glyphs.iter() {
                            seg_w = seg_w.max(g.x + g.w);
                            let phys = g.physical((total_advance, run_bl), 1.0);
                            if let Some((ag, left, top)) =
                                atlas.get_or_insert_cosmic(&mut engine, phys.cache_key, outline)
                            {
                                if ag.cell_w > 0.0 && ag.cell_h > 0.0 {
                                    let gx = phys.x + left;
                                    let gy = phys.y - top;
                                    let img_w = ag.cell_w as i32 - pad * 2;
                                    let img_h = ag.cell_h as i32 - pad * 2;
                                    min_x = min_x.min(gx);
                                    min_y = min_y.min(gy);
                                    max_x = max_x.max(gx + img_w);
                                    max_y = max_y.max(gy + img_h);
                                    max_bitmap_right = max_bitmap_right.max((gx + img_w) as f32);
                                    placed.push(RawPlaced { atlas_g: ag, gx, gy });
                                }
                            }
                        }
                    }
                    fill_text_seg_char_xs(
                        sub,
                        &buf,
                        seg_w,
                        total_advance,
                        &mut raw_char_xs[char_cursor..=char_cursor + sub_chars],
                    );
                    total_advance += seg_w;
                    char_cursor += sub_chars;
                }
            }
        }

        final_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
        if final_epoch == epoch_start {
            break;
        }
    }

    let pen_origin_x = (-min_x + pad + 1) as f32;
    for x in &mut raw_char_xs {
        *x += pen_origin_x;
    }
    let end_min_x = pen_origin_x + max_bitmap_right + if outline { 0.5 } else { 0.0 };
    if raw_char_xs[char_count] < end_min_x {
        raw_char_xs[char_count] = end_min_x;
    }

    max_x = max_x.max(total_advance.ceil() as i32);
    let canvas_w = ((max_x - min_x) + pad * 2 + 4).max(1) as u32;
    let canvas_h = ((max_y - min_y) + pad * 2 + 4).max(1) as u32;

    let mut glyphs = Vec::with_capacity(placed.len());
    for p in placed {
        let local_x = (p.gx - min_x + pad + 1 - p.atlas_g.pad) as f32;
        let local_y = (p.gy - min_y + pad + 1 - p.atlas_g.pad) as f32;
        glyphs.push(PositionedGlyph {
            local_x,
            local_y,
            local_w: p.atlas_g.cell_w,
            local_h: p.atlas_g.cell_h,
            uv_min: p.atlas_g.uv_min,
            uv_max: p.atlas_g.uv_max,
        });
    }

    BuiltGlyphLayout {
        tex_id: tid,
        width: canvas_w,
        height: canvas_h,
        pen_origin_x,
        caret_xs: raw_char_xs,
        glyphs,
        epoch: final_epoch,
    }
}

pub struct TextLabel {
    pub text: String,
    pub font_size: f32,
    pub color: Vec4,
    pub outline: bool,
    pub tex_id: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub pen_origin_x: f32,
    pub caret_xs: Vec<f32>,
    pub glyphs: Vec<PositionedGlyph>,
    pub atlas_epoch: u64,
    fallback_layout: RefCell<Option<FallbackTextLayout>>,
}

impl TextLabel {
    pub fn new(font_size: f32, color: Vec4) -> Self {
        Self {
            text: String::new(),
            font_size,
            color,
            outline: true,
            tex_id: None,
            width: 0,
            height: 0,
            pen_origin_x: 3.0,
            caret_xs: vec![3.0],
            glyphs: Vec::new(),
            atlas_epoch: 0,
            fallback_layout: RefCell::new(None),
        }
    }

    #[inline]
    pub fn current_atlas_epoch() -> u64 {
        TEXT_ATLAS_EPOCH.load(Ordering::Relaxed)
    }

    pub fn ensure_atlas_valid(&mut self) {
        if !self.text.is_empty() {
            let cur_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
            if self.atlas_epoch != cur_epoch {
                self.rebuild();
            }
        }
    }

    fn ensure_fallback_layout(&self, cur_epoch: u64) {
        let quant_q = (quantize_atlas_font_size(self.font_size) * 10.0).round() as u32;
        let needs_rebuild = {
            let fb = self.fallback_layout.borrow();
            match *fb {
                Some(ref layout) => layout.epoch != cur_epoch || layout.font_size_q != quant_q,
                None => true,
            }
        };
        if needs_rebuild {
            let built = build_glyph_layout(&self.text, self.font_size, self.outline);
            *self.fallback_layout.borrow_mut() = Some(FallbackTextLayout {
                epoch: built.epoch,
                font_size_q: quant_q,
                width: built.width,
                height: built.height,
                caret_xs: built.caret_xs,
                glyphs: built.glyphs,
            });
        }
    }

    pub fn caret_offset_x(&self, char_idx: usize) -> f32 {
        let orig = if self.outline { 3.0 } else { 1.0 };
        if self.text.is_empty() {
            return orig;
        }
        let cur_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
        if self.atlas_epoch == cur_epoch && !self.caret_xs.is_empty() {
            return self.caret_xs[char_idx.min(self.caret_xs.len() - 1)];
        }
        self.ensure_fallback_layout(cur_epoch);
        let fb = self.fallback_layout.borrow();
        if let Some(ref layout) = *fb {
            if !layout.caret_xs.is_empty() {
                return layout.caret_xs[char_idx.min(layout.caret_xs.len() - 1)];
            }
        }
        measure_caret_x(&self.text, self.font_size, self.outline, char_idx)
    }

    pub fn char_index_at_local_x(&self, local_x: f32) -> usize {
        if self.text.is_empty() {
            return 0;
        }
        let cur_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
        if self.atlas_epoch == cur_epoch && !self.caret_xs.is_empty() {
            return char_idx_from_caret_xs(&self.caret_xs, local_x);
        }
        self.ensure_fallback_layout(cur_epoch);
        let fb = self.fallback_layout.borrow();
        if let Some(ref layout) = *fb {
            if !layout.caret_xs.is_empty() {
                return char_idx_from_caret_xs(&layout.caret_xs, local_x);
            }
        }
        find_char_index_at_x_ex(&self.text, self.font_size, self.outline, local_x)
    }

    pub fn set_text(&mut self, new_text: &str) {
        let cur_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
        if self.text == new_text
            && (new_text.is_empty()
                || (self.atlas_epoch == cur_epoch
                    && (self.tex_id.is_some() || !self.glyphs.is_empty())))
        {
            return;
        }
        self.text = new_text.to_string();
        self.rebuild();
    }

    pub fn set_color(&mut self, new_color: Vec4) {
        self.color = new_color;
    }

    pub fn set_text_and_color(&mut self, new_text: &str, new_color: Vec4) {
        self.color = new_color;
        let cur_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
        if self.text == new_text
            && (new_text.is_empty()
                || (self.atlas_epoch == cur_epoch
                    && (self.tex_id.is_some() || !self.glyphs.is_empty())))
        {
            return;
        }
        self.text = new_text.to_string();
        self.rebuild();
    }

    pub fn set_font_size(&mut self, new_size: f32) {
        let clamped = new_size.max(8.0);
        let old_q = quantize_atlas_font_size(self.font_size);
        let new_q = quantize_atlas_font_size(clamped);
        self.font_size = clamped;
        if !self.text.is_empty()
            && ((old_q - new_q).abs() > 0.1
                || self.atlas_epoch != TEXT_ATLAS_EPOCH.load(Ordering::Relaxed))
        {
            self.rebuild();
        }
    }

    pub fn rebuild(&mut self) {
        *self.fallback_layout.borrow_mut() = None;
        let orig = if self.outline { 3.0 } else { 1.0 };
        if self.text.is_empty() {
            self.glyphs.clear();
            self.tex_id = None;
            self.width = 0;
            self.height = 0;
            self.pen_origin_x = orig;
            self.caret_xs = vec![orig];
            self.atlas_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
            return;
        }

        let built = build_glyph_layout(&self.text, self.font_size, self.outline);
        self.tex_id = built.tex_id;
        self.width = built.width;
        self.height = built.height;
        self.pen_origin_x = built.pen_origin_x;
        self.caret_xs = built.caret_xs;
        self.glyphs = built.glyphs;
        self.atlas_epoch = built.epoch;
    }

    #[inline]
    pub fn queue_to_sprite_renderer(
        &self,
        sprite_renderer: &mut SpriteRenderer,
        x: f32,
        y: f32,
        draw_w: f32,
        draw_h: f32,
        tint: Vec4,
    ) {
        if self.text.is_empty() {
            return;
        }
        let cur_epoch = TEXT_ATLAS_EPOCH.load(Ordering::Relaxed);
        if self.atlas_epoch == cur_epoch
            && !self.glyphs.is_empty()
            && self.width > 0
            && self.height > 0
        {
            let sx = draw_w / self.width as f32;
            let sy = draw_h / self.height as f32;
            let col = self.color * tint;
            for g in &self.glyphs {
                sprite_renderer.add_ui_quad(
                    x + g.local_x * sx,
                    y + g.local_y * sy,
                    g.local_w * sx,
                    g.local_h * sy,
                    g.uv_min,
                    g.uv_max,
                    col,
                );
            }
            return;
        }

        self.ensure_fallback_layout(cur_epoch);
        let fb = self.fallback_layout.borrow();
        let Some(ref layout) = *fb else {
            return;
        };
        if layout.glyphs.is_empty() || layout.width == 0 || layout.height == 0 {
            return;
        }
        let sx = draw_w / layout.width as f32;
        let sy = draw_h / layout.height as f32;
        let col = self.color * tint;
        for g in &layout.glyphs {
            sprite_renderer.add_ui_quad(
                x + g.local_x * sx,
                y + g.local_y * sy,
                g.local_w * sx,
                g.local_h * sy,
                g.uv_min,
                g.uv_max,
                col,
            );
        }
    }

    pub fn draw(
        &self,
        sprite_renderer: &mut SpriteRenderer,
        x: f32,
        y: f32,
        draw_w: f32,
        draw_h: f32,
        proj_mat: Mat4,
        tint: Vec4,
    ) {
        if self.text.is_empty() {
            return;
        }
        sprite_renderer.vertices.clear();
        self.queue_to_sprite_renderer(sprite_renderer, x, y, draw_w, draw_h, tint);
        flush_text_batch(sprite_renderer, proj_mat);
    }
}