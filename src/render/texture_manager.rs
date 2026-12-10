use crossbeam_channel::{bounded, Receiver};
use glam::Vec4;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Instant;

pub const IMAGE_COMPRESS_THRESHOLD_BYTES: u64 = 12 * 1024 * 1024;
pub const VIDEO_COMPRESS_THRESHOLD_BYTES: u64 = 30 * 1024 * 1024;
pub const AUDIO_COMPRESS_THRESHOLD_BYTES: u64 = 12 * 1024 * 1024;
pub const MEDIA_STREAM_THRESHOLD_BYTES: usize = 256 * 1024;
pub const MEDIA_CHUNK_BYTES: usize = 64 * 1024;

pub const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "bmp", "gif", "webp", "tga", "tif", "tiff", "ico", "qoi", "ppm", "pgm",
    "pbm", "pnm",
];
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "m4v", "flv", "wmv", "ts", "mts", "m2ts", "mpg", "mpeg",
    "3gp", "ogv", "vob", "asf",
];
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "wav", "ogg", "oga", "opus", "flac", "m4a", "aac", "wma", "aiff", "aif", "alac", "mka",
    "weba", "ac3", "amr",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Gif,
    Video,
    Audio,
}

#[inline]
fn ext_lower(path_or_name: &str) -> String {
    Path::new(path_or_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn decode_image_bytes_with_hint(
    name_hint: &str,
    bytes: &[u8],
) -> Result<image::DynamicImage, image::ImageError> {
    match image::load_from_memory(bytes) {
        Ok(img) => Ok(img),
        Err(first_err) => {
            if let Ok(fmt) = image::ImageFormat::from_path(name_hint) {
                if let Ok(img) = image::load_from_memory_with_format(bytes, fmt) {
                    return Ok(img);
                }
            }
            Err(first_err)
        }
    }
}

pub fn is_image_extension(path_or_name: &str) -> bool {
    let ext = ext_lower(path_or_name);
    IMAGE_EXTENSIONS.contains(&ext.as_str())
}

pub fn is_video_extension(path_or_name: &str) -> bool {
    let ext = ext_lower(path_or_name);
    VIDEO_EXTENSIONS.contains(&ext.as_str())
}

pub fn is_audio_extension(path_or_name: &str) -> bool {
    let ext = ext_lower(path_or_name);
    AUDIO_EXTENSIONS.contains(&ext.as_str())
}

pub fn is_supported_media_extension(path_or_name: &str) -> bool {
    is_image_extension(path_or_name)
        || is_video_extension(path_or_name)
        || is_audio_extension(path_or_name)
}

pub fn is_gif_extension(path_or_name: &str) -> bool {
    Path::new(path_or_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("gif"))
        .unwrap_or(false)
}

pub fn detect_media_kind(path_or_name: &str) -> Option<MediaKind> {
    if is_gif_extension(path_or_name) {
        Some(MediaKind::Gif)
    } else if is_image_extension(path_or_name) {
        Some(MediaKind::Image)
    } else if is_video_extension(path_or_name) {
        Some(MediaKind::Video)
    } else if is_audio_extension(path_or_name) {
        Some(MediaKind::Audio)
    } else {
        None
    }
}

pub fn media_exceeds_compress_threshold(path: &Path) -> Option<(u64, u64, MediaKind)> {
    let kind = detect_media_kind(&path.to_string_lossy())?;
    let sz = std::fs::metadata(path).ok()?.len();
    let thresh = match kind {
        MediaKind::Image | MediaKind::Gif => IMAGE_COMPRESS_THRESHOLD_BYTES,
        MediaKind::Video => VIDEO_COMPRESS_THRESHOLD_BYTES,
        MediaKind::Audio => AUDIO_COMPRESS_THRESHOLD_BYTES,
    };
    if sz > thresh {
        Some((sz, thresh, kind))
    } else {
        None
    }
}

#[derive(Clone, Copy)]
struct EmbeddedFfmpegBlob {
    zlib_bytes: &'static [u8],
    tag: &'static str,
    filename: &'static str,
}

static EMBEDDED_FFMPEG_BLOB: OnceLock<EmbeddedFfmpegBlob> = OnceLock::new();
static RESOLVED_FFMPEG_LOCK: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(not(test))]
pub fn register_embedded_ffmpeg(
    zlib_bytes: &'static [u8],
    tag: &'static str,
    filename: &'static str,
) {
    let _ = EMBEDDED_FFMPEG_BLOB.set(EmbeddedFfmpegBlob {
        zlib_bytes,
        tag,
        filename,
    });
}

fn find_exe_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn extract_embedded_ffmpeg_to_cache(blob: &EmbeddedFfmpegBlob) -> Option<PathBuf> {
    if blob.zlib_bytes.is_empty() || blob.tag.is_empty() {
        return None;
    }
    let cache_dir = std::env::temp_dir().join("anterio_ffmpeg_cache");
    let _ = std::fs::create_dir_all(&cache_dir);
    let out_exe = cache_dir.join(blob.filename);
    let tag_file = cache_dir.join(format!("{}.tag", blob.filename));

    if out_exe.is_file() {
        if let Ok(existing_tag) = std::fs::read_to_string(&tag_file) {
            if existing_tag.trim() == blob.tag
                && std::fs::metadata(&out_exe).map_or(0, |m| m.len()) > 64 * 1024
            {
                return Some(out_exe);
            }
        }
    }

    let tmp_exe = cache_dir.join(format!("{}.{}.tmp", blob.filename, std::process::id()));
    let mut dec = flate2::read::ZlibDecoder::new(blob.zlib_bytes);
    let Ok(mut out_f) = std::fs::File::create(&tmp_exe) else {
        return None;
    };
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match dec.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out_f.write_all(&buf[..n]).is_err() {
                    drop(out_f);
                    let _ = std::fs::remove_file(&tmp_exe);
                    return None;
                }
            }
            Err(_) => {
                drop(out_f);
                let _ = std::fs::remove_file(&tmp_exe);
                return None;
            }
        }
    }
    let _ = out_f.flush();
    drop(out_f);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&tmp_exe) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&tmp_exe, perms);
        }
    }

    if std::fs::rename(&tmp_exe, &out_exe).is_err() {
        if !out_exe.is_file() {
            let _ = std::fs::remove_file(&tmp_exe);
            return None;
        }
        let _ = std::fs::remove_file(&tmp_exe);
    }
    let _ = std::fs::write(&tag_file, blob.tag);
    Some(out_exe)
}

pub fn resolve_ffmpeg_exe() -> Option<PathBuf> {
    if let Ok(guard) = RESOLVED_FFMPEG_LOCK.lock() {
        if let Some(ref cached) = *guard {
            if cached.is_file() {
                return Some(cached.clone());
            }
        }
    }

    let mut found: Option<PathBuf> = None;

    // 1. Рядом с исполняемым файлом игры
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(dir) = exe_path.parent() {
            for name in ["ffmpeg.exe", "ffmpeg"] {
                let p = dir.join(name);
                if p.is_file() {
                    found = Some(p);
                    break;
                }
            }
        }
    }

    // 2. Встроенный сжатый бинарник из release-сборки
    if found.is_none() {
        if let Some(blob) = EMBEDDED_FFMPEG_BLOB.get() {
            found = extract_embedded_ffmpeg_to_cache(blob);
        }
    }

    // 3. Локальная папка third_party/ffmpeg/... для cargo run
    if found.is_none() {
        let local_cands = [
            #[cfg(target_os = "windows")]
            "third_party/ffmpeg/windows/ffmpeg.exe",
            #[cfg(target_os = "linux")]
            "third_party/ffmpeg/linux/ffmpeg",
            #[cfg(target_os = "macos")]
            "third_party/ffmpeg/macos/ffmpeg",
            "ffmpeg.exe",
            "ffmpeg",
        ];
        for rel in local_cands {
            let p = Path::new(rel);
            if p.is_file() {
                found = Some(p.to_path_buf());
                break;
            }
        }
    }

    // 4. Системный PATH
    if found.is_none() {
        #[cfg(target_os = "windows")]
        {
            found = find_exe_in_path("ffmpeg.exe").or_else(|| find_exe_in_path("ffmpeg"));
        }
        #[cfg(not(target_os = "windows"))]
        {
            found = find_exe_in_path("ffmpeg");
        }
    }

    if let Some(ref p) = found {
        if let Ok(mut guard) = RESOLVED_FFMPEG_LOCK.lock() {
            *guard = Some(p.clone());
        }
    }
    found
}

pub fn ffmpeg_command() -> Result<Command, String> {
    let exe = resolve_ffmpeg_exe().ok_or_else(|| {
        "FFmpeg binary not found. Put ffmpeg in third_party/ffmpeg or system PATH.".to_string()
    })?;
    #[allow(unused_mut)]
    let mut cmd = Command::new(exe);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    Ok(cmd)
}

pub fn has_ffmpeg_available() -> bool {
    resolve_ffmpeg_exe().is_some()
}

pub fn hash_file_net_tex_key(path: &Path) -> Result<String, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut reader = BufReader::with_capacity(64 * 1024, f);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let hex_str: String = hasher.finalize().iter().map(|b| format!("{:02x}", b)).collect();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 8)
        .unwrap_or_else(|| "png".to_string());
    Ok(format!("net_tex://{}.{}", hex_str, ext))
}

#[derive(Clone)]
pub struct MediaCompressHandle {
    progress_bits: Arc<AtomicU32>,
    cancel_flag: Arc<AtomicBool>,
    active_child: Arc<Mutex<Option<Child>>>,
}

