use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    if Path::new("icon.ico").exists() {
        println!("cargo:rerun-if-changed=icon.ico");
    }
    println!("cargo:rerun-if-changed=build.rs");
    generate_embedded_eos();
    generate_embedded_eos_sdk();
    generate_embedded_ffmpeg();
    generate_embedded_default_world();

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let ico_path = Path::new("icon.ico");
    if !ico_path.exists() {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_else(|_| ".".to_string()));
    let out_ico = out_dir.join("icon.ico");
    let rc_file = out_dir.join("anterio_icon.rc");
    let res_file = out_dir.join("anterio_icon.res");

    let needs_res_rebuild = if res_file.exists() {
        match (
            ico_path.metadata().and_then(|m| m.modified()),
            res_file.metadata().and_then(|m| m.modified()),
        ) {
            (Ok(ico_time), Ok(res_time)) => ico_time > res_time,
            _ => true,
        }
    } else {
        true
    };

    if !needs_res_rebuild {
        println!("cargo:rustc-link-arg-bins={}", res_file.display());
        return;
    }

    if std::fs::copy(ico_path, &out_ico).is_err() {
        return;
    }
    if std::fs::write(&rc_file, "1 ICON \"icon.ico\"\n").is_err() {
        return;
    }

    if let Some(rc_exe) = find_rc_exe() {
        let status = Command::new(&rc_exe)
            .current_dir(&out_dir)
            .arg("/nologo")
            .arg("/fo")
            .arg("anterio_icon.res")
            .arg("anterio_icon.rc")
            .status();
        if matches!(status, Ok(s) if s.success()) && res_file.exists() {
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
            return;
        }
    }

    if let Some(windres) = find_in_path("windres.exe") {
        let status = Command::new(&windres)
            .current_dir(&out_dir)
            .arg("anterio_icon.rc")
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg("anterio_icon.res")
            .status();
        if matches!(status, Ok(s) if s.success()) && res_file.exists() {
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
        }
    }
}

fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let cand = dir.join(exe_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Some(p) = find_in_path("rc.exe") {
        return Some(p);
    }

    let kits_roots = [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
    ];
    let mut candidates = Vec::new();
    for root in &kits_roots {
        let root_path = Path::new(root);
        if let Ok(entries) = std::fs::read_dir(root_path) {
            for entry in entries.flatten() {
                let p = entry.path().join("x64").join("rc.exe");
                if p.is_file() {
                    candidates.push(p);
                }
            }
        }
        let direct = root_path.join("x64").join("rc.exe");
        if direct.is_file() {
            candidates.push(direct);
        }
    }
    candidates.sort();
    candidates.pop()
}

#[derive(Default)]
struct EosBuildFields {
    product_name: String,
    product_version: String,
    product_id: String,
    sandbox_id: String,
    deployment_id: String,
    client_id: String,
    client_secret: String,
    force_relays: bool,
}

