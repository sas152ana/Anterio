use std::collections::HashSet;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use crate::config::{CHUNK_SIZE, COLOR_GROUND, UV_SCALE};
use crate::io::IoProgressHandle;
use crate::scene::{Entity, PolyFace, Scene};
use crate::tools::{compute_convex_hull_2d_f32, is_ground_level_portal};

pub struct ExportManager;

impl ExportManager {
    /// Возвращает отсортированный список подпространств сцены, содержащих экспортируемую геометрию.
    #[allow(dead_code)]
    pub fn collect_export_subspaces(scene: &Scene) -> Vec<u8> {
        Self::collect_export_subspaces_from_entities(&scene.entities, scene.active_subspace)
    }

    pub fn collect_export_subspaces_from_entities(
        entities: &[Entity],
        active_subspace: u8,
    ) -> Vec<u8> {
        let mut present = [false; 10];
        for ent in entities {
            if !ent.is_portal {
                present[(ent.subspace as usize).min(9)] = true;
            }
        }
        let subs: Vec<u8> = (0..10u8).filter(|&i| present[i as usize]).collect();
        if subs.is_empty() {
            vec![active_subspace.min(9)]
        } else {
            subs
        }
    }

    /// Групповой экспорт всех подпространств: если подпространство одно — пишет в `filename`,
    /// если подпространств несколько — создаёт отдельный файл `<stem>_sub{id}.<ext>` для каждого подпространства.
    #[allow(dead_code)]
    pub fn export_all_subspaces(filename: &str, scene: &Scene) -> Result<Vec<String>, String> {
        Self::export_all_subspaces_with_progress(
            filename,
            &scene.entities,
            scene.active_subspace,
            None,
        )
    }

    pub fn export_all_subspaces_with_progress(
        filename: &str,
        entities: &[Entity],
        active_subspace: u8,
        progress: Option<&IoProgressHandle>,
    ) -> Result<Vec<String>, String> {
        let subs = Self::collect_export_subspaces_from_entities(entities, active_subspace);
        let lower = filename.to_lowercase();
        let sub_count = subs.len().max(1);

        let export_single = |target_path: &str, sub: u8, sub_idx: usize| -> Result<(), String> {
            if lower.ends_with(".glb") {
                Self::export_glb_subspace_ex(target_path, entities, sub, progress, sub_idx, sub_count)
            } else if lower.ends_with(".stl") {
                Self::export_stl_subspace_ex(target_path, entities, sub, progress, sub_idx, sub_count)
            } else {
                Self::export_obj_subspace_ex(target_path, entities, sub, progress, sub_idx, sub_count)
            }
        };

        if subs.len() <= 1 {
            let sub = subs[0];
            if let Err(e) = export_single(filename, sub, 0) {
                let _ = std::fs::remove_file(filename);
                return Err(e);
            }
            if let Some(p) = progress {
                p.set(Some(1.0), "EXPORT_STAGE_WRITE", 1, 1);
            }
            return Ok(vec![filename.to_string()]);
        }

        let p = Path::new(filename);
        let parent = p.parent().unwrap_or_else(|| Path::new(""));
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "export".to_string());
        let ext = p
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_else(|| "obj".to_string());