impl Default for MediaCompressHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaCompressHandle {
    pub fn new() -> Self {
        Self {
            progress_bits: Arc::new(AtomicU32::new(f32::NAN.to_bits())),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            active_child: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_progress(&self, p: Option<f32>) {
        let bits = match p {
            Some(v) => v.clamp(0.0, 1.0).to_bits(),
            None => f32::NAN.to_bits(),
        };
        self.progress_bits.store(bits, AtomicOrdering::Relaxed);
    }

    pub fn progress(&self) -> Option<f32> {
        let v = f32::from_bits(self.progress_bits.load(AtomicOrdering::Relaxed));
        if v.is_finite() {
            Some(v.clamp(0.0, 1.0))
        } else {
            None
        }
    }

    pub fn cancel(&self) {
        self.cancel_flag.store(true, AtomicOrdering::SeqCst);
        if let Ok(mut g) = self.active_child.lock() {
            if let Some(ref mut c) = *g {
                let _ = c.kill();
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(AtomicOrdering::SeqCst)
    }

    fn set_child(&self, child: Option<Child>) {
        if let Ok(mut g) = self.active_child.lock() {
            *g = child;
        }
    }

    fn take_child(&self) -> Option<Child> {
        self.active_child.lock().ok().and_then(|mut g| g.take())
    }
}

#[allow(dead_code)]
pub fn compress_image_or_gif_bytes(bytes: &[u8], kind: MediaKind) -> Result<(Vec<u8>, &'static str), String> {
    compress_image_or_gif_bytes_with_progress(bytes, kind, None)
}

pub fn compress_image_or_gif_bytes_with_progress(
    bytes: &[u8],
    kind: MediaKind,
    handle: Option<&MediaCompressHandle>,
) -> Result<(Vec<u8>, &'static str), String> {
    let check_cancel = || -> Result<(), String> {
        if handle.map_or(false, |h| h.is_cancelled()) {
            Err("Cancelled".to_string())
        } else {
            Ok(())
        }
    };
    let set_prog = |p: Option<f32>| {
        if let Some(h) = handle {
            h.set_progress(p);
        }
    };

    match kind {
        MediaKind::Image => {
            check_cancel()?;
            set_prog(Some(0.15));
            let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
            check_cancel()?;
            set_prog(Some(0.40));
            let has_alpha = img
                .to_rgba8()
                .as_raw()
                .chunks_exact(4)
                .any(|px| px[3] < 250);
            let max_dim = if has_alpha { 1280 } else { 2048 };
            let scaled = if img.width().max(img.height()) > max_dim {
                img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
            } else {
                img
            };
            check_cancel()?;
            set_prog(Some(0.70));
            let mut out = Vec::new();
            if !has_alpha {
                let rgb = scaled.to_rgb8();
                let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
                enc.encode_image(&rgb).map_err(|e| e.to_string())?;
                set_prog(Some(1.0));
                Ok((out, "jpg"))
            } else {
                let rgba = scaled.to_rgba8();
                let enc = image::codecs::png::PngEncoder::new_with_quality(
                    &mut out,
                    image::codecs::png::CompressionType::Best,
                    image::codecs::png::FilterType::Adaptive,
                );
                use image::ImageEncoder;
                enc.write_image(
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| e.to_string())?;
                check_cancel()?;
                if out.len() as u64 > IMAGE_COMPRESS_THRESHOLD_BYTES {
                    set_prog(Some(0.85));
                    let smaller = scaled.resize(800, 800, image::imageops::FilterType::Triangle).to_rgba8();
                    out.clear();
                    let enc2 = image::codecs::png::PngEncoder::new_with_quality(
                        &mut out,
                        image::codecs::png::CompressionType::Best,
                        image::codecs::png::FilterType::Adaptive,
                    );
                    enc2.write_image(
                        smaller.as_raw(),
                        smaller.width(),
                        smaller.height(),
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(|e| e.to_string())?;
                }
                set_prog(Some(1.0));
                Ok((out, "png"))
            }
        }
        MediaKind::Gif => {
            use image::AnimationDecoder;
            check_cancel()?;
            set_prog(Some(0.08));
            let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes))
                .map_err(|e| e.to_string())?;
            let frames = dec.into_frames().collect_frames().map_err(|e| e.to_string())?;
            check_cancel()?;
            if frames.is_empty() {
                return Err("Empty GIF".to_string());
            }
            set_prog(Some(0.20));
            let max_dim = 480u32;
            let mut out = Vec::new();
            {
                let mut enc = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 15);
                let _ = enc.set_repeat(image::codecs::gif::Repeat::Infinite);
                let mut pending_delay_ms = 0u32;
                let total = frames.len();
                for (idx, frame) in frames.into_iter().enumerate() {
                    check_cancel()?;
                    set_prog(Some(0.20 + 0.78 * (idx as f32 / total.max(1) as f32)));
                    let (num, denom) = frame.delay().numer_denom_ms();
                    let d_ms = if denom > 0 { (num / denom).max(20) } else { 80 };
                    pending_delay_ms += d_ms;
                    let keep = idx == 0 || pending_delay_ms >= 66 || idx + 1 == total;
                    if !keep {
                        continue;
                    }
                    let buf = frame.into_buffer();
                    let dyn_img = image::DynamicImage::ImageRgba8(buf);
                    let resized = if dyn_img.width().max(dyn_img.height()) > max_dim {
                        dyn_img
                            .resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
                            .to_rgba8()
                    } else {
                        dyn_img.to_rgba8()
                    };
                    let delay = image::Delay::from_numer_denom_ms(pending_delay_ms.max(30), 1);
                    let out_frame = image::Frame::from_parts(resized, 0, 0, delay);
                    enc.encode_frame(out_frame).map_err(|e| e.to_string())?;
                    pending_delay_ms = 0;
                }
            }
            set_prog(Some(1.0));
            Ok((out, "gif"))
        }
        MediaKind::Video | MediaKind::Audio => {
            Err("Use compress_media_file for video or audio".to_string())
        }
    }
}

fn run_ffmpeg_with_progress(
    mut cmd: Command,
    duration_sec: f32,
    out_path: &Path,
    handle: Option<&MediaCompressHandle>,
    fail_msg: &str,
) -> Result<(), String> {
    if let Some(h) = handle {
        if h.is_cancelled() {
            return Err("Cancelled".to_string());
        }
        h.set_progress(if duration_sec > 0.05 { Some(0.0) } else { None });
    }

    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::null());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start ffmpeg: {}", e))?;
    let stdout = child.stdout.take();

    if let Some(h) = handle {
        h.set_child(Some(child));
        if h.is_cancelled() {
            if let Some(mut c) = h.take_child() {
                kill_and_wait_child(&mut c);
            }
            let _ = std::fs::remove_file(out_path);
            return Err("Cancelled".to_string());
        }
        if let Some(out) = stdout {
            let reader = BufReader::new(out);
            for line_res in reader.lines() {
                if h.is_cancelled() {
                    break;
                }
                let Ok(line) = line_res else {
                    break;
                };
                if duration_sec > 0.05 {
                    let cur_sec = if let Some(us_s) = line.strip_prefix("out_time_us=") {
                        us_s.trim().parse::<f64>().ok().map(|v| (v / 1_000_000.0) as f32)
                    } else if let Some(ms_s) = line.strip_prefix("out_time_ms=") {
                        ms_s.trim().parse::<f64>().ok().map(|v| (v / 1_000_000.0) as f32)
                    } else if let Some(hms) = line.strip_prefix("out_time=") {
                        parse_duration_hms(hms)
                    } else {
                        None
                    };
                    if let Some(sec) = cur_sec {
                        h.set_progress(Some((sec / duration_sec).clamp(0.0, 0.99)));
                    }
                }
            }
        }
        let mut c = match h.take_child() {
            Some(c) => c,
            None => {
                let _ = std::fs::remove_file(out_path);
                return Err("Cancelled".to_string());
            }
        };
        if h.is_cancelled() {
            kill_and_wait_child(&mut c);
            let _ = std::fs::remove_file(out_path);
            return Err("Cancelled".to_string());
        }
        let status = c.wait().map_err(|e| e.to_string())?;
        if !status.success() || !out_path.is_file() {
            let _ = std::fs::remove_file(out_path);
            return Err(fail_msg.to_string());
        }
        h.set_progress(Some(1.0));
        Ok(())
    } else {
        drop(stdout);
        let status = child.wait().map_err(|e| e.to_string())?;
        if !status.success() || !out_path.is_file() {
            let _ = std::fs::remove_file(out_path);
            return Err(fail_msg.to_string());
        }
        Ok(())
    }
}

#[allow(dead_code)]
pub fn compress_media_file(src_path: &Path) -> Result<PathBuf, String> {
    compress_media_file_with_progress(src_path, None)
}

pub fn compress_media_file_with_progress(
    src_path: &Path,
    handle: Option<&MediaCompressHandle>,
) -> Result<PathBuf, String> {
    if handle.map_or(false, |h| h.is_cancelled()) {
        return Err("Cancelled".to_string());
    }
    let kind = detect_media_kind(&src_path.to_string_lossy())
        .ok_or_else(|| "Unsupported media type".to_string())?;
    let cache_dir = std::env::temp_dir().join("anterio_compressed_media");
    let _ = std::fs::create_dir_all(&cache_dir);
    let uid = uuid::Uuid::new_v4().simple().to_string();

    if kind == MediaKind::Video {
        let out_path = cache_dir.join(format!("comp_{}.mp4", uid));
        let info = probe_video_info(src_path);
        let v_map = match info.video_stream_idx {
            Some(idx) => format!("0:{}", idx),
            None => "0:v:0".to_string(),
        };
        let mut cmd = ffmpeg_command()?;
        cmd.args([
            "-y",
            "-v",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-i",
            &src_path.to_string_lossy(),
            "-map",
            &v_map,
            "-map",
            "0:a:0?",
            "-vf",
            "scale='min(1280,iw)':'min(720,ih)':force_original_aspect_ratio=decrease,scale=trunc(iw/2)*2:trunc(ih/2)*2",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "28",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-ar",
            "44100",
            "-b:a",
            "128k",
            "-movflags",
            "+faststart",
            &out_path.to_string_lossy(),
        ]);
        run_ffmpeg_with_progress(
            cmd,
            info.duration_sec,
            &out_path,
            handle,
            "ffmpeg video compression failed",
        )?;
        return Ok(out_path);
    }

    if kind == MediaKind::Audio {
        let out_path = cache_dir.join(format!("comp_{}.m4a", uid));
        let dur_sec = probe_audio_duration_sec(src_path)
            .unwrap_or_else(|| probe_video_info(src_path).duration_sec);
        let mut cmd = ffmpeg_command()?;
        cmd.args([
            "-y",
            "-v",
            "error",
            "-progress",
            "pipe:1",
            "-nostats",
            "-i",
            &src_path.to_string_lossy(),
            "-vn",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-ar",
            "44100",
            "-b:a",
            "160k",
            "-movflags",
            "+faststart",
            &out_path.to_string_lossy(),
        ]);
        run_ffmpeg_with_progress(
            cmd,
            dur_sec,
            &out_path,
            handle,
            "ffmpeg audio compression failed",
        )?;
        return Ok(out_path);
    }

    if let Some(h) = handle {
        h.set_progress(Some(0.05));
    }
    let raw = std::fs::read(src_path).map_err(|e| e.to_string())?;
    if handle.map_or(false, |h| h.is_cancelled()) {
        return Err("Cancelled".to_string());
    }
    let (comp_bytes, ext) = match compress_image_or_gif_bytes_with_progress(&raw, kind, handle) {
        Ok(res) => res,
        Err(first_err) => {
            if handle.map_or(false, |h| h.is_cancelled()) {
                return Err("Cancelled".to_string());
            }
            if kind == MediaKind::Image {
                if let Ok(fmt) = image::ImageFormat::from_path(src_path) {
                    if let Ok(img) = image::load_from_memory_with_format(&raw, fmt) {
                        let (w, h) = (img.width(), img.height());
                        let scaled = if w > 2048 || h > 2048 {
                            img.resize(2048, 2048, image::imageops::FilterType::Triangle)
                        } else {
                            img
                        };
                        let has_alpha = scaled.color().has_alpha();
                        let mut out = Vec::new();
                        if has_alpha {
                            scaled
                                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                                .map_err(|e| e.to_string())?;
                            (out, "png")
                        } else {
                            let rgb = scaled.to_rgb8();
                            let mut enc =
                                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
                            enc.encode_image(&rgb).map_err(|e| e.to_string())?;
                            (out, "jpg")
                        }
                    } else {
                        return Err(first_err);
                    }
                } else {
                    return Err(first_err);
                }
            } else {
                return Err(first_err);
            }
        }
    };
    if handle.map_or(false, |h| h.is_cancelled()) {
        return Err("Cancelled".to_string());
    }
    let out_path = cache_dir.join(format!("comp_{}.{}", uid, ext));
    std::fs::write(&out_path, &comp_bytes).map_err(|e| e.to_string())?;
    if let Some(h) = handle {
        h.set_progress(Some(1.0));
    }
    Ok(out_path)
}

#[derive(Debug, Clone)]
pub struct VideoProbeInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub has_alpha: bool,
    pub has_audio: bool,
    pub duration_sec: f32,
    pub video_stream_idx: Option<usize>,
}

impl Default for VideoProbeInfo {
    fn default() -> Self {
        Self {
            width: 640,
            height: 360,
            fps: 30.0,
            has_alpha: false,
            has_audio: true,
            duration_sec: 0.0,
            video_stream_idx: None,
        }
    }
}

fn parse_rate_token(s: &str) -> Option<f32> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(prefix) = trimmed.strip_suffix('k') {
        if let Ok(v) = prefix.trim().parse::<f32>() {
            return Some(v * 1000.0);
        }
    }
    if let Some((num_s, den_s)) = trimmed.split_once('/') {
        let num = num_s.trim().parse::<f32>().ok()?;
        let den = den_s.trim().parse::<f32>().ok()?;
        if den > 0.0 {
            return Some(num / den);
        }
        return None;
    }
    trimmed.parse::<f32>().ok()
}

fn parse_duration_hms(s: &str) -> Option<f32> {
    let clean = s.trim().trim_end_matches(',');
    let mut parts = clean.split(':');
    let h: f32 = parts.next()?.trim().parse().ok()?;
    let m: f32 = parts.next()?.trim().parse().ok()?;
    let sec: f32 = parts.next()?.trim().parse().ok()?;
    if h.is_finite() && m.is_finite() && sec.is_finite() {
        Some((h * 3600.0 + m * 60.0 + sec).max(0.0))
    } else {
        None
    }
}