fn generate_embedded_eos() {
    if Path::new("eos_config.json").exists() {
        println!("cargo:rerun-if-changed=eos_config.json");
    }
    if Path::new("eos_config.local.json").exists() {
        println!("cargo:rerun-if-changed=eos_config.local.json");
    }
    for env_key in [
        "ANTERIO_EOS_PRODUCT_NAME",
        "ANTERIO_EOS_PRODUCT_VERSION",
        "ANTERIO_EOS_PRODUCT_ID",
        "ANTERIO_EOS_SANDBOX_ID",
        "ANTERIO_EOS_DEPLOYMENT_ID",
        "ANTERIO_EOS_CLIENT_ID",
        "ANTERIO_EOS_CLIENT_SECRET",
        "ANTERIO_EOS_FORCE_RELAYS",
    ] {
        println!("cargo:rerun-if-env-changed={}", env_key);
    }

    let mut fields = EosBuildFields {
        product_name: "Anterio".to_string(),
        product_version: "2.0.0".to_string(),
        ..Default::default()
    };

    for cfg_path in ["eos_config.local.json", "eos_config.json"] {
        if let Ok(raw) = std::fs::read_to_string(cfg_path) {
            parse_flat_eos_json(&raw, &mut fields);
            break;
        }
    }

    if let Ok(v) = env::var("ANTERIO_EOS_PRODUCT_NAME") {
        let c = clean_eos_build_val(&v);
        if !c.is_empty() {
            fields.product_name = c;
        }
    }
    if let Ok(v) = env::var("ANTERIO_EOS_PRODUCT_VERSION") {
        let c = clean_eos_build_val(&v);
        if !c.is_empty() {
            fields.product_version = c;
        }
    }
    if let Ok(v) = env::var("ANTERIO_EOS_PRODUCT_ID") {
        let c = clean_eos_build_val(&v);
        if !c.is_empty() {
            fields.product_id = c;
        }
    }
    if let Ok(v) = env::var("ANTERIO_EOS_SANDBOX_ID") {
        let c = clean_eos_build_val(&v);
        if !c.is_empty() {
            fields.sandbox_id = c;
        }
    }
    if let Ok(v) = env::var("ANTERIO_EOS_DEPLOYMENT_ID") {
        let c = clean_eos_build_val(&v);
        if !c.is_empty() {
            fields.deployment_id = c;
        }
    }
    if let Ok(v) = env::var("ANTERIO_EOS_CLIENT_ID") {
        let c = clean_eos_build_val(&v);
        if !c.is_empty() {
            fields.client_id = c;
        }
    }
    if let Ok(v) = env::var("ANTERIO_EOS_CLIENT_SECRET") {
        let c = clean_eos_build_val(&v);
        if !c.is_empty() {
            fields.client_secret = c;
        }
    }
    if let Ok(v) = env::var("ANTERIO_EOS_FORCE_RELAYS") {
        fields.force_relays = matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes");
    }

    if fields.product_name.is_empty() {
        fields.product_name = "Anterio".to_string();
    }
    if fields.product_version.is_empty() {
        fields.product_version = "2.0.0".to_string();
    }

    const MASK: [u8; 16] = [
        0x6D, 0xA3, 0x19, 0xC4, 0x5E, 0x82, 0xF1, 0x37,
        0x9B, 0x4C, 0xD2, 0x0E, 0x7A, 0xB5, 0x28, 0xE6,
    ];

    let encode_literal = |s: &str, salt: u8| -> String {
        let bytes: Vec<String> = s
            .as_bytes()
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                let enc = b ^ MASK[(i + salt as usize) & 15] ^ salt.wrapping_mul(29);
                format!("0x{:02X}", enc)
            })
            .collect();
        format!("&[{}]", bytes.join(", "))
    };

    let mask_str: Vec<String> = MASK.iter().map(|b| format!("0x{:02X}", b)).collect();
    let generated = format!(
        "pub const MASK: [u8; 16] = [{}];\n\
         pub const PRODUCT_NAME: &[u8] = {};\n\
         pub const PRODUCT_VERSION: &[u8] = {};\n\
         pub const PRODUCT_ID: &[u8] = {};\n\
         pub const SANDBOX_ID: &[u8] = {};\n\
         pub const DEPLOYMENT_ID: &[u8] = {};\n\
         pub const CLIENT_ID: &[u8] = {};\n\
         pub const CLIENT_SECRET: &[u8] = {};\n\
         pub const FORCE_RELAYS: bool = {};\n",
        mask_str.join(", "),
        encode_literal(&fields.product_name, 1),
        encode_literal(&fields.product_version, 2),
        encode_literal(&fields.product_id, 3),
        encode_literal(&fields.sandbox_id, 4),
        encode_literal(&fields.deployment_id, 5),
        encode_literal(&fields.client_id, 6),
        encode_literal(&fields.client_secret, 7),
        fields.force_relays,
    );

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_else(|_| ".".to_string()));
    let target_path = out_dir.join("embedded_eos.rs");
    let needs_write = match std::fs::read_to_string(&target_path) {
        Ok(existing) => existing != generated,
        Err(_) => true,
    };
    if needs_write {
        let _ = std::fs::write(&target_path, generated);
    }
}