        let mut written = Vec::with_capacity(subs.len());
        for (sub_idx, sub) in subs.into_iter().enumerate() {
            if progress.map_or(false, |pr| pr.is_cancelled()) {
                for wp in &written {
                    let _ = std::fs::remove_file(wp);
                }
                return Err("Cancelled".to_string());
            }
            let out_name = format!("{}_sub{}.{}", stem, sub, ext);
            let out_path = if parent.as_os_str().is_empty() {
                Path::new(&out_name).to_path_buf()
            } else {
                parent.join(&out_name)
            };
            let out_str = out_path.to_string_lossy().to_string();
            if let Err(e) = export_single(&out_str, sub, sub_idx) {
                let _ = std::fs::remove_file(&out_str);
                for wp in &written {
                    let _ = std::fs::remove_file(wp);
                }
                return Err(e);
            }
            written.push(out_str);
        }
        if let Some(pr) = progress {
            pr.set(Some(1.0), "EXPORT_STAGE_WRITE", sub_count as u64, sub_count as u64);
        }
        Ok(written)
    }

    fn split_convex_poly_halfspace(
        poly: &[glam::Vec2],
        origin: glam::Vec2,
        out_n: glam::Vec2,
    ) -> (Vec<glam::Vec2>, Vec<glam::Vec2>) {
        let mut outside = Vec::new();
        let mut inside = Vec::new();
        if poly.len() < 3 {
            return (outside, inside);
        }
        let eps = 1e-5f32;
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            let da = (a - origin).dot(out_n);
            let db = (b - origin).dot(out_n);

            if da >= -eps {
                outside.push(a);
            }
            if da <= eps {
                inside.push(a);
            }
            if (da > eps && db < -eps) || (da < -eps && db > eps) {
                let t = (da / (da - db)).clamp(0.0, 1.0);
                let inter = a + (b - a) * t;
                outside.push(inter);
                inside.push(inter);
            }
        }
        let dedup = |pts: &mut Vec<glam::Vec2>| {
            let mut clean: Vec<glam::Vec2> = Vec::with_capacity(pts.len());
            for &p in pts.iter() {
                if clean.last().map_or(true, |&prev| (prev - p).length_squared() > 1e-10) {
                    clean.push(p);
                }
            }
            if clean.len() >= 2 && (clean[0] - *clean.last().unwrap()).length_squared() <= 1e-10 {
                clean.pop();
            }
            *pts = clean;
        };
        dedup(&mut outside);
        dedup(&mut inside);
        (outside, inside)
    }

    fn subtract_hole_poly_from_polys(
        polys: Vec<Vec<glam::Vec2>>,
        hole_poly: &[glam::Vec2],
        hole_center: glam::Vec2,
    ) -> Vec<Vec<glam::Vec2>> {
        if hole_poly.len() < 3 {
            return polys;
        }
        let mut result = Vec::with_capacity(polys.len() + hole_poly.len());
        let k = hole_poly.len();
        for poly in polys {
            let mut rem = vec![poly];
            for e_i in 0..k {
                let a = hole_poly[e_i];
                let b = hole_poly[(e_i + 1) % k];
                let edge = b - a;
                let len_sq = edge.length_squared();
                if len_sq < 1e-10 {
                    continue;
                }
                let mut out_n = glam::Vec2::new(edge.y, -edge.x) / len_sq.sqrt();
                if out_n.dot(hole_center - a) > 0.0 {
                    out_n = -out_n;
                }
                let mut next_rem = Vec::new();
                for p in rem {
                    let (out_p, in_p) = Self::split_convex_poly_halfspace(&p, a, out_n);
                    if out_p.len() >= 3 {
                        result.push(out_p);
                    }
                    if in_p.len() >= 3 {
                        next_rem.push(in_p);
                    }
                }
                rem = next_rem;
                if rem.is_empty() {
                    break;
                }
            }
        }
        result
    }

    /// Builds ground floor triangles around entities, accurately cutting out rotated/polygonal basement holes and ground portals
    fn build_ground_floor_tris_for_subspace(
        entities: &[Entity],
        subspace: u8,
    ) -> Vec<([f32; 3], [f32; 3], [f32; 3])> {
        let mut used_chunks: HashSet<(i32, i32)> = HashSet::new();

        for ent in entities {
            if ent.subspace != subspace {
                continue;
            }
            let cx = (ent.pos.x / CHUNK_SIZE).floor() as i32;
            let cz = (ent.pos.z / CHUNK_SIZE).floor() as i32;
            for dx in -1..=1 {
                for dz in -1..=1 {
                    used_chunks.insert((cx + dx, cz + dz));
                }
            }
        }

        if used_chunks.is_empty() {
            return Vec::new();
        }

        let holes: Vec<(glam::Vec3, glam::Vec3, Vec<glam::Vec2>, glam::Vec2)> = entities
            .iter()
            .filter(|e| e.subspace == subspace && (e.is_hole || is_ground_level_portal(e)))
            .map(|e| {
                let (h_min, h_max) = e.get_aabb();
                if e.is_poly() {
                    let pts: Vec<glam::Vec2> = e
                        .get_world_vertices()
                        .into_iter()
                        .map(|v| glam::Vec2::new(v.x, v.z))
                        .collect();
                    let poly = compute_convex_hull_2d_f32(&pts);
                    let center = if poly.is_empty() {
                        glam::Vec2::new(e.pos.x, e.pos.z)
                    } else {
                        poly.iter().copied().sum::<glam::Vec2>() / poly.len() as f32
                    };
                    (h_min, h_max, poly, center)
                } else {
                    let half = e.scale * 0.5;
                    let c0 = e.local_to_world_point(glam::Vec3::new(-half.x, 0.0, -half.z));
                    let c1 = e.local_to_world_point(glam::Vec3::new(half.x, 0.0, -half.z));
                    let c2 = e.local_to_world_point(glam::Vec3::new(half.x, 0.0, half.z));
                    let c3 = e.local_to_world_point(glam::Vec3::new(-half.x, 0.0, half.z));
                    let quad = vec![
                        glam::Vec2::new(c0.x, c0.z),
                        glam::Vec2::new(c1.x, c1.z),
                        glam::Vec2::new(c2.x, c2.z),
                        glam::Vec2::new(c3.x, c3.z),
                    ];
                    let center = glam::Vec2::new(e.pos.x, e.pos.z);
                    (h_min, h_max, quad, center)
                }
            })
            .collect();

        let mut tris = Vec::new();

        for (cx, cz) in used_chunks {
            let x0 = cx as f32 * CHUNK_SIZE;
            let z0 = cz as f32 * CHUNK_SIZE;
            let x1 = x0 + CHUNK_SIZE;
            let z1 = z0 + CHUNK_SIZE;
            let y = 0.0f32;

            let mut polys = vec![vec![
                glam::Vec2::new(x0, z1),
                glam::Vec2::new(x1, z1),
                glam::Vec2::new(x1, z0),
                glam::Vec2::new(x0, z0),
            ]];

            for (h_min, h_max, h_poly, h_center) in &holes {
                if h_max.x <= x0 || h_min.x >= x1 || h_max.z <= z0 || h_min.z >= z1 {
                    continue;
                }
                polys = Self::subtract_hole_poly_from_polys(polys, h_poly, *h_center);
                if polys.is_empty() {
                    break;
                }
            }

            for poly in polys {
                if poly.len() < 3 {
                    continue;
                }
                let p0 = glam::Vec3::new(poly[0].x, y, poly[0].y);
                for i in 1..(poly.len() - 1) {
                    let mut p1 = glam::Vec3::new(poly[i].x, y, poly[i].y);
                    let mut p2 = glam::Vec3::new(poly[i + 1].x, y, poly[i + 1].y);
                    let cross_y = (p1 - p0).cross(p2 - p0).y;
                    if cross_y.abs() <= 1e-8 {
                        continue;
                    }
                    if cross_y < 0.0 {
                        std::mem::swap(&mut p1, &mut p2);
                    }
                    tris.push((p0.to_array(), p1.to_array(), p2.to_array()));
                }
            }
        }

        tris
    }

    #[inline]
    fn poly_face_vertex_uv(f: &PolyFace, local_v: glam::Vec3) -> [f32; 2] {
        let uv_o = glam::Vec3::from_array(f.uv_origin);
        let uv_u = glam::Vec3::from_array(f.uv_u);
        let uv_v = glam::Vec3::from_array(f.uv_v);
        let u_len = uv_u.length();
        let v_len = uv_v.length();
        let raw_u = if u_len > 1e-5 {
            (local_v - uv_o).dot(uv_u) / (u_len * u_len)
        } else {
            0.5
        };
        let raw_v = if v_len > 1e-5 {
            (local_v - uv_o).dot(uv_v) / (v_len * v_len)
        } else {
            0.5
        };
        let face_aspect = if v_len > 0.001 { u_len / v_len } else { 1.0 };
        f.uv_data
            .transform_face_uv(glam::Vec2::new(raw_u, raw_v), face_aspect)
            .to_array()
    }

    #[allow(dead_code)]
    pub fn export_obj_subspace(filename: &str, scene: &Scene, subspace: u8) -> Result<(), String> {
        Self::export_obj_subspace_ex(filename, &scene.entities, subspace, None, 0, 1)
    }

    fn export_obj_subspace_ex(
        filename: &str,
        entities: &[Entity],
        subspace: u8,
        progress: Option<&IoProgressHandle>,
        sub_idx: usize,
        sub_count: usize,
    ) -> Result<(), String> {
        let base_p = sub_idx as f32 / sub_count.max(1) as f32;
        let span_p = 1.0 / sub_count.max(1) as f32;
        let set_sub_prog = |local_f: f32, stage: &'static str, done: u64, tot: u64| {
            if let Some(pr) = progress {
                pr.set(Some(base_p + span_p * local_f.clamp(0.0, 1.0)), stage, done, tot);
            }
        };
        if progress.map_or(false, |pr| pr.is_cancelled()) {
            return Err("Cancelled".to_string());
        }
        set_sub_prog(0.02, "EXPORT_STAGE_GEO", 0, 0);

        let mut file = File::create(filename).map_err(|e| e.to_string())?;

        writeln!(file, "# Anterio 3D Export (Subspace #{})", subspace).map_err(|e| e.to_string())?;
        let mut vertex_offset = 1usize;
        let mut uv_offset = 1usize;
        let mut norm_offset = 1usize;

        let solid_ents: Vec<&Entity> = entities
            .iter()
            .filter(|e| e.subspace == subspace && !e.is_hole && !e.is_portal)
            .collect();
        let ent_total = solid_ents.len().max(1);

        for (ei, ent) in solid_ents.iter().enumerate() {
            if ei % 32 == 0 {
                if progress.map_or(false, |pr| pr.is_cancelled()) {
                    return Err("Cancelled".to_string());
                }
                set_sub_prog(0.05 + 0.65 * (ei as f32 / ent_total as f32), "EXPORT_STAGE_GEO", ei as u64, ent_total as u64);
            }
            if let Some(ref poly) = ent.poly {
                let w_verts = ent.get_world_vertices();
                for wv in &w_verts {
                    writeln!(file, "v {} {} {}", wv.x, wv.y, wv.z).map_err(|e| e.to_string())?;
                }
                let q = ent.rot_quat();
                let is_id = ent.is_identity_rot();
                for f in &poly.faces {
                    if f.indices.len() < 3 {
                        continue;
                    }
                    let wn = if is_id {
                        glam::Vec3::from_array(f.normal).normalize_or_zero()
                    } else {
                        (q * glam::Vec3::from_array(f.normal)).normalize_or_zero()
                    };
                    writeln!(file, "vn {} {} {}", wn.x, wn.y, wn.z).map_err(|e| e.to_string())?;
                    let cur_vn = norm_offset;
                    norm_offset += 1;

                    let f_uv_base = uv_offset;
                    for &vi in &f.indices {
                        let lv = glam::Vec3::from_array(poly.verts[vi as usize]);
                        let uv = Self::poly_face_vertex_uv(f, lv);
                        writeln!(file, "vt {} {}", uv[0], uv[1]).map_err(|e| e.to_string())?;
                        uv_offset += 1;
                    }

                    let v0 = vertex_offset + f.indices[0] as usize;
                    let vt0 = f_uv_base;
                    for i in 1..(f.indices.len() - 1) {
                        let v1 = vertex_offset + f.indices[i] as usize;
                        let v2 = vertex_offset + f.indices[i + 1] as usize;
                        let vt1 = f_uv_base + i;
                        let vt2 = f_uv_base + i + 1;
                        writeln!(
                            file,
                            "f {}/{}/{} {}/{}/{} {}/{}/{}",
                            v0, vt0, cur_vn, v1, vt1, cur_vn, v2, vt2, cur_vn
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
                vertex_offset += w_verts.len();
                continue;
            }

            let obb = ent.get_obb_corners();
            let corners = [
                obb[4].to_array(),
                obb[5].to_array(),
                obb[6].to_array(),
                obb[7].to_array(),
                obb[1].to_array(),
                obb[0].to_array(),
                obb[3].to_array(),
                obb[2].to_array(),
            ];

            for c in corners {
                writeln!(file, "v {} {} {}", c[0], c[1], c[2]).map_err(|e| e.to_string())?;
            }

            let faces = [
                (1, 2, 3, 4), // Front
                (5, 6, 7, 8), // Back
                (4, 3, 8, 7), // Top
                (6, 5, 2, 1), // Bottom
                (2, 5, 8, 3), // Right
                (6, 1, 4, 7), // Left
            ];

            for f in faces {
                let v1 = f.0 + vertex_offset - 1;
                let v2 = f.1 + vertex_offset - 1;
                let v3 = f.2 + vertex_offset - 1;
                let v4 = f.3 + vertex_offset - 1;
                writeln!(file, "f {} {} {}", v1, v2, v3).map_err(|e| e.to_string())?;
                writeln!(file, "f {} {} {}", v1, v3, v4).map_err(|e| e.to_string())?;
            }

            vertex_offset += 8;
        }

        // Export ground floor with holes cut out
        set_sub_prog(0.72, "EXPORT_STAGE_WRITE", 0, 0);
        let floor_tris = Self::build_ground_floor_tris_for_subspace(entities, subspace);
        let ft_tot = floor_tris.len().max(1);
        for (fi, (p0, p1, p2)) in floor_tris.into_iter().enumerate() {
            if fi % 64 == 0 {
                if progress.map_or(false, |pr| pr.is_cancelled()) {
                    return Err("Cancelled".to_string());
                }
                set_sub_prog(0.75 + 0.24 * (fi as f32 / ft_tot as f32), "EXPORT_STAGE_WRITE", fi as u64, ft_tot as u64);
            }
            writeln!(file, "v {} {} {}", p0[0], p0[1], p0[2]).map_err(|e| e.to_string())?;
            writeln!(file, "v {} {} {}", p1[0], p1[1], p1[2]).map_err(|e| e.to_string())?;
            writeln!(file, "v {} {} {}", p2[0], p2[1], p2[2]).map_err(|e| e.to_string())?;

            writeln!(file, "f {} {} {}", vertex_offset, vertex_offset + 1, vertex_offset + 2)
                .map_err(|e| e.to_string())?;
            vertex_offset += 3;
        }
        set_sub_prog(1.0, "EXPORT_STAGE_WRITE", 1, 1);

        Ok(())
    }

    #[allow(dead_code)]
    pub fn export_stl_subspace(filename: &str, scene: &Scene, subspace: u8) -> Result<(), String> {
        Self::export_stl_subspace_ex(filename, &scene.entities, subspace, None, 0, 1)
    }

    fn export_stl_subspace_ex(
        filename: &str,
        entities: &[Entity],
        subspace: u8,
        progress: Option<&IoProgressHandle>,
        sub_idx: usize,
        sub_count: usize,
    ) -> Result<(), String> {
        let base_p = sub_idx as f32 / sub_count.max(1) as f32;
        let span_p = 1.0 / sub_count.max(1) as f32;
        let set_sub_prog = |local_f: f32, stage: &'static str, done: u64, tot: u64| {
            if let Some(pr) = progress {
                pr.set(Some(base_p + span_p * local_f.clamp(0.0, 1.0)), stage, done, tot);
            }
        };
        if progress.map_or(false, |pr| pr.is_cancelled()) {
            return Err("Cancelled".to_string());
        }
        set_sub_prog(0.02, "EXPORT_STAGE_GEO", 0, 0);

        let mut file = File::create(filename).map_err(|e| e.to_string())?;
        let header = [0u8; 80];
        file.write_all(&header).map_err(|e| e.to_string())?;

        let solid_entities: Vec<_> = entities
            .iter()
            .filter(|e| e.subspace == subspace && !e.is_hole && !e.is_portal)
            .collect();
        let floor_tris = Self::build_ground_floor_tris_for_subspace(entities, subspace);
        let entity_tri_count: usize = solid_entities
            .iter()
            .map(|ent| {
                if let Some(ref poly) = ent.poly {
                    poly.faces
                        .iter()
                        .filter(|f| f.indices.len() >= 3)
                        .map(|f| f.indices.len() - 2)
                        .sum()
                } else {
                    12
                }
            })
            .sum();
        let triangle_count = (entity_tri_count + floor_tris.len()) as u32;
        file.write_all(&triangle_count.to_le_bytes()).map_err(|e| e.to_string())?;

        let ent_total = solid_entities.len().max(1);
        for (ei, ent) in solid_entities.into_iter().enumerate() {
            if ei % 32 == 0 {
                if progress.map_or(false, |pr| pr.is_cancelled()) {
                    return Err("Cancelled".to_string());
                }
                set_sub_prog(0.10 + 0.65 * (ei as f32 / ent_total as f32), "EXPORT_STAGE_WRITE", ei as u64, ent_total as u64);
            }
            let q = ent.rot_quat();
            if let Some(ref poly) = ent.poly {
                let w_verts = ent.get_world_vertices();
                let is_id = ent.is_identity_rot();
                for f in &poly.faces {
                    if f.indices.len() < 3 {
                        continue;
                    }
                    let n = if is_id {
                        glam::Vec3::from_array(f.normal).normalize_or_zero().to_array()
                    } else {
                        (q * glam::Vec3::from_array(f.normal)).normalize_or_zero().to_array()
                    };
                    let p0 = w_verts[f.indices[0] as usize].to_array();
                    for i in 1..(f.indices.len() - 1) {
                        let p1 = w_verts[f.indices[i] as usize].to_array();
                        let p2 = w_verts[f.indices[i + 1] as usize].to_array();
                        write_stl_tri(&mut file, n, p0, p1, p2)?;
                    }
                }
                continue;
            }

            let obb = ent.get_obb_corners();
            let c0 = obb[4].to_array();
            let c1 = obb[5].to_array();
            let c2 = obb[6].to_array();
            let c3 = obb[7].to_array();
            let c4 = obb[1].to_array();
            let c5 = obb[0].to_array();
            let c6 = obb[3].to_array();
            let c7 = obb[2].to_array();

            let rn = |v: glam::Vec3| (q * v).normalize_or_zero().to_array();
            let quads = [
                (c0, c1, c2, c3, rn(glam::Vec3::Z)),     // Front
                (c4, c5, c6, c7, rn(glam::Vec3::NEG_Z)), // Back
                (c3, c2, c7, c6, rn(glam::Vec3::Y)),     // Top
                (c5, c4, c1, c0, rn(glam::Vec3::NEG_Y)), // Bottom
                (c1, c4, c7, c2, rn(glam::Vec3::X)),     // Right
                (c5, c0, c3, c6, rn(glam::Vec3::NEG_X)), // Left
            ];

            for (p0, p1, p2, p3, n) in quads {
                write_stl_tri(&mut file, n, p0, p1, p2)?;
                write_stl_tri(&mut file, n, p0, p2, p3)?;
            }
        }

        let ft_tot = floor_tris.len().max(1);
        for (fi, (p0, p1, p2)) in floor_tris.into_iter().enumerate() {
            if fi % 64 == 0 {
                if progress.map_or(false, |pr| pr.is_cancelled()) {
                    return Err("Cancelled".to_string());
                }
                set_sub_prog(0.75 + 0.24 * (fi as f32 / ft_tot as f32), "EXPORT_STAGE_WRITE", fi as u64, ft_tot as u64);
            }
            let n = [0.0, 1.0, 0.0];
            write_stl_tri(&mut file, n, p0, p1, p2)?;
        }
        set_sub_prog(1.0, "EXPORT_STAGE_WRITE", 1, 1);

        Ok(())
    }

    #[allow(dead_code)]
    pub fn export_glb_subspace(filename: &str, scene: &Scene, subspace: u8) -> Result<(), String> {
        Self::export_glb_subspace_ex(filename, &scene.entities, subspace, None, 0, 1)
    }

    fn export_glb_subspace_ex(
        filename: &str,
        entities: &[Entity],
        subspace: u8,
        progress: Option<&IoProgressHandle>,
        sub_idx: usize,
        sub_count: usize,
    ) -> Result<(), String> {
        let base_p = sub_idx as f32 / sub_count.max(1) as f32;
        let span_p = 1.0 / sub_count.max(1) as f32;
        let set_sub_prog = |local_f: f32, stage: &'static str, done: u64, tot: u64| {
            if let Some(pr) = progress {
                pr.set(Some(base_p + span_p * local_f.clamp(0.0, 1.0)), stage, done, tot);
            }
        };
        if progress.map_or(false, |pr| pr.is_cancelled()) {
            return Err("Cancelled".to_string());
        }
        set_sub_prog(0.02, "EXPORT_STAGE_GEO", 0, 0);

        // Direct binary GLB 2.0 container generation without heavy C runtime
        let mut file = File::create(filename).map_err(|e| e.to_string())?;

        let mut positions: Vec<f32> = Vec::new();
        let mut normals: Vec<f32> = Vec::new();
        let mut colors: Vec<f32> = Vec::new();
        let mut texcoords: Vec<f32> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();

        let solid_ents: Vec<&Entity> = entities
            .iter()
            .filter(|e| e.subspace == subspace && !e.is_hole && !e.is_portal)
            .collect();
        let ent_total = solid_ents.len().max(1);

        let mut idx_base = 0u32;
        for (ei, ent) in solid_ents.into_iter().enumerate() {
            if ei % 32 == 0 {
                if progress.map_or(false, |pr| pr.is_cancelled()) {
                    return Err("Cancelled".to_string());
                }
                set_sub_prog(0.05 + 0.55 * (ei as f32 / ent_total as f32), "EXPORT_STAGE_GEO", ei as u64, ent_total as u64);
            }
            let q = ent.rot_quat();
            if let Some(ref poly) = ent.poly {
                let w_verts = ent.get_world_vertices();
                let is_id = ent.is_identity_rot();
                for f in &poly.faces {
                    if f.indices.len() < 3 {
                        continue;
                    }
                    let n = if is_id {
                        glam::Vec3::from_array(f.normal).normalize_or_zero().to_array()
                    } else {
                        (q * glam::Vec3::from_array(f.normal)).normalize_or_zero().to_array()
                    };
                    let col = [f.color[0], f.color[1], f.color[2], f.color[3]];
                    let vc = f.indices.len() as u32;
                    for &vi in &f.indices {
                        let wp = w_verts[vi as usize].to_array();
                        let lv = glam::Vec3::from_array(poly.verts[vi as usize]);
                        let uv = Self::poly_face_vertex_uv(f, lv);
                        positions.extend_from_slice(&wp);
                        normals.extend_from_slice(&n);
                        colors.extend_from_slice(&col);
                        texcoords.extend_from_slice(&uv);
                    }
                    for i in 1..(vc - 1) {
                        indices.push(idx_base);
                        indices.push(idx_base + i);
                        indices.push(idx_base + i + 1);
                    }
                    idx_base += vc;
                }
                continue;
            }

            let obb = ent.get_obb_corners();

            let c0 = obb[4].to_array();
            let c1 = obb[5].to_array();
            let c2 = obb[6].to_array();
            let c3 = obb[7].to_array();
            let c4 = obb[1].to_array();
            let c5 = obb[0].to_array();
            let c6 = obb[3].to_array();
            let c7 = obb[2].to_array();

            let rn = |v: glam::Vec3| (q * v).normalize_or_zero().to_array();
            // (Quad corners, Normal, Face index in ent.faces_colors)
            let quads = [
                (c0, c1, c2, c3, rn(glam::Vec3::Z), 4usize),     // Front (+Z)
                (c4, c5, c6, c7, rn(glam::Vec3::NEG_Z), 5usize), // Back (-Z)
                (c3, c2, c7, c6, rn(glam::Vec3::Y), 2usize),     // Top (+Y)
                (c5, c4, c1, c0, rn(glam::Vec3::NEG_Y), 3usize), // Bottom (-Y)
                (c1, c4, c7, c2, rn(glam::Vec3::X), 0usize),     // Right (+X)
                (c5, c0, c3, c6, rn(glam::Vec3::NEG_X), 1usize), // Left (-X)
            ];

            for (p0, p1, p2, p3, n, f_idx) in quads {
                positions.extend_from_slice(&p0);
                positions.extend_from_slice(&p1);
                positions.extend_from_slice(&p2);
                positions.extend_from_slice(&p3);

                let uv_quad = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
                for uv in uv_quad {
                    normals.extend_from_slice(&n);
                    let col = ent.faces_colors[f_idx];
                    colors.extend_from_slice(&[col[0], col[1], col[2], col[3]]);
                    texcoords.extend_from_slice(&uv);
                }

                indices.push(idx_base);
                indices.push(idx_base + 1);
                indices.push(idx_base + 2);
                indices.push(idx_base);
                indices.push(idx_base + 2);
                indices.push(idx_base + 3);

                idx_base += 4;
            }
        }

        // Export ground floor triangles into GLB
        set_sub_prog(0.62, "EXPORT_STAGE_GEO", 0, 0);
        let floor_tris = Self::build_ground_floor_tris_for_subspace(entities, subspace);
        let gr = [COLOR_GROUND.x, COLOR_GROUND.y, COLOR_GROUND.z, 1.0];
        let gn = [0.0, 1.0, 0.0];

        for (p0, p1, p2) in floor_tris {
            positions.extend_from_slice(&p0);
            positions.extend_from_slice(&p1);
            positions.extend_from_slice(&p2);

            for p in [p0, p1, p2] {
                normals.extend_from_slice(&gn);
                colors.extend_from_slice(&gr);
                texcoords.extend_from_slice(&[p[0] * UV_SCALE, p[2] * UV_SCALE]);
            }

            indices.push(idx_base);
            indices.push(idx_base + 1);
            indices.push(idx_base + 2);

            idx_base += 3;
        }

        let mut bin_data = Vec::new();
        for &idx in &indices {
            bin_data.extend_from_slice(&idx.to_le_bytes());
        }
        let indices_byte_len = bin_data.len();

        for &pos in &positions {
            bin_data.extend_from_slice(&pos.to_le_bytes());
        }
        let pos_byte_len = positions.len() * 4;

        for &norm in &normals {
            bin_data.extend_from_slice(&norm.to_le_bytes());
        }
        let norm_byte_len = normals.len() * 4;

        for &col in &colors {
            bin_data.extend_from_slice(&col.to_le_bytes());
        }
        let color_byte_len = colors.len() * 4;

        for &uv in &texcoords {
            bin_data.extend_from_slice(&uv.to_le_bytes());
        }
        let uv_byte_len = texcoords.len() * 4;

        while bin_data.len() % 4 != 0 {
            bin_data.push(0);
        }

        let norm_offset = indices_byte_len + pos_byte_len;
        let color_offset = norm_offset + norm_byte_len;
        let uv_offset = color_offset + color_byte_len;

        let json_text = format!(
            r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":1,"NORMAL":2,"COLOR_0":3,"TEXCOORD_0":4}},"indices":0}}]}}],"buffers":[{{"byteLength":{total_bin}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{ind_len},"target":34963}},{{"buffer":0,"byteOffset":{ind_len},"byteLength":{pos_len},"target":34962}},{{"buffer":0,"byteOffset":{norm_offset},"byteLength":{norm_len},"target":34962}},{{"buffer":0,"byteOffset":{color_offset},"byteLength":{color_len},"target":34962}},{{"buffer":0,"byteOffset":{uv_offset},"byteLength":{uv_len},"target":34962}}],"accessors":[{{"bufferView":0,"byteOffset":0,"componentType":5125,"count":{ind_count},"type":"SCALAR"}},{{"bufferView":1,"byteOffset":0,"componentType":5126,"count":{pos_count},"type":"VEC3"}},{{"bufferView":2,"byteOffset":0,"componentType":5126,"count":{norm_count},"type":"VEC3"}},{{"bufferView":3,"byteOffset":0,"componentType":5126,"count":{color_count},"type":"VEC4"}},{{"bufferView":4,"byteOffset":0,"componentType":5126,"count":{uv_count},"type":"VEC2"}}]}}"#,
            total_bin = bin_data.len(),
            ind_len = indices_byte_len,
            pos_len = pos_byte_len,
            norm_offset = norm_offset,
            norm_len = norm_byte_len,
            color_offset = color_offset,
            color_len = color_byte_len,
            uv_offset = uv_offset,
            uv_len = uv_byte_len,
            ind_count = indices.len(),
            pos_count = positions.len() / 3,
            norm_count = normals.len() / 3,
            color_count = colors.len() / 4,
            uv_count = texcoords.len() / 2
        );

        let mut json_bytes = json_text.into_bytes();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }

        // GLB Header: magic (0x46546C67), version (2), length
        let total_length = 12 + 8 + json_bytes.len() + 8 + bin_data.len();
        file.write_all(&0x46546C67u32.to_le_bytes()).map_err(|e| e.to_string())?;
        file.write_all(&2u32.to_le_bytes()).map_err(|e| e.to_string())?;
        file.write_all(&(total_length as u32).to_le_bytes()).map_err(|e| e.to_string())?;

        // JSON Chunk
        file.write_all(&(json_bytes.len() as u32).to_le_bytes()).map_err(|e| e.to_string())?;
        file.write_all(&0x4E4F534Au32.to_le_bytes()).map_err(|e| e.to_string())?;
        file.write_all(&json_bytes).map_err(|e| e.to_string())?;

        if progress.map_or(false, |pr| pr.is_cancelled()) {
            return Err("Cancelled".to_string());
        }
        set_sub_prog(0.82, "EXPORT_STAGE_WRITE", 0, 0);

        // BIN Chunk
        file.write_all(&(bin_data.len() as u32).to_le_bytes()).map_err(|e| e.to_string())?;
        file.write_all(&0x004E4942u32.to_le_bytes()).map_err(|e| e.to_string())?;
        let total_bin_len = bin_data.len().max(1);
        let mut off = 0usize;
        while off < bin_data.len() {
            if progress.map_or(false, |pr| pr.is_cancelled()) {
                return Err("Cancelled".to_string());
            }
            let end = (off + 256 * 1024).min(bin_data.len());
            file.write_all(&bin_data[off..end]).map_err(|e| e.to_string())?;
            off = end;
            set_sub_prog(
                0.82 + 0.18 * (off as f32 / total_bin_len as f32),
                "EXPORT_STAGE_WRITE",
                off as u64,
                total_bin_len as u64,
            );
        }
        set_sub_prog(1.0, "EXPORT_STAGE_WRITE", 1, 1);

        Ok(())
    }
}

fn write_stl_tri(file: &mut File, normal: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3]) -> Result<(), String> {
    for n in normal {
        file.write_all(&n.to_le_bytes()).map_err(|e| e.to_string())?;
    }
    for p in [p1, p2, p3] {
        for coord in p {
            file.write_all(&coord.to_le_bytes()).map_err(|e| e.to_string())?;
        }
    }
    file.write_all(&0u16.to_le_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}