pub fn parse_ffmpeg_probe_output(stderr_txt: &str) -> VideoProbeInfo {
    let mut info = VideoProbeInfo::default();
    let mut has_audio = false;
    let mut found_video = false;
    let mut active_stream_is_target_video = false;
    let mut raw_w = 0u32;
    let mut raw_h = 0u32;
    let mut swap_wh = false;

    for line in stderr_txt.lines() {
        let trimmed = line.trim();
        if let Some(idx) = trimmed.find("Duration:") {
            let after = &trimmed[idx + "Duration:".len()..];
            let dur_part = after.split(',').next().unwrap_or("").trim();
            if !dur_part.eq_ignore_ascii_case("N/A") {
                if let Some(d) = parse_duration_hms(dur_part) {
                    info.duration_sec = d;
                }
            }
        }

        if trimmed.starts_with("Stream #") {
            active_stream_is_target_video = false;
            let low = trimmed.to_ascii_lowercase();
            if low.contains(" audio:") {
                has_audio = true;
            }
            if !found_video && low.contains(" video:") && !low.contains("attached pic") {
                found_video = true;
                active_stream_is_target_video = true;

                if let Some(hash_pos) = trimmed.find("Stream #0:") {
                    let after_colon = &trimmed[hash_pos + "Stream #0:".len()..];
                    let digits: String = after_colon
                        .chars()
                        .take_while(|c| c.is_ascii_digit())
                        .collect();
                    if let Ok(s_idx) = digits.parse::<usize>() {
                        info.video_stream_idx = Some(s_idx);
                    }
                }

                if low.contains("yuva")
                    || low.contains("rgba")
                    || low.contains("bgra")
                    || low.contains("argb")
                    || low.contains("abgr")
                    || low.contains("gbrap")
                {
                    info.has_alpha = true;
                }

                let after_video = if let Some(vp) = trimmed.find("Video:") {
                    &trimmed[vp + "Video:".len()..]
                } else {
                    trimmed
                };
                let mut explicit_fps: Option<f32> = None;
                let mut tbr_fps: Option<f32> = None;
                for part in after_video.split(',') {
                    let p = part.trim();
                    let p_low = p.to_ascii_lowercase();
                    if raw_w == 0 {
                        for tok in p.split_whitespace() {
                            let clean_tok = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
                            if let Some((ws, hs)) = clean_tok.split_once('x') {
                                if !ws.is_empty()
                                    && !hs.is_empty()
                                    && !clean_tok.starts_with("0x")
                                    && ws.chars().all(|c| c.is_ascii_digit())
                                    && hs.chars().all(|c| c.is_ascii_digit())
                                {
                                    if let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>()) {
                                        if w >= 2 && h >= 2 {
                                            raw_w = w;
                                            raw_h = h;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if explicit_fps.is_none() && p_low.ends_with("fps") {
                        let num_part = p[..p.len().saturating_sub(3)].trim();
                        if let Some(v) = parse_rate_token(num_part) {
                            if v >= 1.0 && v <= 240.0 {
                                explicit_fps = Some(v);
                            }
                        }
                    } else if tbr_fps.is_none() && p_low.ends_with("tbr") {
                        let num_part = p[..p.len().saturating_sub(3)].trim();
                        if let Some(v) = parse_rate_token(num_part) {
                            if v >= 1.0 && v <= 240.0 {
                                tbr_fps = Some(v);
                            }
                        }
                    }
                }
                if let Some(f) = explicit_fps.or(tbr_fps) {
                    info.fps = f.clamp(1.0, 120.0);
                }
            }
            continue;
        }

        if active_stream_is_target_video {
            let low = trimmed.to_ascii_lowercase();
            if low.contains("rotation of") {
                if let Some(pos) = low.find("rotation of") {
                    let after = &low[pos + "rotation of".len()..];
                    let num_s: String = after
                        .trim()
                        .chars()
                        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-' || *c == '+')
                        .collect();
                    if let Ok(deg) = num_s.parse::<f32>() {
                        let d_mod = deg.abs().rem_euclid(180.0);
                        if (d_mod - 90.0).abs() < 15.0 {
                            swap_wh = true;
                        }
                    }
                }
            } else if low.starts_with("rotate") && low.contains(':') {
                if let Some((_, val)) = low.split_once(':') {
                    if let Ok(deg) = val.trim().parse::<f32>() {
                        let d_mod = deg.abs().rem_euclid(180.0);
                        if (d_mod - 90.0).abs() < 15.0 {
                            swap_wh = true;
                        }
                    }
                }
            }
        }
    }

    if raw_w >= 2 && raw_h >= 2 {
        if swap_wh {
            info.width = raw_h;
            info.height = raw_w;
        } else {
            info.width = raw_w;
            info.height = raw_h;
        }
    }
    info.has_audio = has_audio;
    info
}

pub fn probe_video_info(path: &Path) -> VideoProbeInfo {
    let Ok(mut cmd) = ffmpeg_command() else {
        return VideoProbeInfo::default();
    };
    cmd.args(["-hide_banner", "-i", &path.to_string_lossy()]);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::piped());
    if let Ok(out) = cmd.output() {
        let stderr_txt = String::from_utf8_lossy(&out.stderr);
        return parse_ffmpeg_probe_output(&stderr_txt);
    }
    VideoProbeInfo::default()
}

pub fn probe_audio_duration_sec(path: &Path) -> Option<f32> {
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = meta;
    }
    if let Ok(f) = std::fs::File::open(path) {
        let mss = symphonia::core::io::MediaSourceStream::new(Box::new(f), Default::default());
        let mut hint = symphonia::core::probe::Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        if let Ok(probed) = symphonia::default::get_probe().format(
            &hint,
            mss,
            &Default::default(),
            &Default::default(),
        ) {
            if let Some(track) = probed
                .format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_NULL)
            {
                if let (Some(n_frames), Some(sr)) =
                    (track.codec_params.n_frames, track.codec_params.sample_rate)
                {
                    if sr > 0 && n_frames > 0 {
                        return Some(n_frames as f32 / sr as f32);
                    }
                }
            }
        }
    }
    if has_ffmpeg_available() {
        let info = probe_video_info(path);
        if info.duration_sec > 0.01 {
            return Some(info.duration_sec);
        }
    }
    None
}

pub fn grab_first_video_frame_rgba(path: &Path, max_dim: u32) -> Option<(u32, u32, Vec<u8>)> {
    let info = probe_video_info(path);
    let scale = (max_dim as f32 / info.width.max(info.height).max(1) as f32).min(1.0);
    let tw = (((info.width as f32 * scale).round() as u32) & !1).max(2);
    let th = (((info.height as f32 * scale).round() as u32) & !1).max(2);
    let v_map = match info.video_stream_idx {
        Some(idx) => format!("0:{}", idx),
        None => "0:v:0".to_string(),
    };

    let mut cmd = ffmpeg_command().ok()?;
    cmd.args([
        "-v",
        "error",
        "-i",
        &path.to_string_lossy(),
        "-map",
        &v_map,
        "-vframes",
        "1",
        "-vf",
        &format!("scale={}:{}:flags=bilinear,vflip", tw, th),
        "-pix_fmt",
        "rgba",
        "-f",
        "rawvideo",
        "-",
    ]);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::null());
    let out = cmd.output().ok()?;
    let expected = (tw * th * 4) as usize;
    if out.stdout.len() >= expected {
        Some((tw, th, out.stdout[..expected].to_vec()))
    } else {
        None
    }
}

fn cache_key_for_media_file(path: &Path, prefix: &str) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();

    // Если имя файла уже содержит 64-символьный SHA256 хеш содержимого (как в сетевых текстурах)
    if stem.len() >= 64 && stem.chars().all(|c| c.is_ascii_hexdigit()) {
        return format!("{}_{}", prefix, &stem[..16]);
    }
    if let Some(rest) = stem.strip_prefix("net_tex_") {
        if rest.len() >= 64 && rest.chars().all(|c| c.is_ascii_hexdigit()) {
            return format!("{}_{}", prefix, &rest[..16]);
        }
    }

    let (len, mtime_ns) = std::fs::metadata(path)
        .ok()
        .map(|m| {
            let mt = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (m.len(), mt)
        })
        .unwrap_or((0, 0));
    let mut h = Sha256::new();
    let filename = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    h.update(filename.as_bytes());
    h.update(&len.to_le_bytes());
    h.update(&mtime_ns.to_le_bytes());
    let hex: String = h
        .finalize()
        .iter()
        .take(16)
        .map(|b| format!("{:02x}", b))
        .collect();
    format!("{}_{}", prefix, hex)
}

pub fn decode_audio_with_symphonia_to_stereo_i16(src_path: &Path) -> Result<(Vec<i16>, f32), String> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
    use symphonia::core::errors::Error as SymphErr;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let file = std::fs::File::open(src_path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = src_path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("Symphonia probe error: {}", e))?;

    let mut format = probed.format;
    let (track_id, codec_params) = {
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| "No supported audio track found".to_string())?;
        (track.id, track.codec_params.clone())
    };

    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Symphonia decoder error: {}", e))?;

    let mut segments: Vec<(u32, Vec<[f32; 2]>)> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphErr::IoError(ref e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(SymphErr::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(e) => {
                if segments.is_empty() {
                    return Err(format!("Symphonia packet error: {}", e));
                }
                break;
            }
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphErr::DecodeError(_)) => continue,
            Err(SymphErr::IoError(_)) => continue,
            Err(e) => {
                if segments.is_empty() {
                    return Err(format!("Symphonia decode error: {}", e));
                }
                break;
            }
        };

        let spec = *decoded.spec();
        let ch = spec.channels.count().max(1);
        let rate = spec.rate.max(1);

        let need_new = match &sample_buf {
            None => true,
            Some(b) => b.capacity() < decoded.capacity(),
        };
        if need_new {
            sample_buf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        }

        let sb = sample_buf.as_mut().unwrap();
        sb.copy_interleaved_ref(decoded);
        let samples = sb.samples();

        let seg_frames = if segments.last().map_or(false, |(r, _)| *r == rate) {
            &mut segments.last_mut().unwrap().1
        } else {
            segments.push((rate, Vec::new()));
            &mut segments.last_mut().unwrap().1
        };

        seg_frames.reserve(samples.len() / ch);
        for frame in samples.chunks_exact(ch) {
            let (l, r) = match ch {
                1 => (frame[0], frame[0]),
                2 => (frame[0], frame[1]),
                _ => {
                    let c = 0.7071 * frame[2];
                    let rl = if ch >= 5 { 0.5 * frame[4] } else { 0.0 };
                    let rr = if ch >= 6 { 0.5 * frame[5] } else { 0.0 };
                    (frame[0] + c + rl, frame[1] + c + rr)
                }
            };
            seg_frames.push([l, r]);
        }
    }

    let mut out_pcm: Vec<i16> = Vec::new();
    const TARGET_RATE: f64 = 44_100.0;
    for (src_rate, frames) in segments {
        if frames.is_empty() {
            continue;
        }
        if src_rate == 44_100 {
            out_pcm.reserve(frames.len() * 2);
            for [l, r] in frames {
                out_pcm.push((l.clamp(-1.0, 1.0) * 32767.0) as i16);
                out_pcm.push((r.clamp(-1.0, 1.0) * 32767.0) as i16);
            }
        } else {
            let ratio = src_rate as f64 / TARGET_RATE;
            let out_len = ((frames.len() as f64 / ratio).round() as usize).max(1);
            out_pcm.reserve(out_len * 2);
            let last_idx = frames.len() - 1;
            for i in 0..out_len {
                let src_pos = (i as f64) * ratio;
                let idx0 = (src_pos.floor() as usize).min(last_idx);
                let idx1 = (idx0 + 1).min(last_idx);
                let frac = (src_pos - idx0 as f64) as f32;
                let l = frames[idx0][0] + (frames[idx1][0] - frames[idx0][0]) * frac;
                let r = frames[idx0][1] + (frames[idx1][1] - frames[idx0][1]) * frac;
                out_pcm.push((l.clamp(-1.0, 1.0) * 32767.0) as i16);
                out_pcm.push((r.clamp(-1.0, 1.0) * 32767.0) as i16);
            }
        }
    }

    if out_pcm.len() < 2 {
        return Err("Decoded audio is empty".to_string());
    }
    let dur_sec = (out_pcm.len() / 2) as f32 / 44_100.0;
    Ok((out_pcm, dur_sec))
}