fn clean_eos_build_val(s: &str) -> String {
    let trimmed = s.trim();
    let up = trimmed.to_ascii_uppercase();
    if up.is_empty()
        || up.contains("ВАШ_")
        || up.contains("YOUR_")
        || up.contains("PLACEHOLDER")
        || up == "..."
    {
        String::new()
    } else {
        trimmed.to_string()
    }
}

fn read_json_string(chars: &[char], idx: &mut usize) -> Option<String> {
    if *idx >= chars.len() || chars[*idx] != '"' {
        return None;
    }
    *idx += 1;
    let mut out = String::new();
    while *idx < chars.len() {
        let ch = chars[*idx];
        *idx += 1;
        if ch == '"' {
            return Some(out);
        }
        if ch == '\\' && *idx < chars.len() {
            let esc = chars[*idx];
            *idx += 1;
            match esc {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000C}'),
                'u' if *idx + 4 <= chars.len() => {
                    let hex: String = chars[*idx..*idx + 4].iter().collect();
                    *idx += 4;
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(uc) = char::from_u32(code) {
                            out.push(uc);
                        }
                    }
                }
                other => out.push(other),
            }
        } else {
            out.push(ch);
        }
    }
    None
}

fn parse_flat_eos_json(raw: &str, fields: &mut EosBuildFields) {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    let mut depth = 0i32;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() || ch == ',' {
            i += 1;
            continue;
        }
        if ch == '{' || ch == '[' {
            depth += 1;
            i += 1;
            continue;
        }
        if ch == '}' || ch == ']' {
            depth -= 1;
            i += 1;
            continue;
        }
        if ch == '"' {
            if let Some(key) = read_json_string(&chars, &mut i) {
                while i < chars.len() && chars[i].is_whitespace() {
                    i += 1;
                }
                if depth == 1 && i < chars.len() && chars[i] == ':' {
                    i += 1;
                    while i < chars.len() && chars[i].is_whitespace() {
                        i += 1;
                    }
                    if i < chars.len() && chars[i] == '"' {
                        if let Some(val) = read_json_string(&chars, &mut i) {
                            let clean = clean_eos_build_val(&val);
                            match key.as_str() {
                                "product_name" if !clean.is_empty() => fields.product_name = clean,
                                "product_version" if !clean.is_empty() => fields.product_version = clean,
                                "product_id" if !clean.is_empty() => fields.product_id = clean,
                                "sandbox_id" if !clean.is_empty() => fields.sandbox_id = clean,
                                "deployment_id" if !clean.is_empty() => fields.deployment_id = clean,
                                "client_id" if !clean.is_empty() => fields.client_id = clean,
                                "client_secret" if !clean.is_empty() => fields.client_secret = clean,
                                _ => {}
                            }
                        }
                    } else if chars[i..].starts_with(&['t', 'r', 'u', 'e']) {
                        if key == "force_relays" {
                            fields.force_relays = true;
                        }
                        i += 4;
                    } else if chars[i..].starts_with(&['f', 'a', 'l', 's', 'e']) {
                        if key == "force_relays" {
                            fields.force_relays = false;
                        }
                        i += 5;
                    }
                }
            }
            continue;
        }
        i += 1;
    }
}

