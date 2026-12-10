use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::camera::{CameraManager, CineCamData};
use crate::math::{snap_bounds_to_grid_3d, snap_entity_nearest_vertex_to_grid, snap_vec3};
use crate::net::crypto::canonical_net_tex_key;
use crate::net::ServerPlayersDatabase;
use crate::render::{
    decode_image_bytes_with_hint, hash_file_net_tex_key, is_audio_extension, is_gif_extension,
    is_video_extension, BakedTextureSample, PreparedTextureData, TextureManager,
};
use crate::scene::{Entity, EntitySnapshot, Scene};
use crate::ui::ColorHistoryEntry;

fn default_creative_mode() -> bool {
    true
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectPlayer {
    pub pos: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub lantern_radius: f32,
    #[serde(default = "default_creative_mode")]
    pub creative_mode: bool,
    pub fly_speed: f32,
    #[serde(default)]
    pub active_subspace: u8,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectEnvironment {
    pub sun_time: f32,
    pub sun_rotation: f32,
    pub sun_speed: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sun_tilt: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subspace_envs: Option<Vec<crate::config::SubspaceEnv>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subspace_envs_customized: Option<[bool; 10]>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub default_thickness: f32,
    pub fog_distance: f32,
    pub limit_fps: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProjectSceneData {
    pub version: String,
    pub player: ProjectPlayer,
    pub environment: ProjectEnvironment,
    pub entities: Vec<EntitySnapshot>,
    pub cine_cam: Option<CineCamData>,
    pub settings: ProjectSettings,
    #[serde(default)]
    pub color_history: Vec<ColorHistoryEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_players: Option<ServerPlayersDatabase>,
}

#[derive(Debug, Clone)]
pub struct IoProgressSnapshot {
    pub fraction: Option<f32>,
    pub stage_key: &'static str,
    pub done_items: u64,
    pub total_items: u64,
}

#[derive(Clone)]
pub struct IoProgressHandle {
    inner: Arc<Mutex<IoProgressSnapshot>>,
    cancel_flag: Arc<AtomicBool>,
}

impl IoProgressHandle {
    pub fn new(initial_stage: &'static str) -> Self {
        Self {
            inner: Arc::new(Mutex::new(IoProgressSnapshot {
                fraction: Some(0.0),
                stage_key: initial_stage,
                done_items: 0,
                total_items: 0,
            })),
            cancel_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn set(&self, fraction: Option<f32>, stage_key: &'static str, done_items: u64, total_items: u64) {
        if let Ok(mut g) = self.inner.lock() {
            g.fraction = fraction.map(|f| f.clamp(0.0, 1.0));
            g.stage_key = stage_key;
            g.done_items = done_items;
            g.total_items = total_items;
        }
    }

    pub fn snapshot(&self) -> IoProgressSnapshot {
        self.inner
            .lock()
            .map(|g| g.clone())
            .unwrap_or(IoProgressSnapshot {
                fraction: None,
                stage_key: "",
                done_items: 0,
                total_items: 0,
            })
    }

    pub fn cancel(&self) {
        self.cancel_flag.store(true, AtomicOrdering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(AtomicOrdering::SeqCst)
    }
}

pub struct PreparedProjectLoad {
    pub data: ProjectSceneData,
    pub entities: Vec<Entity>,
    pub active_subspace: u8,
    pub textures: Vec<PreparedTextureData>,
    pub preview_jpg: Option<Vec<u8>>,
}

pub struct ProjectFile;

impl ProjectFile {
    pub fn normalize_save_path(filepath: &str) -> String {
        let lower = filepath.to_lowercase();
        let is_plain_json = lower.ends_with(".json");
        let mut final_path = filepath.to_string();
        if !is_plain_json && !lower.ends_with(".ant") && !lower.ends_with(".zip") {
            final_path.push_str(".ant");
        }
        final_path
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_project_with_subspaces_ex(
        filepath: &str,
        scene: &mut Scene,
        cam_pos: Vec3,
        cam_yaw: f32,
        cam_pitch: f32,
        creative_mode: bool,
        fly_speed: f32,
        lantern_radius: f32,
        subspace_envs: [crate::config::SubspaceEnv; 10],
        subspace_envs_customized: [bool; 10],
        default_thickness: f32,
        fog_distance: f32,
        limit_fps: bool,
        cine_cam: &CameraManager,
        color_history: &[ColorHistoryEntry],
        texture_manager: &TextureManager,
        server_players: Option<&ServerPlayersDatabase>,
        preview_jpg: Option<&[u8]>,
    ) -> Result<(), String> {
        for ent in &mut scene.entities {
            if ent.is_identity_rot() {
                let (clean_pos, clean_scale) = snap_bounds_to_grid_3d(ent.pos, ent.scale, 0.01);
                ent.pos = clean_pos;
                ent.scale = clean_scale;
            } else {
                ent.scale = snap_vec3(ent.scale, 0.01).max(Vec3::splat(0.01));
                ent.pos = snap_entity_nearest_vertex_to_grid(
                    ent.pos,
                    ent.scale,
                    ent.rot_quat(),
                    0.01,
                );
                if ent.is_hole {
                    ent.pos.y = 0.0;
                    ent.scale.y = 0.05;
                }
            }
        }
        let snap = ProjectSaveSnapshot::from_scene(
            filepath,
            &scene.entities,
            scene.active_subspace,
            cam_pos,
            cam_yaw,
            cam_pitch,
            creative_mode,
            fly_speed,
            lantern_radius,
            subspace_envs[0].sun_time,
            subspace_envs[0].sun_rotation,
            subspace_envs[0].sun_speed,
            default_thickness,
            fog_distance,
            limit_fps,
            cine_cam.to_data(),
            color_history.to_vec(),
            texture_manager,
            server_players.cloned(),
            preview_jpg.map(|b| b.to_vec()),
        )
        .with_subspace_envs_ex(subspace_envs, subspace_envs_customized);
        snap.write_atomic()
    }

    pub fn extract_preview_jpg(filepath: &str) -> Option<Vec<u8>> {
        let mut file = File::open(filepath).ok()?;
        let mut magic = [0u8; 4];
        if file.read(&mut magic).ok()? != 4 || &magic != b"PK\x03\x04" {
            return None;
        }
        file.seek(SeekFrom::Start(0)).ok()?;
        let mut archive = ZipArchive::new(file).ok()?;
        let mut entry = archive.by_name("preview.jpg").ok()?;
        if entry.size() > 8 * 1024 * 1024 {
            return None;
        }
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut buf).ok()?;
        if buf.is_empty() {
            None
        } else {
            Some(buf)
        }
    }

    pub fn clear_preview_in_project(filepath: &str) -> Result<(), String> {
        let target_path = if Path::new(filepath).exists() {
            filepath.to_string()
        } else {
            let norm = Self::normalize_save_path(filepath);
            if Path::new(&norm).exists() {
                norm
            } else {
                return Ok(());
            }
        };
        let mut file = File::open(&target_path).map_err(|e| e.to_string())?;
        let mut magic = [0u8; 4];
        let bytes_read = file.read(&mut magic).unwrap_or(0);
        drop(file);
        if bytes_read != 4 || &magic != b"PK\x03\x04" {
            return Ok(());
        }

        let tmp_path = format!(
            "{}.{}.{}.tmp",
            target_path,
            std::process::id(),
            crate::net::crypto::generate_random_u64()
        );
        let res: Result<(), String> = (|| {
            let src_file = File::open(&target_path).map_err(|e| e.to_string())?;
            let mut archive = ZipArchive::new(src_file).map_err(|e| e.to_string())?;
            let tmp_file = File::create(&tmp_path).map_err(|e| e.to_string())?;
            let mut zip = ZipWriter::new(tmp_file);
            for i in 0..archive.len() {
                let entry = archive.by_index(i).map_err(|e| e.to_string())?;
                if entry.name().replace('\\', "/") == "preview.jpg" {
                    continue;
                }
                zip.raw_copy_file(entry).map_err(|e| e.to_string())?;
            }
            zip.finish().map_err(|e| e.to_string())?;
            Ok(())
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp_path, &target_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.to_string());
        }
        Ok(())
    }

    pub fn rename_project_file(old_path: &str, new_stem: &str) -> Result<String, String> {
        let clean_stem: String = new_stem
            .trim()
            .chars()
            .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control())
            .collect();
        if clean_stem.is_empty() {
            return Err("Invalid project name".to_string());
        }
        let old_p = Path::new(old_path);
        let ext = old_p
            .extension()
            .and_then(|e| e.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("ant");
        let parent = old_p.parent().unwrap_or_else(|| Path::new("."));
        let file_name = if clean_stem.to_lowercase().ends_with(&format!(".{}", ext.to_lowercase())) {
            clean_stem
        } else {
            format!("{}.{}", clean_stem, ext)
        };
        let new_p = parent.join(file_name);
        if new_p == old_p {
            return Ok(old_path.to_string());
        }
        if new_p.exists() {
            return Err("A file with that name already exists".to_string());
        }
        std::fs::rename(old_p, &new_p).map_err(|e| e.to_string())?;
        Ok(new_p.to_string_lossy().to_string())
    }

    /// Атомарно обновляет только запись базы игроков (`players.json` в .ant архиве или `server_players` в .json),
    /// не затрагивая геометрию `scene.json` и упакованные текстуры.
    pub fn update_players_in_project(
        filepath: &str,
        db: &ServerPlayersDatabase,
    ) -> Result<(), String> {
        let target_path = if Path::new(filepath).exists() {
            filepath.to_string()
        } else {
            let norm = Self::normalize_save_path(filepath);
            if Path::new(&norm).exists() {
                norm
            } else {
                return Ok(());
            }
        };

        let mut file = File::open(&target_path).map_err(|e| e.to_string())?;
        let mut magic = [0u8; 4];
        let bytes_read = file.read(&mut magic).unwrap_or(0);
        drop(file);

        let is_zip = bytes_read == 4 && &magic == b"PK\x03\x04";
        let tmp_path = format!(
            "{}.{}.{}.tmp",
            target_path,
            std::process::id(),
            crate::net::crypto::generate_random_u64()
        );

        let write_res: Result<(), String> = if is_zip {
            (|| {
                let src_file = File::open(&target_path).map_err(|e| e.to_string())?;
                let mut archive = ZipArchive::new(src_file).map_err(|e| e.to_string())?;
                let tmp_file = File::create(&tmp_path).map_err(|e| e.to_string())?;
                let mut zip = ZipWriter::new(tmp_file);
                let options =
                    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

                for i in 0..archive.len() {
                    let entry = archive.by_index(i).map_err(|e| e.to_string())?;
                    let norm_name = entry.name().replace('\\', "/");
                    if norm_name == "players.json" {
                        continue;
                    }
                    zip.raw_copy_file(entry).map_err(|e| e.to_string())?;
                }

                if !db.players.is_empty() {
                    let players_bytes = db.to_json_bytes()?;
                    zip.start_file("players.json", options).map_err(|e| e.to_string())?;
                    zip.write_all(&players_bytes).map_err(|e| e.to_string())?;
                }

                zip.finish().map_err(|e| e.to_string())?;
                Ok(())
            })()
        } else {
            (|| {
                let raw = std::fs::read_to_string(&target_path).map_err(|e| e.to_string())?;
                let mut data: ProjectSceneData =
                    serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                data.server_players = if db.players.is_empty() {
                    None
                } else {
                    Some(db.clone())
                };
                let json_bytes = serde_json::to_vec_pretty(&data).map_err(|e| e.to_string())?;
                let mut tmp_file = File::create(&tmp_path).map_err(|e| e.to_string())?;
                tmp_file.write_all(&json_bytes).map_err(|e| e.to_string())?;
                Ok(())
            })()
        };

        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }

        if let Err(e) = std::fs::rename(&tmp_path, &target_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.to_string());
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn load_project(
        filepath: &str,
        scene: &mut Scene,
        texture_manager: &mut TextureManager,
        cine_cam: &mut CameraManager,
    ) -> Result<ProjectSceneData, String> {
        let mut file = File::open(filepath).map_err(|e| e.to_string())?;

        // Check if file is a Zip archive by checking PK header
        let mut magic = [0u8; 4];
        let bytes_read = file.read(&mut magic).unwrap_or(0);
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;

        let is_zip = bytes_read == 4 && &magic == b"PK\x03\x04";

        if is_zip {
            let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
            let mut embedded_players: Option<ServerPlayersDatabase> = None;

            // Extract textures (streaming videos to temp disk files!) and optional embedded players.json
            for i in 0..archive.len() {
                let mut zip_file = archive.by_index(i).map_err(|e| e.to_string())?;
                let name = zip_file.name().replace('\\', "/");
                if name.starts_with("textures/") && !name.ends_with('/') {
                    if is_video_extension(&name) {
                        let tmp_dir = std::env::temp_dir().join("anterio_project_videos");
                        let _ = std::fs::create_dir_all(&tmp_dir);
                        let ext = Path::new(&name)
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("mp4");
                        let tmp_path = tmp_dir.join(format!(
                            "vid_{}_{}.{}",
                            uuid::Uuid::new_v4().simple(),
                            i,
                            ext
                        ));
                        let mut out_f = File::create(&tmp_path).map_err(|e| e.to_string())?;
                        std::io::copy(&mut zip_file, &mut out_f).map_err(|e| e.to_string())?;
                        drop(out_f);
                        texture_manager.load_video_from_file(&name, &tmp_path);
                    } else if is_audio_extension(&name) {
                        let tmp_dir = std::env::temp_dir().join("anterio_project_audio");
                        let _ = std::fs::create_dir_all(&tmp_dir);
                        let ext = Path::new(&name)
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("mp3");
                        let tmp_path = tmp_dir.join(format!(
                            "aud_{}_{}.{}",
                            uuid::Uuid::new_v4().simple(),
                            i,
                            ext
                        ));
                        let mut out_f = File::create(&tmp_path).map_err(|e| e.to_string())?;
                        std::io::copy(&mut zip_file, &mut out_f).map_err(|e| e.to_string())?;
                        drop(out_f);
                        texture_manager.load_audio_from_file(&name, &tmp_path);
                    } else {
                        let mut data = Vec::new();
                        zip_file.read_to_end(&mut data).map_err(|e| e.to_string())?;
                        texture_manager.load_from_memory(&name, &data);
                    }
                } else if name == "players.json" && !zip_file.is_dir() {
                    let mut p_bytes = Vec::new();
                    if zip_file.read_to_end(&mut p_bytes).is_ok() {
                        if let Ok(db) = ServerPlayersDatabase::from_json_bytes(&p_bytes) {
                            embedded_players = Some(db);
                        }
                    }
                }
            }

            let mut scene_json_file = archive.by_name("scene.json").map_err(|e| e.to_string())?;
            let mut json_str = String::new();
            scene_json_file.read_to_string(&mut json_str).map_err(|e| e.to_string())?;

            let mut data: ProjectSceneData = serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
            if embedded_players.is_some() {
                data.server_players = embedded_players;
            } else if data.server_players.is_none() {
                let legacy_path = ServerPlayersDatabase::legacy_players_db_path_for_project(filepath);
                if Path::new(&legacy_path).exists() {
                    let legacy_db = ServerPlayersDatabase::load_from_file(&legacy_path);
                    if !legacy_db.players.is_empty() {
                        data.server_players = Some(legacy_db);
                    }
                }
            }
            Self::apply_loaded_scene(data, scene, cine_cam)
        } else {
            // Read plain JSON directly
            let mut json_str = String::new();
            file.read_to_string(&mut json_str).map_err(|e| e.to_string())?;
            let mut data: ProjectSceneData = serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
            if data.server_players.is_none() {
                let legacy_path = ServerPlayersDatabase::legacy_players_db_path_for_project(filepath);
                if Path::new(&legacy_path).exists() {
                    let legacy_db = ServerPlayersDatabase::load_from_file(&legacy_path);
                    if !legacy_db.players.is_empty() {
                        data.server_players = Some(legacy_db);
                    }
                }
            }
            Self::apply_loaded_scene(data, scene, cine_cam)
        }
    }

    pub fn load_project_headless_raw(
        filepath: &str,
        scene: &mut Scene,
        cine_cam: &mut CameraManager,
    ) -> Result<
        (
            ProjectSceneData,
            HashMap<String, Vec<u8>>,
            HashMap<String, std::path::PathBuf>,
        ),
        String,
    > {
        let mut file = File::open(filepath).map_err(|e| e.to_string())?;
        let mut magic = [0u8; 4];
        let bytes_read = file.read(&mut magic).unwrap_or(0);
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let is_zip = bytes_read == 4 && &magic == b"PK\x03\x04";

        let mut net_textures: HashMap<String, Vec<u8>> = HashMap::new();
        let mut net_media_files: HashMap<String, std::path::PathBuf> = HashMap::new();
        let mut arc_to_net_key: HashMap<String, String> = HashMap::new();

        let data = if is_zip {
            let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
            let mut embedded_players: Option<ServerPlayersDatabase> = None;

            for i in 0..archive.len() {
                let mut zip_file = archive.by_index(i).map_err(|e| e.to_string())?;
                let name = zip_file.name().replace('\\', "/");
                if name.starts_with("textures/") && !name.ends_with('/') {
                    if is_video_extension(&name) || is_audio_extension(&name) || zip_file.size() > 128 * 1024 {
                        let tmp_dir = std::env::temp_dir().join("anterio_headless_media");
                        let _ = std::fs::create_dir_all(&tmp_dir);
                        let ext = Path::new(&name)
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("bin");
                        let tmp_path = tmp_dir.join(format!(
                            "hl_{}_{}.{}",
                            uuid::Uuid::new_v4().simple(),
                            i,
                            ext
                        ));
                        let mut out_f = File::create(&tmp_path).map_err(|e| e.to_string())?;
                        std::io::copy(&mut zip_file, &mut out_f).map_err(|e| e.to_string())?;
                        drop(out_f);
                        if let Ok(nk) = hash_file_net_tex_key(&tmp_path) {
                            net_media_files.insert(nk.clone(), tmp_path);
                            arc_to_net_key.insert(name, nk);
                        }
                    } else {
                        let mut bytes = Vec::new();
                        zip_file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                        let nk = canonical_net_tex_key(&bytes, &name);
                        net_textures.insert(nk.clone(), bytes);
                        arc_to_net_key.insert(name, nk);
                    }
                } else if name == "players.json" && !zip_file.is_dir() {
                    let mut p_bytes = Vec::new();
                    if zip_file.read_to_end(&mut p_bytes).is_ok() {
                        if let Ok(db) = ServerPlayersDatabase::from_json_bytes(&p_bytes) {
                            embedded_players = Some(db);
                        }
                    }
                }
            }

            let mut scene_json_file = archive.by_name("scene.json").map_err(|e| e.to_string())?;
            let mut json_str = String::new();
            scene_json_file
                .read_to_string(&mut json_str)
                .map_err(|e| e.to_string())?;
            let mut d: ProjectSceneData =
                serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
            if embedded_players.is_some() {
                d.server_players = embedded_players;
            }
            d
        } else {
            let mut json_str = String::new();
            file.read_to_string(&mut json_str)
                .map_err(|e| e.to_string())?;
            serde_json::from_str(&json_str).map_err(|e| e.to_string())?
        };

        let applied = Self::apply_loaded_scene(data, scene, cine_cam)?;
        for ent in &mut scene.entities {
            for tex_opt in &mut ent.faces_textures {
                if let Some(old) = tex_opt.clone() {
                    if let Some(nk) = arc_to_net_key.get(&old) {
                        *tex_opt = Some(nk.clone());
                    } else if !old.starts_with("net_tex://") && Path::new(&old).is_file() {
                        if is_video_extension(&old) || is_audio_extension(&old) {
                            if let Ok(nk) = hash_file_net_tex_key(Path::new(&old)) {
                                net_media_files.insert(nk.clone(), Path::new(&old).to_path_buf());
                                *tex_opt = Some(nk);
                            }
                        } else if let Ok(bytes) = std::fs::read(&old) {
                            let nk = canonical_net_tex_key(&bytes, &old);
                            net_textures.insert(nk.clone(), bytes);
                            *tex_opt = Some(nk);
                        }
                    }
                }
            }
            if let Some(ref mut poly) = ent.poly {
                for f in &mut poly.faces {
                    if let Some(old) = f.texture.clone() {
                        if let Some(nk) = arc_to_net_key.get(&old) {
                            f.texture = Some(nk.clone());
                        } else if !old.starts_with("net_tex://") && Path::new(&old).is_file() {
                            if is_video_extension(&old) || is_audio_extension(&old) {
                                if let Ok(nk) = hash_file_net_tex_key(Path::new(&old)) {
                                    net_media_files.insert(nk.clone(), Path::new(&old).to_path_buf());
                                    f.texture = Some(nk);
                                }
                            } else if let Ok(bytes) = std::fs::read(&old) {
                                let nk = canonical_net_tex_key(&bytes, &old);
                                net_textures.insert(nk.clone(), bytes);
                                f.texture = Some(nk);
                            }
                        }
                    }
                }
            }
        }
        scene.rebuild_spatial_grid();
        Ok((applied, net_textures, net_media_files))
    }

    pub fn prepare_load_project(
        filepath: &str,
        progress: Option<&IoProgressHandle>,
    ) -> Result<PreparedProjectLoad, String> {
        let check_cancel = || -> Result<(), String> {
            if progress.map_or(false, |p| p.is_cancelled()) {
                Err("Cancelled".to_string())
            } else {
                Ok(())
            }
        };
        let set_prog = |f: Option<f32>, stage: &'static str, done: u64, tot: u64| {
            if let Some(p) = progress {
                p.set(f, stage, done, tot);
            }
        };

        check_cancel()?;
        set_prog(Some(0.02), "LOAD_STAGE_UNPACK", 0, 0);
        let mut file = File::open(filepath).map_err(|e| e.to_string())?;
        let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);

        let mut magic = [0u8; 4];
        let bytes_read = file.read(&mut magic).unwrap_or(0);
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let is_zip = bytes_read == 4 && &magic == b"PK\x03\x04";

        let mut created_tmp_files: Vec<std::path::PathBuf> = Vec::new();
        let cleanup_tmps = |files: &[std::path::PathBuf]| {
            for p in files {
                let _ = std::fs::remove_file(p);
            }
        };

        if is_zip {
            let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
            let mut total_uncompressed = 0u64;
            for i in 0..archive.len() {
                if let Ok(zf) = archive.by_index(i) {
                    total_uncompressed = total_uncompressed.saturating_add(zf.size());
                }
            }
            let total_denom = total_uncompressed.max(1);
            let mut unpacked_bytes = 0u64;

            let mut embedded_players: Option<ServerPlayersDatabase> = None;
            let mut preview_jpg: Option<Vec<u8>> = None;
            let mut scene_json_bytes: Option<Vec<u8>> = None;
            let mut raw_image_entries: Vec<(String, Vec<u8>)> = Vec::new();
            let mut prepared_textures: Vec<PreparedTextureData> = Vec::new();
            let mut buf = vec![0u8; 64 * 1024];

            for i in 0..archive.len() {
                if check_cancel().is_err() {
                    cleanup_tmps(&created_tmp_files);
                    return Err("Cancelled".to_string());
                }
                let mut zip_file = archive.by_index(i).map_err(|e| e.to_string())?;
                let name = zip_file.name().replace('\\', "/");
                let entry_sz = zip_file.size();

                if name.starts_with("textures/") && !name.ends_with('/') {
                    if is_video_extension(&name) {
                        let tmp_dir = std::env::temp_dir().join("anterio_project_videos");
                        let _ = std::fs::create_dir_all(&tmp_dir);
                        let ext = Path::new(&name)
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("mp4");
                        let tmp_path = tmp_dir.join(format!(
                            "vid_{}_{}.{}",
                            uuid::Uuid::new_v4().simple(),
                            i,
                            ext
                        ));
                        let mut out_f = File::create(&tmp_path).map_err(|e| e.to_string())?;
                        created_tmp_files.push(tmp_path.clone());
                        loop {
                            if check_cancel().is_err() {
                                drop(out_f);
                                cleanup_tmps(&created_tmp_files);
                                return Err("Cancelled".to_string());
                            }
                            let n = zip_file.read(&mut buf).map_err(|e| e.to_string())?;
                            if n == 0 {
                                break;
                            }
                            out_f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                            unpacked_bytes = unpacked_bytes.saturating_add(n as u64);
                            let frac = 0.02 + 0.40 * (unpacked_bytes as f32 / total_denom as f32).min(1.0);
                            set_prog(Some(frac), "LOAD_STAGE_UNPACK", unpacked_bytes, total_denom);
                        }
                        prepared_textures.push(PreparedTextureData::VideoFile {
                            name,
                            disk_path: tmp_path,
                        });
                    } else if is_audio_extension(&name) {
                        let tmp_dir = std::env::temp_dir().join("anterio_project_audio");
                        let _ = std::fs::create_dir_all(&tmp_dir);
                        let ext = Path::new(&name)
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("mp3");
                        let tmp_path = tmp_dir.join(format!(
                            "aud_{}_{}.{}",
                            uuid::Uuid::new_v4().simple(),
                            i,
                            ext
                        ));
                        let mut out_f = File::create(&tmp_path).map_err(|e| e.to_string())?;
                        created_tmp_files.push(tmp_path.clone());
                        loop {
                            if check_cancel().is_err() {
                                drop(out_f);
                                cleanup_tmps(&created_tmp_files);
                                return Err("Cancelled".to_string());
                            }
                            let n = zip_file.read(&mut buf).map_err(|e| e.to_string())?;
                            if n == 0 {
                                break;
                            }
                            out_f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                            unpacked_bytes = unpacked_bytes.saturating_add(n as u64);
                            let frac = 0.02 + 0.40 * (unpacked_bytes as f32 / total_denom as f32).min(1.0);
                            set_prog(Some(frac), "LOAD_STAGE_UNPACK", unpacked_bytes, total_denom);
                        }
                        prepared_textures.push(PreparedTextureData::AudioFile {
                            name,
                            disk_path: tmp_path,
                        });
                    } else {
                        let mut data = Vec::with_capacity(entry_sz as usize);
                        zip_file.read_to_end(&mut data).map_err(|e| e.to_string())?;
                        unpacked_bytes = unpacked_bytes.saturating_add(data.len() as u64);
                        let frac = 0.02 + 0.40 * (unpacked_bytes as f32 / total_denom as f32).min(1.0);
                        set_prog(Some(frac), "LOAD_STAGE_UNPACK", unpacked_bytes, total_denom);
                        raw_image_entries.push((name, data));
                    }
                } else if name == "players.json" && !zip_file.is_dir() {
                    let mut p_bytes = Vec::new();
                    if zip_file.read_to_end(&mut p_bytes).is_ok() {
                        unpacked_bytes = unpacked_bytes.saturating_add(p_bytes.len() as u64);
                        if let Ok(db) = ServerPlayersDatabase::from_json_bytes(&p_bytes) {
                            embedded_players = Some(db);
                        }
                    }
                } else if name == "preview.jpg" && !zip_file.is_dir() && entry_sz <= 8 * 1024 * 1024 {
                    let mut p_bytes = Vec::with_capacity(entry_sz as usize);
                    if zip_file.read_to_end(&mut p_bytes).is_ok() && !p_bytes.is_empty() {
                        unpacked_bytes = unpacked_bytes.saturating_add(p_bytes.len() as u64);
                        preview_jpg = Some(p_bytes);
                    }
                } else if name == "scene.json" && !zip_file.is_dir() {
                    let mut s_bytes = Vec::with_capacity(entry_sz as usize);
                    zip_file.read_to_end(&mut s_bytes).map_err(|e| e.to_string())?;
                    unpacked_bytes = unpacked_bytes.saturating_add(s_bytes.len() as u64);
                    let frac = 0.02 + 0.40 * (unpacked_bytes as f32 / total_denom as f32).min(1.0);
                    set_prog(Some(frac), "LOAD_STAGE_UNPACK", unpacked_bytes, total_denom);
                    scene_json_bytes = Some(s_bytes);
                }
            }

            let raw_img_cnt = raw_image_entries.len();
            for (idx, (name, bytes)) in raw_image_entries.into_iter().enumerate() {
                if check_cancel().is_err() {
                    cleanup_tmps(&created_tmp_files);
                    return Err("Cancelled".to_string());
                }
                let frac = 0.42 + 0.22 * (idx as f32 / raw_img_cnt.max(1) as f32);
                set_prog(Some(frac), "LOAD_STAGE_TEXTURES", idx as u64, raw_img_cnt as u64);

                let looks_like_gif = is_gif_extension(&name)
                    || bytes.starts_with(b"GIF87a")
                    || bytes.starts_with(b"GIF89a");
                if looks_like_gif {
                    use image::AnimationDecoder;
                    if let Ok(dec) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&bytes)) {
                        if let Ok(frames) = dec.into_frames().collect_frames() {
                            if !frames.is_empty() {
                                let w = frames[0].buffer().width();
                                let h = frames[0].buffer().height();
                                let mut anim_frames = Vec::with_capacity(frames.len());
                                let mut has_alpha = false;
                                for f in frames {
                                    let (num, denom) = f.delay().numer_denom_ms();
                                    let d_ms = if denom > 0 { (num / denom).max(20) } else { 100 };
                                    let mut buf_img = f.into_buffer();
                                    image::imageops::flip_vertical_in_place(&mut buf_img);
                                    let raw = buf_img.into_raw();
                                    if !has_alpha && raw.chunks_exact(4).any(|px| px[3] < 250) {
                                        has_alpha = true;
                                    }
                                    anim_frames.push((raw, d_ms));
                                }
                                let sample = Arc::new(BakedTextureSample::from_rgba_full(
                                    w,
                                    h,
                                    &anim_frames[0].0,
                                    has_alpha,
                                ));
                                prepared_textures.push(PreparedTextureData::Gif {
                                    name,
                                    raw_bytes: bytes,
                                    width: w,
                                    height: h,
                                    has_alpha,
                                    frames: anim_frames,
                                    sample,
                                });
                                continue;
                            }
                        }
                    }
                }

                match decode_image_bytes_with_hint(&name, &bytes) {
                    Ok(img) => {
                        let rgba = img.flipv().to_rgba8();
                        let (w, h) = rgba.dimensions();
                        let rgba_flipped = rgba.into_raw();
                        let has_alpha = rgba_flipped.chunks_exact(4).any(|px| px[3] < 250);
                        let sample = Arc::new(BakedTextureSample::from_rgba_full(
                            w,
                            h,
                            &rgba_flipped,
                            has_alpha,
                        ));
                        prepared_textures.push(PreparedTextureData::Image {
                            name,
                            raw_bytes: bytes,
                            width: w,
                            height: h,
                            has_alpha,
                            rgba_flipped,
                            sample,
                        });
                    }
                    Err(_) => {
                        prepared_textures.push(PreparedTextureData::RawMemoryFallback {
                            name,
                            raw_bytes: bytes,
                        });
                    }
                }
            }

            if check_cancel().is_err() {
                cleanup_tmps(&created_tmp_files);
                return Err("Cancelled".to_string());
            }
            set_prog(Some(0.66), "LOAD_STAGE_SCENE", 0, 0);

            let scene_bytes = scene_json_bytes.ok_or_else(|| "Missing scene.json in project".to_string())?;
            let json_str = String::from_utf8(scene_bytes).map_err(|e| e.to_string())?;
            let mut data: ProjectSceneData = serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
            if embedded_players.is_some() {
                data.server_players = embedded_players;
            } else if data.server_players.is_none() {
                let legacy_path = ServerPlayersDatabase::legacy_players_db_path_for_project(filepath);
                if Path::new(&legacy_path).exists() {
                    let legacy_db = ServerPlayersDatabase::load_from_file(&legacy_path);
                    if !legacy_db.players.is_empty() {
                        data.server_players = Some(legacy_db);
                    }
                }
            }

            let (entities, active_subspace) = Self::build_entities_from_data(&data);
            set_prog(Some(0.70), "LOAD_STAGE_SCENE", 1, 1);
            Ok(PreparedProjectLoad {
                data,
                entities,
                active_subspace,
                textures: prepared_textures,
                preview_jpg,
            })
        } else {
            let mut json_bytes = Vec::with_capacity(file_len as usize);
            let mut buf = vec![0u8; 64 * 1024];
            let denom = file_len.max(1);
            loop {
                check_cancel()?;
                let n = file.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                json_bytes.extend_from_slice(&buf[..n]);
                let frac = 0.05 + 0.35 * (json_bytes.len() as f32 / denom as f32).min(1.0);
                set_prog(Some(frac), "LOAD_STAGE_SCENE", json_bytes.len() as u64, denom);
            }
            check_cancel()?;
            set_prog(Some(0.45), "LOAD_STAGE_SCENE", 0, 0);
            let json_str = String::from_utf8(json_bytes).map_err(|e| e.to_string())?;
            let mut data: ProjectSceneData = serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
            if data.server_players.is_none() {
                let legacy_path = ServerPlayersDatabase::legacy_players_db_path_for_project(filepath);
                if Path::new(&legacy_path).exists() {
                    let legacy_db = ServerPlayersDatabase::load_from_file(&legacy_path);
                    if !legacy_db.players.is_empty() {
                        data.server_players = Some(legacy_db);
                    }
                }
            }
            let (entities, active_subspace) = Self::build_entities_from_data(&data);
            set_prog(Some(0.70), "LOAD_STAGE_SCENE", 1, 1);
            Ok(PreparedProjectLoad {
                data,
                entities,
                active_subspace,
                textures: Vec::new(),
                preview_jpg: None,
            })
        }
    }

    fn build_entities_from_data(data: &ProjectSceneData) -> (Vec<Entity>, u8) {
        let active_subspace = data.player.active_subspace.min(9);
        let mut entities: Vec<Entity> = data.entities.iter().map(Entity::from_snapshot).collect();
        let ent_len = entities.len();
        for i in 0..ent_len {
            if !entities[i].is_portal {
                continue;
            }
            if let Some(target_uid) = entities[i].portal_target_uid.clone() {
                if let Some(j) = entities.iter().position(|e| e.is_portal && e.uid == target_uid) {
                    if i < j && entities[i].portal_is_primary == entities[j].portal_is_primary {
                        entities[i].portal_is_primary = true;
                        entities[j].portal_is_primary = false;
                    }
                }
            }
        }
        (entities, active_subspace)
    }

    fn apply_loaded_scene(
        data: ProjectSceneData,
        scene: &mut Scene,
        cine_cam: &mut CameraManager,
    ) -> Result<ProjectSceneData, String> {
        scene.clear();
        scene.active_subspace = data.player.active_subspace.min(9);
        for snap in &data.entities {
            let ent = Entity::from_snapshot(snap);
            scene.entities.push(ent);
        }

        // Гарантируем, что у старых связанных пар порталов одна сторона Primary (Синяя), а другая Secondary (Оранжевая)
        let ent_len = scene.entities.len();
        for i in 0..ent_len {
            if !scene.entities[i].is_portal {
                continue;
            }
            if let Some(target_uid) = scene.entities[i].portal_target_uid.clone() {
                if let Some(j) = scene.entities.iter().position(|e| e.is_portal && e.uid == target_uid) {
                    if i < j && scene.entities[i].portal_is_primary == scene.entities[j].portal_is_primary {
                        scene.entities[i].portal_is_primary = true;
                        scene.entities[j].portal_is_primary = false;
                    }
                }
            }
        }

        scene.rebuild_spatial_grid();

        if let Some(cine_data) = data.cine_cam.clone() {
            cine_cam.from_data(cine_data);
        } else {
            *cine_cam = CameraManager::new();
        }

        Ok(data)
    }
}

pub struct ProjectSaveSnapshot {
    pub filepath: String,
    pub entities: Vec<EntitySnapshot>,
    pub active_subspace: u8,
    pub cam_pos: [f32; 3],
    pub cam_yaw: f32,
    pub cam_pitch: f32,
    pub creative_mode: bool,
    pub fly_speed: f32,
    pub lantern_radius: f32,
    pub sun_time: f32,
    pub sun_tilt: f32,
    pub sun_rotation: f32,
    pub sun_speed: f32,
    pub subspace_envs: Option<[crate::config::SubspaceEnv; 10]>,
    pub subspace_envs_customized: Option<[bool; 10]>,
    pub default_thickness: f32,
    pub fog_distance: f32,
    pub limit_fps: bool,
    pub cine_data: CineCamData,
    pub color_history: Vec<ColorHistoryEntry>,
    pub raw_textures: HashMap<String, Vec<u8>>,
    pub video_paths: HashMap<String, std::path::PathBuf>,
    pub audio_paths: HashMap<String, std::path::PathBuf>,
    pub server_players: Option<ServerPlayersDatabase>,
    pub preview_jpg: Option<Vec<u8>>,
}

impl ProjectSaveSnapshot {
    pub fn with_subspace_envs_ex(
        mut self,
        envs: [crate::config::SubspaceEnv; 10],
        customized: [bool; 10],
    ) -> Self {
        self.sun_time = envs[0].sun_time;
        self.sun_tilt = envs[0].sun_tilt;
        self.sun_rotation = envs[0].sun_rotation;
        self.sun_speed = envs[0].sun_speed;
        self.subspace_envs = Some(envs);
        self.subspace_envs_customized = Some(customized);
        self
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_scene(
        filepath: &str,
        entities: &[Entity],
        active_subspace: u8,
        cam_pos: Vec3,
        cam_yaw: f32,
        cam_pitch: f32,
        creative_mode: bool,
        fly_speed: f32,
        lantern_radius: f32,
        sun_time: f32,
        sun_rotation: f32,
        sun_speed: f32,
        default_thickness: f32,
        fog_distance: f32,
        limit_fps: bool,
        cine_data: CineCamData,
        color_history: Vec<ColorHistoryEntry>,
        texture_manager: &TextureManager,
        server_players: Option<ServerPlayersDatabase>,
        preview_jpg: Option<Vec<u8>>,
    ) -> Self {
        let mut used_textures = Vec::new();
        let mut snapshots = Vec::with_capacity(entities.len());
        for ent in entities {
            for t in ent.faces_textures.iter().flatten() {
                if !used_textures.contains(t) {
                    used_textures.push(t.clone());
                }
            }
            if let Some(ref poly) = ent.poly {
                for f in &poly.faces {
                    if let Some(ref t) = f.texture {
                        if !used_textures.contains(t) {
                            used_textures.push(t.clone());
                        }
                    }
                }
            }
            snapshots.push(ent.to_snapshot());
        }

        let mut raw_textures = HashMap::new();
        let mut video_paths = HashMap::new();
        let mut audio_paths = HashMap::new();
        for key in used_textures {
            if let Some(vp) = texture_manager.get_video_file_path(&key) {
                video_paths.insert(key, vp.clone());
            } else if is_video_extension(&key) && Path::new(&key).is_file() {
                video_paths.insert(key.clone(), Path::new(&key).to_path_buf());
            } else if let Some(ap) = texture_manager.get_audio_file_path(&key) {
                audio_paths.insert(key, ap.clone());
            } else if is_audio_extension(&key) && Path::new(&key).is_file() {
                audio_paths.insert(key.clone(), Path::new(&key).to_path_buf());
            } else if let Some(raw) = texture_manager.get_raw_data(&key) {
                raw_textures.insert(key, raw.to_vec());
            }
        }

        Self {
            filepath: filepath.to_string(),
            entities: snapshots,
            active_subspace: active_subspace.min(9),
            cam_pos: cam_pos.to_array(),
            cam_yaw,
            cam_pitch,
            creative_mode,
            fly_speed,
            lantern_radius,
            sun_time,
            sun_tilt: 20.0,
            sun_rotation,
            sun_speed,
            subspace_envs: None,
            subspace_envs_customized: None,
            default_thickness,
            fog_distance,
            limit_fps,
            cine_data,
            color_history,
            raw_textures,
            video_paths,
            audio_paths,
            server_players,
            preview_jpg,
        }
    }

    pub fn write_atomic(self) -> Result<(), String> {
        self.write_atomic_with_progress(None)
    }

    pub fn write_atomic_with_progress(
        self,
        progress: Option<&IoProgressHandle>,
    ) -> Result<(), String> {
        let check_cancel = || -> Result<(), String> {
            if progress.map_or(false, |p| p.is_cancelled()) {
                Err("Cancelled".to_string())
            } else {
                Ok(())
            }
        };
        let set_prog = |f: Option<f32>, stage: &'static str, done: u64, tot: u64| {
            if let Some(p) = progress {
                p.set(f, stage, done, tot);
            }
        };

        check_cancel()?;
        let lower = self.filepath.to_lowercase();
        let is_plain_json = lower.ends_with(".json");
        let final_path = ProjectFile::normalize_save_path(&self.filepath);
        if let Some(parent) = Path::new(&final_path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let tmp_path = format!(
            "{}.{}.{}.tmp",
            final_path,
            std::process::id(),
            crate::net::crypto::generate_random_u64()
        );

        let write_res: Result<(), String> = if is_plain_json {
            set_prog(Some(0.15), "SAVE_STAGE_SCENE", 0, 0);
            let project_data = ProjectSceneData {
                version: "2".to_string(),
                player: ProjectPlayer {
                    pos: self.cam_pos,
                    yaw: self.cam_yaw,
                    pitch: self.cam_pitch,
                    lantern_radius: self.lantern_radius,
                    creative_mode: self.creative_mode,
                    fly_speed: self.fly_speed,
                    active_subspace: self.active_subspace,
                },
                environment: ProjectEnvironment {
                    sun_time: self.sun_time,
                    sun_rotation: self.sun_rotation,
                    sun_speed: self.sun_speed,
                    sun_tilt: Some(self.sun_tilt),
                    subspace_envs: self.subspace_envs.map(|a| a.to_vec()),
                    subspace_envs_customized: self.subspace_envs_customized,
                },
                entities: self.entities,
                cine_cam: Some(self.cine_data),
                settings: ProjectSettings {
                    default_thickness: self.default_thickness,
                    fog_distance: self.fog_distance,
                    limit_fps: self.limit_fps,
                },
                color_history: self.color_history,
                server_players: self.server_players.filter(|db| !db.players.is_empty()),
            };
            serde_json::to_vec_pretty(&project_data)
                .map_err(|e| e.to_string())
                .and_then(|json_bytes| {
                    check_cancel()?;
                    let mut file = File::create(&tmp_path).map_err(|e| e.to_string())?;
                    let total = json_bytes.len().max(1) as u64;
                    let mut off = 0usize;
                    while off < json_bytes.len() {
                        check_cancel()?;
                        let end = (off + 128 * 1024).min(json_bytes.len());
                        file.write_all(&json_bytes[off..end])
                            .map_err(|e| e.to_string())?;
                        off = end;
                        set_prog(
                            Some(0.25 + 0.65 * (off as f32 / total as f32)),
                            "SAVE_STAGE_SCENE",
                            off as u64,
                            total,
                        );
                    }
                    set_prog(Some(0.95), "SAVE_STAGE_FINALIZE", 1, 1);
                    Ok(())
                })
        } else {
            (|| {
                let file = File::create(&tmp_path).map_err(|e| e.to_string())?;
                let mut zip = ZipWriter::new(file);
                let options =
                    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
                let stored_options =
                    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

                let mut used_textures = Vec::new();
                for s in &self.entities {
                    for t in s.faces_textures.iter().flatten() {
                        if !used_textures.contains(t) {
                            used_textures.push(t.clone());
                        }
                    }
                    if let Some(ref poly) = s.poly {
                        for f in &poly.faces {
                            if let Some(ref t) = f.texture {
                                if !used_textures.contains(t) {
                                    used_textures.push(t.clone());
                                }
                            }
                        }
                    }
                }

                let mut total_media_bytes = 0u64;
                for real_path in &used_textures {
                    if let Some(vp) = self.video_paths.get(real_path) {
                        total_media_bytes = total_media_bytes
                            .saturating_add(std::fs::metadata(vp).map(|m| m.len()).unwrap_or(0));
                    } else if let Some(ap) = self.audio_paths.get(real_path) {
                        total_media_bytes = total_media_bytes
                            .saturating_add(std::fs::metadata(ap).map(|m| m.len()).unwrap_or(0));
                    } else if let Some(d) = self.raw_textures.get(real_path) {
                        total_media_bytes = total_media_bytes.saturating_add(d.len() as u64);
                    } else if let Ok(m) = std::fs::metadata(real_path) {
                        total_media_bytes = total_media_bytes.saturating_add(m.len());
                    }
                }
                let media_denom = total_media_bytes.max(1);
                let mut written_media = 0u64;
                let mut copy_buf = vec![0u8; 128 * 1024];

                set_prog(
                    Some(0.05),
                    if used_textures.is_empty() {
                        "SAVE_STAGE_SCENE"
                    } else {
                        "SAVE_STAGE_MEDIA"
                    },
                    0,
                    used_textures.len() as u64,
                );

                let mut tex_mapping = HashMap::new();
                for (i, real_path) in used_textures.iter().enumerate() {
                    check_cancel()?;
                    let ext = Path::new(real_path)
                        .extension()
                        .map(|e| e.to_string_lossy().to_string())
                        .unwrap_or_else(|| "png".to_string());
                    let archive_name = format!("textures/tex_{}.{}", i, ext);
                    tex_mapping.insert(real_path.clone(), archive_name.clone());

                    if let Some(vpath) = self.video_paths.get(real_path) {
                        if let Ok(mut src_f) = File::open(vpath) {
                            zip.start_file(&archive_name, stored_options)
                                .map_err(|e| e.to_string())?;
                            loop {
                                check_cancel()?;
                                let n = src_f.read(&mut copy_buf).map_err(|e| e.to_string())?;
                                if n == 0 {
                                    break;
                                }
                                zip.write_all(&copy_buf[..n]).map_err(|e| e.to_string())?;
                                written_media = written_media.saturating_add(n as u64);
                                let frac = 0.05 + 0.65 * (written_media as f32 / media_denom as f32).min(1.0);
                                set_prog(Some(frac), "SAVE_STAGE_MEDIA", i as u64 + 1, used_textures.len() as u64);
                            }
                        }
                    } else if let Some(apath) = self.audio_paths.get(real_path) {
                        if let Ok(mut src_f) = File::open(apath) {
                            let ext_l = ext.to_ascii_lowercase();
                            let opts = if matches!(ext_l.as_str(), "wav" | "flac" | "aiff" | "aif") {
                                options
                            } else {
                                stored_options
                            };
                            zip.start_file(&archive_name, opts)
                                .map_err(|e| e.to_string())?;
                            loop {
                                check_cancel()?;
                                let n = src_f.read(&mut copy_buf).map_err(|e| e.to_string())?;
                                if n == 0 {
                                    break;
                                }
                                zip.write_all(&copy_buf[..n]).map_err(|e| e.to_string())?;
                                written_media = written_media.saturating_add(n as u64);
                                let frac = 0.05 + 0.65 * (written_media as f32 / media_denom as f32).min(1.0);
                                set_prog(Some(frac), "SAVE_STAGE_MEDIA", i as u64 + 1, used_textures.len() as u64);
                            }
                        }
                    } else if let Some(data) = self
                        .raw_textures
                        .get(real_path)
                        .cloned()
                        .or_else(|| std::fs::read(real_path).ok())
                    {
                        zip.start_file(&archive_name, options)
                            .map_err(|e| e.to_string())?;
                        zip.write_all(&data).map_err(|e| e.to_string())?;
                        written_media = written_media.saturating_add(data.len() as u64);
                        let frac = 0.05 + 0.65 * (written_media as f32 / media_denom as f32).min(1.0);
                        set_prog(Some(frac), "SAVE_STAGE_MEDIA", i as u64 + 1, used_textures.len() as u64);
                    }
                }

                check_cancel()?;
                set_prog(Some(0.74), "SAVE_STAGE_SCENE", 0, 0);

                let mut remapped_snapshots = self.entities;
                for s in &mut remapped_snapshots {
                    for tex_opt in &mut s.faces_textures {
                        if let Some(old_t) = tex_opt {
                            if let Some(arc_t) = tex_mapping.get(old_t) {
                                *tex_opt = Some(arc_t.clone());
                            }
                        }
                    }
                    if let Some(ref mut poly) = s.poly {
                        for f in &mut poly.faces {
                            if let Some(ref mut old_t) = f.texture {
                                if let Some(arc_t) = tex_mapping.get(old_t.as_str()) {
                                    *old_t = arc_t.clone();
                                }
                            }
                        }
                    }
                }

                let project_data = ProjectSceneData {
                    version: "2".to_string(),
                    player: ProjectPlayer {
                        pos: self.cam_pos,
                        yaw: self.cam_yaw,
                        pitch: self.cam_pitch,
                        lantern_radius: self.lantern_radius,
                        creative_mode: self.creative_mode,
                        fly_speed: self.fly_speed,
                        active_subspace: self.active_subspace,
                    },
                    environment: ProjectEnvironment {
                        sun_time: self.sun_time,
                        sun_rotation: self.sun_rotation,
                        sun_speed: self.sun_speed,
                        sun_tilt: Some(self.sun_tilt),
                        subspace_envs: self.subspace_envs.map(|a| a.to_vec()),
                        subspace_envs_customized: self.subspace_envs_customized,
                    },
                    entities: remapped_snapshots,
                    cine_cam: Some(self.cine_data),
                    settings: ProjectSettings {
                        default_thickness: self.default_thickness,
                        fog_distance: self.fog_distance,
                        limit_fps: self.limit_fps,
                    },
                    color_history: self.color_history,
                    server_players: None,
                };

                let json_bytes = serde_json::to_vec_pretty(&project_data).map_err(|e| e.to_string())?;
                check_cancel()?;
                set_prog(Some(0.84), "SAVE_STAGE_SCENE", 0, 0);
                zip.start_file("scene.json", options)
                    .map_err(|e| e.to_string())?;
                zip.write_all(&json_bytes).map_err(|e| e.to_string())?;

                check_cancel()?;
                set_prog(Some(0.92), "SAVE_STAGE_FINALIZE", 0, 0);

                if let Some(ref db) = self.server_players {
                    if !db.players.is_empty() {
                        let players_bytes = db.to_json_bytes()?;
                        zip.start_file("players.json", options)
                            .map_err(|e| e.to_string())?;
                        zip.write_all(&players_bytes).map_err(|e| e.to_string())?;
                    }
                }

                if let Some(ref prev_bytes) = self.preview_jpg {
                    if !prev_bytes.is_empty() {
                        zip.start_file("preview.jpg", stored_options)
                            .map_err(|e| e.to_string())?;
                        zip.write_all(prev_bytes).map_err(|e| e.to_string())?;
                    }
                }

                zip.finish().map_err(|e| e.to_string())?;
                set_prog(Some(0.98), "SAVE_STAGE_FINALIZE", 1, 1);
                Ok(())
            })()
        };

        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp_path, &final_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.to_string());
        }
        set_prog(Some(1.0), "SAVE_STAGE_FINALIZE", 1, 1);
        Ok(())
    }
}