pub fn decode_audio_to_pcm_file(src_path: &Path, dst_pcm: &Path) -> Result<f32, String> {
    if let Some(parent) = dst_pcm.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    // 1. Быстрый нативный декодер через ffmpeg (C/SIMD) — если доступен в системе/сборке (50-80 мс)
    if has_ffmpeg_available() {
        let tmp = dst_pcm.with_extension(format!("tmp.{}.pcm", std::process::id()));
        if let Ok(mut cmd) = ffmpeg_command() {
            cmd.args([
                "-y",
                "-v",
                "error",
                "-i",
                &src_path.to_string_lossy(),
                "-vn",
                "-ac",
                "2",
                "-ar",
                "44100",
                "-f",
                "s16le",
                &tmp.to_string_lossy(),
            ]);
            cmd.stdin(Stdio::null());
            cmd.stdout(Stdio::null());
            cmd.stderr(Stdio::null());
            if let Ok(status) = cmd.status() {
                let len = std::fs::metadata(&tmp).map_or(0, |m| m.len());
                if status.success() && len >= 4 {
                    if std::fs::rename(&tmp, dst_pcm).is_ok() {
                        let dur = (len / 4) as f32 / 44_100.0;
                        return Ok(dur);
                    }
                }
            }
            let _ = std::fs::remove_file(&tmp);
        }
    }

    // 2. Встроенный декодер Symphonia с блочной записью памяти (bytemuck) без побайтового цикла
    if let Ok((pcm_i16, dur_sec)) = decode_audio_with_symphonia_to_stereo_i16(src_path) {
        let tmp = dst_pcm.with_extension(format!("tmp.{}.pcm", std::process::id()));
        {
            let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
            let mut w = BufWriter::with_capacity(256 * 1024, f);
            w.write_all(bytemuck::cast_slice(&pcm_i16)).map_err(|e| e.to_string())?;
            w.flush().map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, dst_pcm).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
        return Ok(dur_sec);
    }

    Err("Failed to decode audio file".to_string())
}

pub struct VideoTexture {
    pub tex_id: u32,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub has_alpha: bool,
    pub duration_sec: f32,
    pub disk_path: PathBuf,
    pub playback_time_sec: f32,
    pub pcm_path: Arc<Mutex<Option<PathBuf>>>,
    frame_rx: Receiver<(Vec<u8>, Option<f32>)>,
    running: Arc<AtomicBool>,
    dec_child: Arc<Mutex<Option<Child>>>,
    aud_child: Arc<Mutex<Option<Child>>>,
    pending_seek: Arc<Mutex<Option<f32>>>,
    last_sync_seek_at: Instant,
    frame_timer: f32,
    decoder_handle: Option<thread::JoinHandle<()>>,
    audio_handle: Option<thread::JoinHandle<()>>,
}

impl VideoTexture {
    pub fn start(
        disk_path: PathBuf,
        max_dim: u32,
        extract_audio: bool,
        wrap_mode: u32,
    ) -> Option<Self> {
        Self::start_at_offset(disk_path, max_dim, extract_audio, wrap_mode, 0.0)
    }

    pub fn start_at_offset(
        disk_path: PathBuf,
        max_dim: u32,
        extract_audio: bool,
        wrap_mode: u32,
        start_offset_sec: f32,
    ) -> Option<Self> {
        if !has_ffmpeg_available() {
            return None;
        }
        let probe = probe_video_info(&disk_path);
        let scale = (max_dim as f32 / probe.width.max(probe.height).max(1) as f32).min(1.0);
        let tw = (((probe.width as f32 * scale).round() as u32) & !1).max(2);
        let th = (((probe.height as f32 * scale).round() as u32) & !1).max(2);

        let initial_pixels = vec![24u8; (tw * th * 4) as usize];
        let tex_id = upload_rgba_to_gpu_linear(tw, th, &initial_pixels, wrap_mode);

        let initial_seek = if probe.duration_sec > 0.25 && start_offset_sec > 0.05 {
            start_offset_sec.rem_euclid(probe.duration_sec)
        } else {
            0.0
        };

        let running = Arc::new(AtomicBool::new(true));
        let (tx, rx) = bounded::<(Vec<u8>, Option<f32>)>(3);
        let dec_running = Arc::clone(&running);
        let dec_path = disk_path.clone();
        let dec_child_arc = Arc::new(Mutex::new(None));
        let dec_child_thread = Arc::clone(&dec_child_arc);
        let pending_seek_arc = Arc::new(Mutex::new(None::<f32>));
        let pending_seek_thread = Arc::clone(&pending_seek_arc);
        let frame_bytes = (tw * th * 4) as usize;
        let v_map = match probe.video_stream_idx {
            Some(idx) => format!("0:{}", idx),
            None => "0:v:0".to_string(),
        };

        let decoder_handle = thread::Builder::new()
            .name("anterio_video_dec".to_string())
            .spawn(move || {
                let mut very_first_run = true;
                while dec_running.load(AtomicOrdering::Relaxed) {
                    let seek_opt = pending_seek_thread
                        .lock()
                        .ok()
                        .and_then(|mut g| g.take());
                    let seek_t = if let Some(s) = seek_opt {
                        s.max(0.0)
                    } else if very_first_run && initial_seek > 0.05 {
                        initial_seek
                    } else {
                        0.0
                    };
                    very_first_run = false;

                    let Ok(mut cmd) = ffmpeg_command() else {
                        break;
                    };
                    let mut args: Vec<String> = vec!["-v".to_string(), "error".to_string()];
                    if seek_t > 0.05 {
                        args.push("-ss".to_string());
                        args.push(format!("{:.3}", seek_t));
                    }
                    args.extend([
                        "-i".to_string(),
                        dec_path.to_string_lossy().to_string(),
                        "-map".to_string(),
                        v_map.clone(),
                        "-vf".to_string(),
                        format!("scale={}:{}:flags=bilinear,vflip", tw, th),
                        "-pix_fmt".to_string(),
                        "rgba".to_string(),
                        "-f".to_string(),
                        "rawvideo".to_string(),
                        "-".to_string(),
                    ]);
                    cmd.args(&args);
                    cmd.stdin(Stdio::null());
                    cmd.stdout(Stdio::piped());
                    cmd.stderr(Stdio::null());

                    let Ok(mut child) = cmd.spawn() else {
                        break;
                    };
                    let Some(mut stdout) = child.stdout.take() else {
                        kill_and_wait_child(&mut child);
                        break;
                    };
                    if let Ok(mut g) = dec_child_thread.lock() {
                        *g = Some(child);
                    }

                    let mut is_first_of_loop = true;
                    let mut got_any_frame = false;
                    while dec_running.load(AtomicOrdering::Relaxed) {
                        if pending_seek_thread
                            .lock()
                            .ok()
                            .map_or(false, |g| g.is_some())
                        {
                            break;
                        }
                        let mut frame_buf = vec![0u8; frame_bytes];
                        let mut read_so_far = 0usize;
                        let mut eof = false;
                        while read_so_far < frame_bytes {
                            match stdout.read(&mut frame_buf[read_so_far..]) {
                                Ok(0) => {
                                    eof = true;
                                    break;
                                }
                                Ok(n) => read_so_far += n,
                                Err(_) => {
                                    eof = true;
                                    break;
                                }
                            }
                        }
                        if eof || read_so_far < frame_bytes {
                            break;
                        }
                        got_any_frame = true;
                        let reset_opt = if is_first_of_loop {
                            is_first_of_loop = false;
                            Some(seek_t)
                        } else {
                            None
                        };
                        let mut send_buf = Some(frame_buf);
                        while dec_running.load(AtomicOrdering::Relaxed) {
                            let buf = send_buf.take().unwrap();
                            match tx.send_timeout(
                                (buf, reset_opt),
                                std::time::Duration::from_millis(40),
                            ) {
                                Ok(()) => break,
                                Err(crossbeam_channel::SendTimeoutError::Timeout(ret_pair)) => {
                                    if pending_seek_thread
                                        .lock()
                                        .ok()
                                        .map_or(false, |g| g.is_some())
                                    {
                                        break;
                                    }
                                    send_buf = Some(ret_pair.0);
                                }
                                Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => {
                                    if let Ok(mut g) = dec_child_thread.lock() {
                                        if let Some(mut c) = g.take() {
                                            kill_and_wait_child(&mut c);
                                        }
                                    }
                                    return;
                                }
                            }
                        }
                    }

                    if let Ok(mut g) = dec_child_thread.lock() {
                        if let Some(mut c) = g.take() {
                            kill_and_wait_child(&mut c);
                        }
                    }
                    let has_pending_seek = pending_seek_thread
                        .lock()
                        .ok()
                        .map_or(false, |g| g.is_some());
                    if !got_any_frame && !has_pending_seek {
                        break;
                    }
                }
            })
            .ok();

        let pcm_path_arc = Arc::new(Mutex::new(None));
        let aud_child_arc = Arc::new(Mutex::new(None));
        let audio_handle = if extract_audio && probe.has_audio {
            let pcm_target = Arc::clone(&pcm_path_arc);
            let aud_src = disk_path.clone();
            let aud_running = Arc::clone(&running);
            let aud_child_thread = Arc::clone(&aud_child_arc);
            thread::Builder::new()
                .name("anterio_video_aud".to_string())
                .spawn(move || {
                    if !aud_running.load(AtomicOrdering::Relaxed) {
                        return;
                    }
                    let cache_dir = std::env::temp_dir().join("anterio_video_pcm");
                    let _ = std::fs::create_dir_all(&cache_dir);
                    let cache_key = cache_key_for_media_file(&aud_src, "vid");
                    let final_pcm = cache_dir.join(format!("{}.pcm", cache_key));
                    if final_pcm.is_file()
                        && std::fs::metadata(&final_pcm).map_or(0, |m| m.len()) > 0
                    {
                        if let Ok(mut g) = pcm_target.lock() {
                            *g = Some(final_pcm);
                        }
                        return;
                    }
                    let tmp_pcm =
                        cache_dir.join(format!("{}_{}.tmp.pcm", cache_key, std::process::id()));
                    let Ok(mut cmd) = ffmpeg_command() else {
                        return;
                    };
                    cmd.args([
                        "-y",
                        "-v",
                        "error",
                        "-i",
                        &aud_src.to_string_lossy(),
                        "-vn",
                        "-ac",
                        "2",
                        "-ar",
                        "44100",
                        "-f",
                        "s16le",
                        &tmp_pcm.to_string_lossy(),
                    ]);
                    cmd.stdin(Stdio::null());
                    cmd.stdout(Stdio::null());
                    cmd.stderr(Stdio::null());
                    if let Ok(child) = cmd.spawn() {
                        if let Ok(mut g) = aud_child_thread.lock() {
                            *g = Some(child);
                        }
                        while aud_running.load(AtomicOrdering::Relaxed) {
                            let done_status = if let Ok(mut g) = aud_child_thread.lock() {
                                if let Some(ref mut c) = *g {
                                    c.try_wait().ok().flatten()
                                } else {
                                    break;
                                }
                            } else {
                                break;
                            };
                            if let Some(status) = done_status {
                                if let Ok(mut g) = aud_child_thread.lock() {
                                    *g = None;
                                }
                                if status.success() && tmp_pcm.is_file() {
                                    let len = std::fs::metadata(&tmp_pcm).map_or(0, |m| m.len());
                                    if len >= 4 {
                                        let _ = std::fs::rename(&tmp_pcm, &final_pcm);
                                        if let Ok(mut g) = pcm_target.lock() {
                                            *g = Some(final_pcm);
                                        }
                                    } else {
                                        let _ = std::fs::remove_file(&tmp_pcm);
                                    }
                                } else {
                                    let _ = std::fs::remove_file(&tmp_pcm);
                                }
                                return;
                            }
                            thread::sleep(std::time::Duration::from_millis(40));
                        }
                        if let Ok(mut g) = aud_child_thread.lock() {
                            if let Some(mut c) = g.take() {
                                kill_and_wait_child(&mut c);
                            }
                        }
                        let _ = std::fs::remove_file(&tmp_pcm);
                    }
                })
                .ok()
        } else {
            None
        };

        Some(Self {
            tex_id,
            width: tw,
            height: th,
            fps: probe.fps,
            has_alpha: probe.has_alpha,
            duration_sec: probe.duration_sec,
            disk_path,
            playback_time_sec: initial_seek,
            pcm_path: pcm_path_arc,
            frame_rx: rx,
            running,
            dec_child: dec_child_arc,
            aud_child: aud_child_arc,
            pending_seek: pending_seek_arc,
            last_sync_seek_at: Instant::now(),
            frame_timer: 0.0,
            decoder_handle,
            audio_handle,
        })
    }