fn generate_embedded_eos_sdk() {
    println!("cargo:rerun-if-env-changed=ANTERIO_EMBED_EOS_SDK");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let candidates: &[&str] = match target_os.as_str() {
        "windows" => &[
            "third_party/eos/windows/EOSSDK-Win64-Shipping.dll",
            "third_party/eos/EOSSDK-Win64-Shipping.dll",
            "EOSSDK-Win64-Shipping.dll",
        ],
        "linux" => &[
            "third_party/eos/linux/libEOSSDK-Linux-Shipping.so",
            "third_party/eos/libEOSSDK-Linux-Shipping.so",
            "libEOSSDK-Linux-Shipping.so",
        ],
        "macos" => &[
            "third_party/eos/macos/libEOSSDK-Mac-Shipping.dylib",
            "third_party/eos/libEOSSDK-Mac-Shipping.dylib",
            "libEOSSDK-Mac-Shipping.dylib",
        ],
        _ => &[],
    };

    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_string());
    for rel in candidates {
        if Path::new(&manifest_dir).join(rel).is_file() {
            println!("cargo:rerun-if-changed={}", rel);
        }
    }

    let is_release = env::var("PROFILE").as_deref() == Ok("release");
    let embed_flag = match env::var("ANTERIO_EMBED_EOS_SDK") {
        Ok(v) => match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => true,
            "0" | "false" | "no" => false,
            _ => is_release,
        },
        Err(_) => is_release,
    };

    let mut generated = String::from(
        "pub const EMBEDDED_EOS_SDK_BYTES: &[u8] = &[];\n\
         pub const EMBEDDED_EOS_SDK_TAG: &str = \"\";\n",
    );

    if embed_flag {
        for rel in candidates {
            let sdk_path = Path::new(&manifest_dir).join(rel);
            if sdk_path.is_file() {
                if let Some(tag) = compute_file_tag(&sdk_path) {
                    let path_str = sdk_path.to_string_lossy();
                    generated = format!(
                        "pub const EMBEDDED_EOS_SDK_BYTES: &[u8] = include_bytes!(\"{}\");\n\
                         pub const EMBEDDED_EOS_SDK_TAG: &str = \"{}\";\n",
                        escape_rust_str(&path_str),
                        tag
                    );
                    break;
                }
            }
        }
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_else(|_| ".".to_string()));
    let target_path = out_dir.join("embedded_eos_sdk.rs");
    let needs_write = match std::fs::read_to_string(&target_path) {
        Ok(existing) => existing != generated,
        Err(_) => true,
    };
    if needs_write {
        let _ = std::fs::write(&target_path, generated);
    }
}

fn compute_file_tag(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut total_len: u64 = 0;
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        total_len += n as u64;
        let mut i = 0usize;
        while i + 8 <= n {
            let v = u64::from_le_bytes([
                buf[i],
                buf[i + 1],
                buf[i + 2],
                buf[i + 3],
                buf[i + 4],
                buf[i + 5],
                buf[i + 6],
                buf[i + 7],
            ]);
            hash ^= v;
            hash = hash.wrapping_mul(0x100_0000_01b3);
            i += 8;
        }
        while i < n {
            hash ^= buf[i] as u64;
            hash = hash.wrapping_mul(0x100_0000_01b3);
            i += 1;
        }
    }
    Some(format!("{:016x}_{}", hash, total_len))
}