    pub fn seek_to(&mut self, target_sec: f32) {
        if self.duration_sec <= 0.25 || self.last_sync_seek_at.elapsed().as_secs_f32() < 3.0 {
            return;
        }
        let target = target_sec.rem_euclid(self.duration_sec);
        self.last_sync_seek_at = Instant::now();
        if let Ok(mut g) = self.pending_seek.lock() {
            *g = Some(target);
        }
        while self.frame_rx.try_recv().is_ok() {}
        if let Ok(mut g) = self.dec_child.lock() {
            if let Some(ref mut c) = *g {
                let _ = c.kill();
            }
        }
        self.playback_time_sec = target;
        self.frame_timer = 0.0;
    }

    pub fn update(&mut self, dt_sec: f32) {
        let frame_dur = (1.0 / self.fps.max(1.0)).clamp(0.008, 0.25);
        self.frame_timer += dt_sec.clamp(0.0, 0.25);
        let mut uploaded = None;
        while self.frame_timer >= frame_dur {
            match self.frame_rx.try_recv() {
                Ok((frame, reset_opt)) => {
                    self.frame_timer -= frame_dur;
                    if let Some(rt) = reset_opt {
                        self.playback_time_sec = rt;
                    } else {
                        self.playback_time_sec += frame_dur;
                    }
                    if self.duration_sec > 0.1 && self.playback_time_sec >= self.duration_sec {
                        self.playback_time_sec %= self.duration_sec;
                    }
                    uploaded = Some(frame);
                }
                Err(_) => {
                    self.frame_timer = self.frame_timer.min(frame_dur);
                    break;
                }
            }
        }
        if let Some(data) = uploaded {
            if gl::BindTexture::is_loaded() {
                unsafe {
                    gl::ActiveTexture(gl::TEXTURE0);
                    gl::BindTexture(gl::TEXTURE_2D, self.tex_id);
                    gl::TexSubImage2D(
                        gl::TEXTURE_2D,
                        0,
                        0,
                        0,
                        self.width as i32,
                        self.height as i32,
                        gl::RGBA,
                        gl::UNSIGNED_BYTE,
                        data.as_ptr() as *const c_void,
                    );
                    gl::BindTexture(gl::TEXTURE_2D, 0);
                }
            }
        }
    }

    pub fn audio_pcm_path(&self) -> Option<PathBuf> {
        self.pcm_path.lock().ok().and_then(|g| g.clone())
    }
}

impl Drop for VideoTexture {
    fn drop(&mut self) {
        self.running.store(false, AtomicOrdering::SeqCst);
        while self.frame_rx.try_recv().is_ok() {}
        if let Ok(mut g) = self.dec_child.lock() {
            if let Some(ref mut c) = *g {
                let _ = c.kill();
            }
        }
        if let Ok(mut g) = self.aud_child.lock() {
            if let Some(ref mut c) = *g {
                let _ = c.kill();
            }
        }
        if let Some(h) = self.decoder_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.audio_handle.take() {
            let _ = h.join();
        }
    }
}

#[derive(Clone)]
pub struct AudioSourceEntry {
    pub disk_path: PathBuf,
    pub pcm_path: Arc<Mutex<Option<PathBuf>>>,
    running: Arc<AtomicBool>,
    #[allow(dead_code)]
    decode_handle: Arc<Mutex<Option<thread::JoinHandle<()>>>>,
}

impl AudioSourceEntry {
    pub fn start_with_hint(disk_path: PathBuf, hint_key: Option<&str>) -> Option<Self> {
        if !disk_path.is_file() {
            return None;
        }
        let pcm_path = Arc::new(Mutex::new(None));
        let running = Arc::new(AtomicBool::new(true));

        let pcm_t = Arc::clone(&pcm_path);
        let run_t = Arc::clone(&running);
        let src_p = disk_path.clone();
        let hint_s = hint_key.map(|s| s.to_string());

        let h = thread::Builder::new()
            .name("anterio_audio_dec".to_string())
            .spawn(move || {
                if !run_t.load(AtomicOrdering::Relaxed) {
                    return;
                }
                let cache_dir = std::env::temp_dir().join("anterio_audio_pcm");
                let _ = std::fs::create_dir_all(&cache_dir);
                let cache_key = if let Some(ref hk) = hint_s {
                    let raw = hk.trim_start_matches("net_tex://");
                    let stem = raw.split('.').next().unwrap_or("");
                    if stem.len() >= 32 && stem.chars().all(|c| c.is_ascii_hexdigit()) {
                        format!("aud_{}", &stem[..16])
                    } else {
                        cache_key_for_media_file(&src_p, "aud")
                    }
                } else {
                    cache_key_for_media_file(&src_p, "aud")
                };
                let final_pcm = cache_dir.join(format!("{}.pcm", cache_key));
                if final_pcm.is_file() {
                    let len = std::fs::metadata(&final_pcm).map_or(0, |m| m.len());
                    if len >= 4 {
                        if let Ok(mut g) = pcm_t.lock() {
                            *g = Some(final_pcm);
                        }
                        return;
                    }
                }
                if decode_audio_to_pcm_file(&src_p, &final_pcm).is_ok()
                    && run_t.load(AtomicOrdering::Relaxed)
                {
                    if let Ok(mut g) = pcm_t.lock() {
                        *g = Some(final_pcm);
                    }
                }
            })
            .ok();

        Some(Self {
            disk_path,
            pcm_path,
            running,
            decode_handle: Arc::new(Mutex::new(h)),
        })
    }

    pub fn stop(&self) {
        self.running.store(false, AtomicOrdering::SeqCst);
    }

    pub fn audio_pcm_path(&self) -> Option<PathBuf> {
        self.pcm_path.lock().ok().and_then(|g| g.clone())
    }
}

fn kill_and_wait_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

pub struct AnimatedTexture {
    pub tex_id: u32,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<(Vec<u8>, u32)>, // (rgba bytes, duration in ms)
    pub current_frame: usize,
    pub timer: f32, // ms
}

impl AnimatedTexture {
    pub fn update(&mut self, dt_sec: f32) {
        if self.frames.len() <= 1 {
            return;
        }
        self.timer += (dt_sec * 1000.0).clamp(0.0, 1000.0);
        let mut changed = false;
        let mut guard = 0usize;
        while guard < self.frames.len() {
            let current_delay = self.frames[self.current_frame].1.max(20) as f32;
            if self.timer < current_delay {
                break;
            }
            self.timer -= current_delay;
            self.current_frame = (self.current_frame + 1) % self.frames.len();
            changed = true;
            guard += 1;
        }
        if changed {
            self.upload_current_frame();
        }
    }

    fn upload_current_frame(&self) {
        let data = &self.frames[self.current_frame].0;
        unsafe {
            gl::ActiveTexture(gl::TEXTURE0);
            gl::BindTexture(gl::TEXTURE_2D, self.tex_id);
            gl::TexSubImage2D(
                gl::TEXTURE_2D,
                0,
                0,
                0,
                self.width as i32,
                self.height as i32,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                data.as_ptr() as *const c_void,
            );
            gl::GenerateMipmap(gl::TEXTURE_2D);
            gl::BindTexture(gl::TEXTURE_2D, 0);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TextureInfo {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
}

#[derive(Debug, Clone)]
pub struct BakedTextureSample {
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub rgba_srgb: Vec<u8>,
}

impl BakedTextureSample {
    pub fn from_rgba_full(w: u32, h: u32, data: &[u8], has_alpha: bool) -> Self {
        let max_dim = 128u32;
        if w <= max_dim && h <= max_dim {
            return Self {
                width: w.max(1),
                height: h.max(1),
                has_alpha,
                rgba_srgb: data.to_vec(),
            };
        }
        let scale = (max_dim as f32 / w.max(h) as f32).min(1.0);
        let nw = ((w as f32 * scale).round() as u32).max(1);
        let nh = ((h as f32 * scale).round() as u32).max(1);
        let mut out = vec![255u8; (nw * nh * 4) as usize];
        for ny in 0..nh {
            let sy = ((ny as f32 / nh as f32) * h as f32).min((h - 1) as f32) as u32;
            for nx in 0..nw {
                let sx = ((nx as f32 / nw as f32) * w as f32).min((w - 1) as f32) as u32;
                let src = ((sy * w + sx) * 4) as usize;
                let dst = ((ny * nw + nx) * 4) as usize;
                if src + 3 < data.len() {
                    out[dst..dst + 4].copy_from_slice(&data[src..src + 4]);
                }
            }
        }
        Self {
            width: nw,
            height: nh,
            has_alpha,
            rgba_srgb: out,
        }
    }

    #[inline]
    pub fn sample_uv(&self, u: f32, v: f32, tiling: bool) -> [f32; 4] {
        if self.rgba_srgb.is_empty() || self.width == 0 || self.height == 0 {
            return [1.0, 1.0, 1.0, 1.0];
        }
        let (fu, fv) = if tiling {
            (u.rem_euclid(1.0), v.rem_euclid(1.0))
        } else {
            if u < 0.0 || u > 1.0 || v < 0.0 || v > 1.0 {
                return [1.0, 1.0, 1.0, 1.0];
            }
            (u.clamp(0.0, 0.9999), v.clamp(0.0, 0.9999))
        };
        let x = (fu * self.width as f32) as u32;
        let y = (fv * self.height as f32) as u32;
        let idx = ((y.min(self.height - 1) * self.width + x.min(self.width - 1)) * 4) as usize;
        [
            self.rgba_srgb[idx] as f32 / 255.0,
            self.rgba_srgb[idx + 1] as f32 / 255.0,
            self.rgba_srgb[idx + 2] as f32 / 255.0,
            self.rgba_srgb[idx + 3] as f32 / 255.0,
        ]
    }
}

pub enum PreparedTextureData {
    Image {
        name: String,
        raw_bytes: Vec<u8>,
        width: u32,
        height: u32,
        has_alpha: bool,
        rgba_flipped: Vec<u8>,
        sample: Arc<BakedTextureSample>,
    },
    Gif {
        name: String,
        raw_bytes: Vec<u8>,
        width: u32,
        height: u32,
        has_alpha: bool,
        frames: Vec<(Vec<u8>, u32)>,
        sample: Arc<BakedTextureSample>,
    },
    VideoFile {
        name: String,
        disk_path: PathBuf,
    },
    AudioFile {
        name: String,
        disk_path: PathBuf,
    },
    RawMemoryFallback {
        name: String,
        raw_bytes: Vec<u8>,
    },
}

pub struct TextureManager {
    textures: HashMap<String, TextureInfo>,
    reverse_lookup: HashMap<u32, String>,
    raw_data: HashMap<String, Vec<u8>>,
    video_file_paths: HashMap<String, PathBuf>,
    audio_file_paths: HashMap<String, PathBuf>,
    cpu_samples: HashMap<String, std::sync::Arc<BakedTextureSample>>,
    white_tex_id: Option<u32>,
    pub animated_textures: Vec<AnimatedTexture>,
    pub video_textures: HashMap<String, VideoTexture>,
    pub audio_sources: HashMap<String, AudioSourceEntry>,
}

impl TextureManager {
    pub fn new() -> Self {
        Self {
            textures: HashMap::new(),
            reverse_lookup: HashMap::new(),
            raw_data: HashMap::new(),
            video_file_paths: HashMap::new(),
            audio_file_paths: HashMap::new(),
            cpu_samples: HashMap::new(),
            white_tex_id: None,
            animated_textures: Vec::new(),
            video_textures: HashMap::new(),
            audio_sources: HashMap::new(),
        }
    }

    pub fn register_video_file(&mut self, key: &str, path: PathBuf) {
        let slash_key = key.replace('\\', "/");
        self.video_file_paths.insert(slash_key, path.clone());
        self.video_file_paths.insert(key.to_string(), path);
    }

    pub fn get_video_file_path(&self, key: &str) -> Option<&PathBuf> {
        if let Some(p) = self.video_file_paths.get(key) {
            return Some(p);
        }
        let slash_key = key.replace('\\', "/");
        self.video_file_paths.get(&slash_key)
    }

    pub fn is_video_texture(&self, key: &str) -> bool {
        let slash = key.replace('\\', "/");
        is_video_extension(&slash)
            || self.video_textures.contains_key(key)
            || self.video_textures.contains_key(&slash)
            || self.video_file_paths.contains_key(key)
            || self.video_file_paths.contains_key(&slash)
    }

    pub fn get_video_playback_info(&self, key: &str) -> Option<(PathBuf, f32)> {
        let slash = key.replace('\\', "/");
        if let Some(vt) = self
            .video_textures
            .get(key)
            .or_else(|| self.video_textures.get(&slash))
        {
            let pcm = vt.audio_pcm_path()?;
            return Some((pcm, vt.playback_time_sec));
        }
        if let Some(vp) = self.get_video_file_path(key) {
            for vt in self.video_textures.values() {
                if &vt.disk_path == vp {
                    let pcm = vt.audio_pcm_path()?;
                    return Some((pcm, vt.playback_time_sec));
                }
            }
        }
        None
    }

    pub fn register_audio_file(&mut self, key: &str, path: PathBuf) {
        let slash_key = key.replace('\\', "/");
        self.audio_file_paths.insert(slash_key, path.clone());
        self.audio_file_paths.insert(key.to_string(), path);
    }

    pub fn get_audio_file_path(&self, key: &str) -> Option<&PathBuf> {
        if let Some(p) = self.audio_file_paths.get(key) {
            return Some(p);
        }
        let slash_key = key.replace('\\', "/");
        self.audio_file_paths.get(&slash_key)
    }

    pub fn is_audio_texture(&self, key: &str) -> bool {
        let slash = key.replace('\\', "/");
        is_audio_extension(&slash)
            || self.audio_sources.contains_key(key)
            || self.audio_sources.contains_key(&slash)
            || self.audio_file_paths.contains_key(key)
            || self.audio_file_paths.contains_key(&slash)
    }

    pub fn get_audio_pcm_path(&self, key: &str) -> Option<PathBuf> {
        let slash = key.replace('\\', "/");
        if let Some(entry) = self
            .audio_sources
            .get(key)
            .or_else(|| self.audio_sources.get(&slash))
        {
            return entry.audio_pcm_path();
        }
        if let Some(ap) = self.get_audio_file_path(key) {
            for entry in self.audio_sources.values() {
                if &entry.disk_path == ap {
                    return entry.audio_pcm_path();
                }
            }
        }
        None
    }

    pub fn load_audio_from_file(&mut self, key: &str, disk_path: &Path) -> Option<u32> {
        let norm_key = key.replace('\\', "/");
        if let Some(info) = self.textures.get(&norm_key).copied() {
            if self.audio_sources.contains_key(&norm_key) {
                self.textures.insert(key.to_string(), info);
                return Some(info.id);
            }
        }
        if !disk_path.is_file() {
            return None;
        }
        let white_id = self.get_white_texture();
        let info = TextureInfo {
            id: white_id,
            width: 2,
            height: 2,
            has_alpha: false,
        };
        let existing_entry = self
            .audio_sources
            .values()
            .find(|e| e.disk_path == disk_path)
            .cloned();
        let entry = existing_entry.or_else(|| AudioSourceEntry::start_with_hint(disk_path.to_path_buf(), Some(key)))?;
        self.register_audio_file(&norm_key, disk_path.to_path_buf());
        self.register_audio_file(key, disk_path.to_path_buf());
        self.textures.insert(norm_key.clone(), info);
        self.textures.insert(key.to_string(), info);
        self.audio_sources.insert(norm_key, entry.clone());
        self.audio_sources.insert(key.to_string(), entry);
        Some(white_id)
    }

    pub fn load_audio_from_memory(&mut self, key: &str, bytes: &[u8]) -> Option<u32> {
        let norm_key = key.replace('\\', "/");
        self.register_raw_data(key, bytes.to_vec());
        self.register_raw_data(&norm_key, bytes.to_vec());
        if let Some(info) = self.textures.get(&norm_key).copied() {
            if self.audio_sources.contains_key(&norm_key) {
                return Some(info.id);
            }
        }
        let dir = std::env::temp_dir().join("anterio_project_audio");
        let _ = std::fs::create_dir_all(&dir);
        let mut h = Sha256::new();
        h.update(bytes);
        let hex: String = h
            .finalize()
            .iter()
            .take(16)
            .map(|b| format!("{:02x}", b))
            .collect();
        let ext = Path::new(&norm_key)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|s| !s.is_empty() && s.len() <= 8)
            .unwrap_or("wav");
        let tmp_path = dir.join(format!("aud_mem_{}.{}", hex, ext));
        if !tmp_path.is_file() || std::fs::metadata(&tmp_path).map_or(0, |m| m.len()) != bytes.len() as u64 {
            if std::fs::write(&tmp_path, bytes).is_err() {
                return None;
            }
        }
        self.load_audio_from_file(key, &tmp_path)
    }

    pub fn alias_texture_key(&mut self, old_key: &str, new_key: &str) {
        let old_slash = old_key.replace('\\', "/");
        let new_slash = new_key.replace('\\', "/");
        if old_slash == new_slash {
            return;
        }

        let canon_old = {
            let p = PathBuf::from(old_key);
            if p.exists() {
                p.canonicalize().unwrap_or(p).to_string_lossy().to_string()
            } else {
                old_slash.clone()
            }
        };

        let info_opt = self
            .textures
            .get(old_key)
            .or_else(|| self.textures.get(&old_slash))
            .or_else(|| self.textures.get(&canon_old))
            .copied();
        if let Some(info) = info_opt {
            self.textures.insert(new_key.to_string(), info);
            self.textures.insert(new_slash.clone(), info);
        }

        if let Some(raw) = self
            .raw_data
            .get(old_key)
            .or_else(|| self.raw_data.get(&old_slash))
            .or_else(|| self.raw_data.get(&canon_old))
            .cloned()
        {
            self.register_raw_data(new_key, raw);
        }

        if let Some(smp) = self
            .cpu_samples
            .get(old_key)
            .or_else(|| self.cpu_samples.get(&old_slash))
            .or_else(|| self.cpu_samples.get(&canon_old))
            .cloned()
        {
            self.register_cpu_sample(new_key, smp);
        }

        if let Some(vp) = self
            .video_file_paths
            .get(old_key)
            .or_else(|| self.video_file_paths.get(&old_slash))
            .or_else(|| self.video_file_paths.get(&canon_old))
            .cloned()
        {
            self.register_video_file(new_key, vp);
        }

        if let Some(ap) = self
            .audio_file_paths
            .get(old_key)
            .or_else(|| self.audio_file_paths.get(&old_slash))
            .or_else(|| self.audio_file_paths.get(&canon_old))
            .cloned()
        {
            self.register_audio_file(new_key, ap);
        }

        if let Some(aud_entry) = self
            .audio_sources
            .get(old_key)
            .or_else(|| self.audio_sources.get(&old_slash))
            .or_else(|| self.audio_sources.get(&canon_old))
            .cloned()
        {
            self.audio_sources.insert(new_key.to_string(), aud_entry.clone());
            self.audio_sources.insert(new_slash, aud_entry);
        }
    }

    pub fn sync_network_media_clock(&mut self, server_clock_sec: f64) {
        for vt in self.video_textures.values_mut() {
            if vt.duration_sec <= 0.5 {
                continue;
            }
            let expected = (server_clock_sec.rem_euclid(vt.duration_sec as f64)) as f32;
            let df = (expected - vt.playback_time_sec).rem_euclid(vt.duration_sec);
            let db = (vt.playback_time_sec - expected).rem_euclid(vt.duration_sec);
            if df.min(db) > 1.2 {
                vt.seek_to(expected);
            }
        }
    }

    pub fn load_video_from_file(&mut self, key: &str, disk_path: &Path) -> Option<u32> {
        self.load_video_from_file_at(key, disk_path, 0.0)
    }

    pub fn load_video_from_file_at(
        &mut self,
        key: &str,
        disk_path: &Path,
        start_offset_sec: f32,
    ) -> Option<u32> {
        let norm_key = key.replace('\\', "/");
        if let Some(info) = self.textures.get(&norm_key).copied() {
            self.textures.insert(key.to_string(), info);
            return Some(info.id);
        }
        if !disk_path.is_file() {
            return None;
        }
        let existing_match = self
            .video_textures
            .iter()
            .find(|(_, vt)| vt.disk_path == disk_path)
            .map(|(k, _)| k.clone());
        if let Some(existing_key) = existing_match {
            if let Some(info) = self.textures.get(&existing_key).copied() {
                self.register_video_file(&norm_key, disk_path.to_path_buf());
                self.register_video_file(key, disk_path.to_path_buf());
                self.textures.insert(norm_key, info);
                self.textures.insert(key.to_string(), info);
                if let Some(smp) = self.cpu_samples.get(&existing_key).cloned() {
                    self.register_cpu_sample(key, smp);
                }
                return Some(info.id);
            }
        }
        let vt = VideoTexture::start_at_offset(
            disk_path.to_path_buf(),
            960,
            true,
            gl::REPEAT,
            start_offset_sec,
        )?;
        let tex_id = vt.tex_id;
        let info = TextureInfo {
            id: tex_id,
            width: vt.width,
            height: vt.height,
            has_alpha: vt.has_alpha,
        };
        let sample = std::sync::Arc::new(BakedTextureSample {
            width: 1,
            height: 1,
            has_alpha: vt.has_alpha,
            rgba_srgb: vec![200, 200, 200, 255],
        });
        self.register_cpu_sample(&norm_key, std::sync::Arc::clone(&sample));
        self.register_cpu_sample(key, sample);
        self.register_video_file(&norm_key, disk_path.to_path_buf());
        self.register_video_file(key, disk_path.to_path_buf());
        self.textures.insert(norm_key.clone(), info);
        self.textures.insert(key.to_string(), info);
        self.reverse_lookup.insert(tex_id, norm_key.clone());
        self.video_textures.insert(norm_key, vt);
        Some(tex_id)
    }

    pub fn export_cpu_samples(&self) -> HashMap<String, std::sync::Arc<BakedTextureSample>> {
        self.cpu_samples.clone()
    }

    pub fn get_raw_data(&self, key: &str) -> Option<&[u8]> {
        if let Some(data) = self.raw_data.get(key) {
            return Some(data.as_slice());
        }
        let slash_key = key.replace('\\', "/");
        if let Some(data) = self.raw_data.get(&slash_key) {
            return Some(data.as_slice());
        }
        let backslash_key = key.replace('/', "\\");
        if let Some(data) = self.raw_data.get(&backslash_key) {
            return Some(data.as_slice());
        }
        None
    }

    pub fn register_raw_data(&mut self, key: &str, data: Vec<u8>) {
        let slash_key = key.replace('\\', "/");
        self.raw_data.insert(slash_key.clone(), data.clone());
        self.raw_data.insert(key.to_string(), data);
    }

    pub fn register_cpu_sample(&mut self, key: &str, sample: std::sync::Arc<BakedTextureSample>) {
        let slash_key = key.replace('\\', "/");
        self.cpu_samples.insert(slash_key, std::sync::Arc::clone(&sample));
        self.cpu_samples.insert(key.to_string(), sample);
    }

    pub fn get_white_texture(&mut self) -> u32 {
        if let Some(id) = self.white_tex_id {
            return id;
        }
        let white_pixels = [255u8; 2 * 2 * 4];
        let id = upload_rgba_to_gpu(2, 2, &white_pixels, gl::CLAMP_TO_EDGE);
        self.white_tex_id = Some(id);
        id
    }

    pub fn update(&mut self, dt: f32) {
        for anim in &mut self.animated_textures {
            anim.update(dt);
        }
        for vid in self.video_textures.values_mut() {
            vid.update(dt);
        }
    }

    pub fn get_texture_path_by_id(&self, tex_id: u32) -> Option<&str> {
        self.reverse_lookup.get(&tex_id).map(|s| s.as_str())
    }

    pub fn get_texture_info(&self, name_or_path: &str) -> Option<&TextureInfo> {
        if let Some(info) = self.textures.get(name_or_path) {
            return Some(info);
        }
        let slash_key = name_or_path.replace('\\', "/");
        self.textures.get(&slash_key)
    }

    pub fn clear_all(&mut self) {
        for entry in self.audio_sources.values() {
            entry.stop();
        }
        if gl::DeleteTextures::is_loaded() {
            let mut ids: Vec<u32> = self.reverse_lookup.keys().copied().collect();
            ids.sort_unstable();
            ids.dedup();
            if !ids.is_empty() {
                unsafe {
                    gl::DeleteTextures(ids.len() as i32, ids.as_ptr());
                }
            }
        }
        self.textures.clear();
        self.reverse_lookup.clear();
        self.raw_data.clear();
        self.video_file_paths.clear();
        self.audio_file_paths.clear();
        self.cpu_samples.clear();
        self.animated_textures.clear();
        self.video_textures.clear();
        self.audio_sources.clear();
    }

    pub fn load_from_file(&mut self, filepath: &str) -> Option<u32> {
        if let Some(tex) = self.textures.get(filepath) {
            return Some(tex.id);
        }
        let slash_key = filepath.replace('\\', "/");
        if let Some(&tex) = self.textures.get(&slash_key) {
            self.textures.insert(filepath.to_string(), tex);
            return Some(tex.id);
        }

        if filepath.starts_with("net_tex://") || slash_key.starts_with("net_tex://") {
            if let Some(vpath) = self
                .get_video_file_path(filepath)
                .or_else(|| self.get_video_file_path(&slash_key))
                .cloned()
            {
                return self.load_video_from_file(&slash_key, &vpath);
            }
            if let Some(apath) = self
                .get_audio_file_path(filepath)
                .or_else(|| self.get_audio_file_path(&slash_key))
                .cloned()
            {
                return self.load_audio_from_file(&slash_key, &apath);
            }
            if let Some(raw) = self
                .get_raw_data(filepath)
                .or_else(|| self.get_raw_data(&slash_key))
                .map(|b| b.to_vec())
            {
                return self.load_from_memory(&slash_key, &raw);
            }
            return Some(self.get_white_texture());
        }

        let path = PathBuf::from(filepath);
        let norm_key = path.canonicalize().unwrap_or(path.clone()).to_string_lossy().to_string();

        if let Some(&tex) = self.textures.get(&norm_key) {
            self.textures.insert(filepath.to_string(), tex);
            if let Some(smp) = self.cpu_samples.get(&norm_key).cloned() {
                self.register_cpu_sample(filepath, smp);
            }
            return Some(tex.id);
        }

        if is_video_extension(filepath) && path.is_file() {
            let tid = self.load_video_from_file(&norm_key, &path)?;
            if let Some(&info) = self.textures.get(&norm_key) {
                self.textures.insert(filepath.to_string(), info);
                self.register_video_file(filepath, path);
            }
            return Some(tid);
        }

        if is_audio_extension(filepath) && path.is_file() {
            let tid = self.load_audio_from_file(&norm_key, &path)?;
            self.alias_texture_key(&norm_key, filepath);
            return Some(tid);
        }

        if let Ok(file_data) = std::fs::read(&path) {
            self.register_raw_data(filepath, file_data.clone());
            self.register_raw_data(&norm_key, file_data.clone());

            let looks_like_gif = is_gif_extension(filepath)
                || file_data.starts_with(b"GIF87a")
                || file_data.starts_with(b"GIF89a");
            if looks_like_gif {
                if let Some(id) = self.load_gif_content(&norm_key, &file_data) {
                    let info = *self.textures.get(&norm_key).unwrap();
                    self.textures.insert(filepath.to_string(), info);
                    if let Some(smp) = self.cpu_samples.get(&norm_key).cloned() {
                        self.register_cpu_sample(filepath, smp);
                    }
                    return Some(id);
                }
            }

            match decode_image_bytes_with_hint(filepath, &file_data) {
                Ok(img) => {
                    let rgba = img.flipv().to_rgba8();
                    let (w, h) = rgba.dimensions();
                    let has_alpha = rgba.as_raw().chunks_exact(4).any(|px| px[3] < 250);
                    let sample = std::sync::Arc::new(BakedTextureSample::from_rgba_full(
                        w,
                        h,
                        rgba.as_raw(),
                        has_alpha,
                    ));
                    self.register_cpu_sample(&norm_key, std::sync::Arc::clone(&sample));
                    self.register_cpu_sample(filepath, sample);

                    let tex_id = upload_rgba_to_gpu(w, h, &rgba, gl::REPEAT);

                    let info = TextureInfo { id: tex_id, width: w, height: h, has_alpha };
                    self.textures.insert(norm_key.clone(), info);
                    self.textures.insert(filepath.to_string(), info);
                    self.reverse_lookup.insert(tex_id, norm_key);

                    Some(tex_id)
                }
                Err(e) => {
                    eprintln!("Failed to load texture {}: {}", filepath, e);
                    None
                }
            }
        } else {
            eprintln!("Failed to read texture file: {}", filepath);
            None
        }
    }

    pub fn load_prepared_texture(&mut self, prep: PreparedTextureData) -> Option<u32> {
        match prep {
            PreparedTextureData::VideoFile { name, disk_path } => {
                self.load_video_from_file(&name, &disk_path)
            }
            PreparedTextureData::AudioFile { name, disk_path } => {
                self.load_audio_from_file(&name, &disk_path)
            }
            PreparedTextureData::RawMemoryFallback { name, raw_bytes } => {
                self.load_from_memory(&name, &raw_bytes)
            }
            PreparedTextureData::Image {
                name,
                raw_bytes,
                width,
                height,
                has_alpha,
                rgba_flipped,
                sample,
            } => {
                let norm_name = name.replace('\\', "/");
                self.register_raw_data(&name, raw_bytes.clone());
                self.register_raw_data(&norm_name, raw_bytes);
                if let Some(tex) = self.textures.get(&norm_name) {
                    return Some(tex.id);
                }
                self.register_cpu_sample(&name, Arc::clone(&sample));
                self.register_cpu_sample(&norm_name, sample);
                let tex_id = upload_rgba_to_gpu(width, height, &rgba_flipped, gl::REPEAT);
                let info = TextureInfo {
                    id: tex_id,
                    width,
                    height,
                    has_alpha,
                };
                self.textures.insert(name.clone(), info);
                self.textures.insert(norm_name, info);
                self.reverse_lookup.insert(tex_id, name);
                Some(tex_id)
            }
            PreparedTextureData::Gif {
                name,
                raw_bytes,
                width,
                height,
                has_alpha,
                frames,
                sample,
            } => {
                let norm_name = name.replace('\\', "/");
                self.register_raw_data(&name, raw_bytes.clone());
                self.register_raw_data(&norm_name, raw_bytes);
                if let Some(tex) = self.textures.get(&norm_name) {
                    return Some(tex.id);
                }
                if frames.is_empty() {
                    return None;
                }
                self.register_cpu_sample(&norm_name, Arc::clone(&sample));
                self.register_cpu_sample(&name, sample);
                let tex_id = upload_rgba_to_gpu(width, height, &frames[0].0, gl::REPEAT);
                if frames.len() > 1 {
                    self.animated_textures.push(AnimatedTexture {
                        tex_id,
                        width,
                        height,
                        frames,
                        current_frame: 0,
                        timer: 0.0,
                    });
                }
                let info = TextureInfo {
                    id: tex_id,
                    width,
                    height,
                    has_alpha,
                };
                self.textures.insert(name.clone(), info);
                self.textures.insert(norm_name.clone(), info);
                self.reverse_lookup.insert(tex_id, norm_name);
                Some(tex_id)
            }
        }
    }

    pub fn load_from_memory(&mut self, name: &str, bytes: &[u8]) -> Option<u32> {
        let norm_name = name.replace('\\', "/");
        self.register_raw_data(name, bytes.to_vec());
        self.register_raw_data(&norm_name, bytes.to_vec());

        if let Some(tex) = self.textures.get(name) {
            return Some(tex.id);
        }
        if let Some(tex) = self.textures.get(&norm_name) {
            return Some(tex.id);
        }

        if is_audio_extension(&norm_name) {
            return self.load_audio_from_memory(name, bytes);
        }

        let looks_like_gif = is_gif_extension(&norm_name)
            || bytes.starts_with(b"GIF87a")
            || bytes.starts_with(b"GIF89a");
        if looks_like_gif {
            if let Some(id) = self.load_gif_content(&norm_name, bytes) {
                if let Some(&info) = self.textures.get(&norm_name) {
                    self.textures.insert(name.to_string(), info);
                }
                return Some(id);
            }
        }

        match decode_image_bytes_with_hint(&norm_name, bytes) {
            Ok(img) => {
                let rgba = img.flipv().to_rgba8();
                let (w, h) = rgba.dimensions();
                let has_alpha = rgba.as_raw().chunks_exact(4).any(|px| px[3] < 250);
                let sample = std::sync::Arc::new(BakedTextureSample::from_rgba_full(
                    w,
                    h,
                    rgba.as_raw(),
                    has_alpha,
                ));
                self.register_cpu_sample(name, std::sync::Arc::clone(&sample));
                self.register_cpu_sample(&norm_name, sample);

                let tex_id = upload_rgba_to_gpu(w, h, &rgba, gl::REPEAT);

                let info = TextureInfo { id: tex_id, width: w, height: h, has_alpha };
                self.textures.insert(name.to_string(), info);
                self.textures.insert(norm_name, info);
                self.reverse_lookup.insert(tex_id, name.to_string());
                Some(tex_id)
            }
            Err(e) => {
                eprintln!("Failed to load texture from memory {}: {}", name, e);
                None
            }
        }
    }

    fn load_gif_content(&mut self, name_key: &str, bytes: &[u8]) -> Option<u32> {
        use std::io::Cursor;
        let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
        use image::AnimationDecoder;
        let frames = decoder.into_frames().collect_frames().ok()?;

        if frames.is_empty() {
            return None;
        }

        let first_frame = &frames[0];
        let w = first_frame.buffer().width();
        let h = first_frame.buffer().height();

        let mut anim_frames = Vec::new();
        let mut has_alpha = false;
        for frame in frames {
            let (num, denom) = frame.delay().numer_denom_ms();
            let delay_ms = if denom > 0 { (num / denom).max(20) } else { 100 };
            let mut buf = frame.into_buffer();
            image::imageops::flip_vertical_in_place(&mut buf);
            let raw = buf.into_raw();
            if !has_alpha && raw.chunks_exact(4).any(|px| px[3] < 250) {
                has_alpha = true;
            }
            anim_frames.push((raw, delay_ms));
        }

        let sample = std::sync::Arc::new(BakedTextureSample::from_rgba_full(
            w,
            h,
            &anim_frames[0].0,
            has_alpha,
        ));
        self.register_cpu_sample(name_key, sample);

        let tex_id = upload_rgba_to_gpu(w, h, &anim_frames[0].0, gl::REPEAT);

        if anim_frames.len() > 1 {
            let anim = AnimatedTexture {
                tex_id,
                width: w,
                height: h,
                frames: anim_frames,
                current_frame: 0,
                timer: 0.0,
            };
            self.animated_textures.push(anim);
        }

        let info = TextureInfo { id: tex_id, width: w, height: h, has_alpha };
        self.textures.insert(name_key.to_string(), info);
        self.reverse_lookup.insert(tex_id, name_key.to_string());

        Some(tex_id)
    }
}

impl Drop for TextureManager {
    fn drop(&mut self) {
        self.clear_all();
        if let Some(id) = self.white_tex_id.take() {
            if gl::DeleteTextures::is_loaded() {
                unsafe { gl::DeleteTextures(1, &id); }
            }
        }
    }
}

use std::sync::atomic::Ordering;
static MOCK_TEX_ID: AtomicU32 = AtomicU32::new(100);

pub fn upload_rgba_to_gpu(w: u32, h: u32, data: &[u8], wrap_mode: u32) -> u32 {
    if !gl::GenTextures::is_loaded() {
        return MOCK_TEX_ID.fetch_add(1, Ordering::Relaxed);
    }

    let mut tex_id = 0;
    unsafe {
        gl::GenTextures(1, &mut tex_id);
        gl::BindTexture(gl::TEXTURE_2D, tex_id);
        gl::TexImage2D(
            gl::TEXTURE_2D,
            0,
            gl::RGBA as i32,
            w as i32,
            h as i32,
            0,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            data.as_ptr() as *const c_void,
        );
        gl::GenerateMipmap(gl::TEXTURE_2D);

        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR_MIPMAP_LINEAR as i32);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, wrap_mode as i32);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, wrap_mode as i32);