fn generate_embedded_ffmpeg() {
    println!("cargo:rerun-if-env-changed=ANTERIO_EMBED_FFMPEG");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let candidates: &[&str] = match target_os.as_str() {
        "windows" => &["third_party/ffmpeg/windows/ffmpeg.exe", "ffmpeg.exe"],
        "linux" => &["third_party/ffmpeg/linux/ffmpeg", "ffmpeg"],
        "macos" => &["third_party/ffmpeg/macos/ffmpeg", "ffmpeg"],
        _ => &[],
    };

    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_string());
    for rel in candidates {
        if Path::new(&manifest_dir).join(rel).is_file() {
            println!("cargo:rerun-if-changed={}", rel);
        }
    }

    let is_release = env::var("PROFILE").as_deref() == Ok("release");
    let embed_flag = match env::var("ANTERIO_EMBED_FFMPEG") {
        Ok(v) => match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => true,
            "0" | "false" | "no" => false,
            _ => is_release,
        },
        Err(_) => is_release,
    };

    let default_fname = match target_os.as_str() {
        "windows" => "ffmpeg.exe",
        _ => "ffmpeg",
    };

    let mut generated = format!(
        "pub const EMBEDDED_FFMPEG_ZLIB_BYTES: &[u8] = &[];\n\
         pub const EMBEDDED_FFMPEG_TAG: &str = \"\";\n\
         pub const EMBEDDED_FFMPEG_FILENAME: &str = \"{}\";\n",
        default_fname
    );

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_else(|_| ".".to_string()));
    let zlib_out_path = out_dir.join("embedded_ffmpeg.zlib");
    let tag_marker_path = out_dir.join("embedded_ffmpeg.tag");

    if embed_flag {
        for rel in candidates {
            let src_path = Path::new(&manifest_dir).join(rel);
            if src_path.is_file() {
                let meta_len = src_path.metadata().map(|m| m.len()).unwrap_or(0);
                if meta_len < 1024 * 1024 {
                    continue;
                }
                if let Some(tag) = compute_file_tag(&src_path) {
                    let prev_tag = std::fs::read_to_string(&tag_marker_path).unwrap_or_default();
                    let need_compress = prev_tag != tag || !zlib_out_path.is_file();
                    let ok = if need_compress {
                        compress_file_zlib(&src_path, &zlib_out_path)
                            && std::fs::write(&tag_marker_path, &tag).is_ok()
                    } else {
                        true
                    };
                    if ok && zlib_out_path.is_file() {
                        let z_str = zlib_out_path.to_string_lossy();
                        let fname = src_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(default_fname);
                        generated = format!(
                            "pub const EMBEDDED_FFMPEG_ZLIB_BYTES: &[u8] = include_bytes!(\"{}\");\n\
                             pub const EMBEDDED_FFMPEG_TAG: &str = \"{}\";\n\
                             pub const EMBEDDED_FFMPEG_FILENAME: &str = \"{}\";\n",
                            escape_rust_str(&z_str),
                            tag,
                            escape_rust_str(fname)
                        );
                        break;
                    }
                }
            }
        }
    }

    let target_path = out_dir.join("embedded_ffmpeg.rs");
    let needs_write = match std::fs::read_to_string(&target_path) {
        Ok(existing) => existing != generated,
        Err(_) => true,
    };
    if needs_write {
        let _ = std::fs::write(&target_path, generated);
    }
}

fn compress_file_zlib(src_path: &Path, dst_path: &Path) -> bool {
    use std::io::{Read, Write};
    let Ok(mut src) = std::fs::File::open(src_path) else {
        return false;
    };
    let Ok(dst) = std::fs::File::create(dst_path) else {
        return false;
    };
    let mut enc = flate2::write::ZlibEncoder::new(dst, flate2::Compression::default());
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if enc.write_all(&buf[..n]).is_err() {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    enc.finish().is_ok()
}

fn generate_embedded_default_world() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_string());
    let world_filename = "Citadel.ant";
    let src_path = Path::new(&manifest_dir).join(world_filename);
    if src_path.is_file() {
        println!("cargo:rerun-if-changed={}", world_filename);
    }

    let generated = if src_path.is_file() {
        let path_str = src_path.to_string_lossy();
        format!(
            "pub const EMBEDDED_DEFAULT_WORLD_NAME: &str = \"{}\";\n\
             pub const EMBEDDED_DEFAULT_WORLD_BYTES: &[u8] = include_bytes!(\"{}\");\n",
            escape_rust_str(world_filename),
            escape_rust_str(&path_str),
        )
    } else {
        format!(
            "pub const EMBEDDED_DEFAULT_WORLD_NAME: &str = \"{}\";\n\
             pub const EMBEDDED_DEFAULT_WORLD_BYTES: &[u8] = &[];\n",
            escape_rust_str(world_filename),
        )
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_else(|_| ".".to_string()));
    let target_path = out_dir.join("embedded_default_world.rs");
    let needs_write = match std::fs::read_to_string(&target_path) {
        Ok(existing) => existing != generated,
        Err(_) => true,
    };
    if needs_write {
        let _ = std::fs::write(&target_path, generated);
    }
}

fn escape_rust_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}