        gl::BindTexture(gl::TEXTURE_2D, 0);
    }
    tex_id
}

pub fn upload_rgba_to_gpu_linear(w: u32, h: u32, data: &[u8], wrap_mode: u32) -> u32 {
    if !gl::GenTextures::is_loaded() {
        return MOCK_TEX_ID.fetch_add(1, Ordering::Relaxed);
    }

    let mut tex_id = 0;
    unsafe {
        gl::GenTextures(1, &mut tex_id);
        gl::BindTexture(gl::TEXTURE_2D, tex_id);
        gl::TexImage2D(
            gl::TEXTURE_2D,
            0,
            gl::RGBA as i32,
            w as i32,
            h as i32,
            0,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            data.as_ptr() as *const c_void,
        );
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, wrap_mode as i32);
        gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, wrap_mode as i32);
        gl::BindTexture(gl::TEXTURE_2D, 0);
    }
    tex_id
}

pub fn generate_noise_texture_rgba() -> (u32, u32, Vec<u8>) {
    let width = 512usize;
    let height = 512usize;
    let mut data = vec![0u8; width * height * 4];

    let mut state: u64 = 0x853c49e6748fea9b;
    let mut xorshift64 = || -> u64 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };

    for i in 0..(width * height) {
        let v = 225 + (xorshift64() % 31) as u8;
        data[i * 4] = v;
        data[i * 4 + 1] = v;
        data[i * 4 + 2] = v;
        data[i * 4 + 3] = 255;
    }
    (width as u32, height as u32, data)
}

pub fn create_noise_texture() -> u32 {
    let (width, height, data) = generate_noise_texture_rgba();
    upload_rgba_to_gpu_linear(width, height, &data, gl::REPEAT)
}

pub fn generate_circle_texture_rgba(color: Vec4, size: u32, hardness: f32, noise_strength: f32) -> Vec<u8> {
    let mut img = vec![0u8; (size * size * 4) as usize];
    let max_radius = 0.95;
    let core_radius = max_radius * hardness;

    let mut seed: u64 = 987654321;
    let mut rand_f = || -> f32 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((seed >> 32) as u32 as f32) / (u32::MAX as f32)
    };

    let w = size as usize;
    let h = size as usize;
    let mut noise_field = Vec::new();

    if noise_strength > 0.0 {
        let make_grads = |res: usize, rf: &mut dyn FnMut() -> f32| -> Vec<(f32, f32)> {
            let mut g = Vec::with_capacity(res * res);
            for _ in 0..(res * res) {
                let a = rf() * std::f32::consts::TAU;
                g.push((a.cos(), a.sin()));
            }
            g
        };

        let res_low = 6usize;
        let res_mid = 11usize;
        let grads_low = make_grads(res_low, &mut rand_f);
        let grads_mid = make_grads(res_mid, &mut rand_f);

        #[inline]
        fn quintic(t: f32) -> f32 {
            t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
        }

        let sample_perlin = |grads: &[(f32, f32)], res: usize, u: f32, v: f32| -> f32 {
            let gx = u.clamp(0.0, 1.0) * (res - 1) as f32;
            let gy = v.clamp(0.0, 1.0) * (res - 1) as f32;
            let x0 = (gx as usize).min(res - 2);
            let y0 = (gy as usize).min(res - 2);
            let x1 = x0 + 1;
            let y1 = y0 + 1;
            let fx = gx - x0 as f32;
            let fy = gy - y0 as f32;

            let g00 = grads[y0 * res + x0];
            let g10 = grads[y0 * res + x1];
            let g01 = grads[y1 * res + x0];
            let g11 = grads[y1 * res + x1];

            let d00 = g00.0 * fx + g00.1 * fy;
            let d10 = g10.0 * (fx - 1.0) + g10.1 * fy;
            let d01 = g01.0 * fx + g01.1 * (fy - 1.0);
            let d11 = g11.0 * (fx - 1.0) + g11.1 * (fy - 1.0);

            let sx = quintic(fx);
            let sy = quintic(fy);
            let nx0 = d00 + (d10 - d00) * sx;
            let nx1 = d01 + (d11 - d01) * sx;
            (nx0 + (nx1 - nx0) * sy) * 0.72 + 0.5
        };

        let mut buf_a = vec![0.0f32; w * h];
        let mut buf_b = vec![0.0f32; w * h];
        for y in 0..h {
            let v = y as f32 / (h.max(2) - 1) as f32;
            for x in 0..w {
                let u = x as f32 / (w.max(2) - 1) as f32;
                let n1 = sample_perlin(&grads_low, res_low, u, v);
                let n2 = sample_perlin(&grads_mid, res_mid, u, v);
                buf_a[y * w + x] = n1 * 0.65 + n2 * 0.35;
            }
        }

        // Двойной разделимый blur (аппроксимация Гауссова размытия) — сохраняет крупный размер, но полностью сглаживает границы
        let blur_r = (w / 38).max(4);
        let box_blur_h = |src: &[f32], dst: &mut [f32], width: usize, height: usize, r: usize| {
            let denom = (2 * r + 1) as f32;
            for y in 0..height {
                let row = &src[y * width..(y + 1) * width];
                let out = &mut dst[y * width..(y + 1) * width];
                let mut sum = 0.0f32;
                for k in -(r as isize)..=(r as isize) {
                    let sx = k.clamp(0, (width - 1) as isize) as usize;
                    sum += row[sx];
                }
                for x in 0..width {
                    out[x] = sum / denom;
                    let add_x = (x + r + 1).min(width - 1);
                    let sub_x = x.saturating_sub(r);
                    sum += row[add_x] - row[sub_x];
                }
            }
        };
        let box_blur_v = |src: &[f32], dst: &mut [f32], width: usize, height: usize, r: usize| {
            let denom = (2 * r + 1) as f32;
            for x in 0..width {
                let mut sum = 0.0f32;
                for k in -(r as isize)..=(r as isize) {
                    let sy = k.clamp(0, (height - 1) as isize) as usize;
                    sum += src[sy * width + x];
                }
                for y in 0..height {
                    dst[y * width + x] = sum / denom;
                    let add_y = (y + r + 1).min(height - 1);
                    let sub_y = y.saturating_sub(r);
                    sum += src[add_y * width + x] - src[sub_y * width + x];
                }
            }
        };

        box_blur_h(&buf_a, &mut buf_b, w, h, blur_r);
        box_blur_v(&buf_b, &mut buf_a, w, h, blur_r);
        box_blur_h(&buf_a, &mut buf_b, w, h, blur_r);
        box_blur_v(&buf_b, &mut buf_a, w, h, blur_r);
        noise_field = buf_a;
    }

    for y in 0..size {
        let v = y as f32 / (size.max(2) - 1) as f32;
        let ny = v * 2.0 - 1.0;

        for x in 0..size {
            let u = x as f32 / (size.max(2) - 1) as f32;
            let nx = u * 2.0 - 1.0;

            let dist = (nx * nx + ny * ny).sqrt();
            let mut alpha = ((max_radius - dist) / (max_radius - core_radius)).clamp(0.0, 1.0);
            alpha = alpha * alpha * (3.0 - 2.0 * alpha);

            let blend = if noise_strength > 0.0 {
                let fbm = noise_field[y as usize * w + x as usize];
                let noise_val = (0.35 + fbm * 0.90).clamp(0.30, 1.08);
                ((1.0 - noise_strength) + noise_val * noise_strength).clamp(0.25, 1.08)
            } else {
                1.0
            };

            let idx = ((y * size + x) * 4) as usize;
            img[idx] = (color.x * blend * 255.0).clamp(0.0, 255.0) as u8;
            img[idx + 1] = (color.y * blend * 255.0).clamp(0.0, 255.0) as u8;
            img[idx + 2] = (color.z * blend * 255.0).clamp(0.0, 255.0) as u8;
            img[idx + 3] = (alpha * color.w * 255.0).clamp(0.0, 255.0) as u8;
        }
    }

    img
}

pub fn create_circle_texture(color: Vec4, size: u32, hardness: f32, noise_strength: f32) -> u32 {
    let img = generate_circle_texture_rgba(color, size, hardness, noise_strength);
    upload_rgba_to_gpu(size, size, &img, gl::CLAMP_TO_EDGE)
}

pub fn generate_procedural_cloud_texture_rgba() -> (u32, u32, Vec<u8>) {
    let size = 1024usize;
    let mut data = vec![0u8; size * size * 4];

    let mut seed: u64 = 777999111;
    let mut rand_f = || -> f32 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((seed >> 32) as u32 as f32) / (u32::MAX as f32)
    };

    // Бесшовный тайловый 2D градиентный шум Перлина с квинтическим сглаживанием (C2):
    // полностью исключает крестообразные артефакты и швы при GL_REPEAT
    let octaves: [(usize, f32); 5] = [
        (10, 0.44),
        (20, 0.26),
        (40, 0.16),
        (80, 0.09),
        (160, 0.05),
    ];

    let mut grad_tables: Vec<(usize, f32, Vec<(f32, f32)>)> = Vec::with_capacity(octaves.len());
    for &(period, weight) in &octaves {
        let mut grads = Vec::with_capacity(period * period);
        for _ in 0..(period * period) {
            let angle = rand_f() * std::f32::consts::TAU;
            grads.push((angle.cos(), angle.sin()));
        }
        grad_tables.push((period, weight, grads));
    }

    #[inline]
    fn quintic(t: f32) -> f32 {
        t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
    }

    #[inline]
    fn sample_tileable_perlin(grads: &[(f32, f32)], period: usize, u: f32, v: f32) -> f32 {
        let gx = u * period as f32;
        let gy = v * period as f32;
        let ix = gx.floor() as usize;
        let iy = gy.floor() as usize;
        let fx = gx - ix as f32;
        let fy = gy - iy as f32;

        let x0 = ix % period;
        let y0 = iy % period;
        let x1 = (x0 + 1) % period;
        let y1 = (y0 + 1) % period;

        let g00 = grads[y0 * period + x0];
        let g10 = grads[y0 * period + x1];
        let g01 = grads[y1 * period + x0];
        let g11 = grads[y1 * period + x1];

        let d00 = g00.0 * fx + g00.1 * fy;
        let d10 = g10.0 * (fx - 1.0) + g10.1 * fy;
        let d01 = g01.0 * fx + g01.1 * (fy - 1.0);
        let d11 = g11.0 * (fx - 1.0) + g11.1 * (fy - 1.0);

        let sx = quintic(fx);
        let sy = quintic(fy);
        let nx0 = d00 + (d10 - d00) * sx;
        let nx1 = d01 + (d11 - d01) * sx;
        (nx0 + (nx1 - nx0) * sy) * 0.72 + 0.5
    }

    for y in 0..size {
        let v = y as f32 / size as f32;
        for x in 0..size {
            let u = x as f32 / size as f32;

            let mut fbm = 0.0f32;
            for (period, weight, grads) in &grad_tables {
                fbm += sample_tileable_perlin(grads, *period, u, v) * *weight;
            }

            let t = ((fbm - 0.44) / (0.76 - 0.44)).clamp(0.0, 1.0);
            let smooth_alpha = t * t * (3.0 - 2.0 * t);
            let final_alpha = (smooth_alpha * 255.0) as u8;

            let idx = (y * size + x) * 4;
            data[idx] = 255;
            data[idx + 1] = 255;
            data[idx + 2] = 255;
            data[idx + 3] = final_alpha;
        }
    }

    (size as u32, size as u32, data)
}

pub fn create_procedural_cloud_texture() -> u32 {
    let (w, h, data) = generate_procedural_cloud_texture_rgba();
    upload_rgba_to_gpu(w, h, &data, gl::REPEAT)
}