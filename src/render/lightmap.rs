use glam::{Mat4, Quat, Vec2, Vec3};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use super::texture_manager::BakedTextureSample;
use crate::config::{CHUNK_SIZE, COLOR_GROUND};
use crate::math::{point_in_convex_polygon_2d, Ray};
use crate::scene::{default_face_uv_axes, Entity, SpatialGrid};
use crate::tools::{
    compute_convex_hull_2d_f32, compute_portal_transform, is_ground_level_portal, portal_axes,
    portal_half_extents,
};

pub const LIGHTMAP_ATLAS_SIZE: u32 = 2048;
pub const MAX_LIGHTMAP_LAYERS: u32 = 16;
pub const LIGHTMAP_UPLOAD_STRIP_ROWS: u32 = 512;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BakeSettings {
    pub lightmap_quality: f32,      // 0..100
    pub gi_intensity: f32,          // 0..100
    pub stained_glass_quality: f32, // 0..100
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self {
            lightmap_quality: 75.0,
            gi_intensity: 50.0,
            stained_glass_quality: 80.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LightmapRect {
    pub layer: u32,
    pub ax: u32,
    pub ay: u32,
    pub inner_w: u32,
    pub inner_h: u32,
    pub uv_min: [f32; 2],
    pub uv_max: [f32; 2],
}

#[derive(Debug, Clone)]
pub struct LightmapLayout {
    pub version: u64,
    pub face_rects: HashMap<(String, usize), LightmapRect>,
    pub floor_rects: HashMap<(i32, i32), LightmapRect>,
    pub floor_rects_by_subspace: [HashMap<(i32, i32), LightmapRect>; 10],
}

impl LightmapLayout {
    pub fn empty() -> Self {
        Self {
            version: 0,
            face_rects: HashMap::new(),
            floor_rects: HashMap::new(),
            floor_rects_by_subspace: std::array::from_fn(|_| HashMap::new()),
        }
    }
}

#[derive(Clone)]
pub struct BakedAtlasPayload {
    pub version: u64,
    pub layers: u32,
    pub layout: LightmapLayout,
    pub direct_rgba: Vec<f32>,
    pub sky_rgba: Vec<u8>,
    pub probe_dims: [u32; 3],
    pub probe_min: Vec3,
    pub probe_max: Vec3,
    pub probe_rgba: Vec<f32>,
    pub sub_probes: [([u32; 3], Vec3, Vec3, Vec<f32>); 10],
    bake_settings: BakeSettings,
    surfaces: Vec<BakeSurface>,
}

#[derive(Clone)]
struct AreaLightFace {
    ent_idx: usize,
    center: Vec3,
    face_normal: Vec3,
    u_dir: Vec3,
    v_dir: Vec3,
    half_u: f32,
    half_v: f32,
    verts: Vec<Vec3>,
    tris: Vec<([Vec3; 3], f32)>,
    aabb_min: Vec3,
    aabb_max: Vec3,
    color: Vec3,
    range_sq: f32,
}

#[derive(Clone)]
struct PolyOccData {
    local_planes: Vec<(Vec3, f32)>,
}

#[derive(Clone, Copy)]
struct OccProp {
    min: Vec3,
    max: Vec3,
    pos: Vec3,
    half: Vec3,
    rot: Quat,
    inv_rot: Quat,
    is_id_rot: bool,
    poly_idx: usize,
    color: Vec3,
    opacity: f32,
    has_trans_tex: bool,
    is_mixed_trans: bool,
    is_portal: bool,
    is_door: bool,
}

#[inline]
fn ray_poly_local_t_normal_face(
    l_ray: &Ray,
    planes: &[(Vec3, f32)],
    pad: f32,
) -> Option<(f32, f32, Vec3, usize)> {
    if planes.len() < 4 {
        return None;
    }
    let mut t_enter = f32::NEG_INFINITY;
    let mut t_exit = f32::INFINITY;
    let mut hit_normal = Vec3::Y;
    let mut hit_face = 0usize;
    let mut exit_normal = Vec3::Y;
    let mut exit_face = 0usize;
    for (fi, &(n, d)) in planes.iter().enumerate() {
        let eff_d = d + pad;
        let num = eff_d - n.dot(l_ray.origin);
        let den = n.dot(l_ray.dir);
        if den.abs() < 1e-8 {
            if num < -1e-5 {
                return None;
            }
        } else {
            let t = num / den;
            if den < 0.0 {
                if t > t_enter {
                    t_enter = t;
                    hit_normal = n;
                    hit_face = fi;
                }
            } else if t < t_exit {
                t_exit = t;
                exit_normal = n;
                exit_face = fi;
            }
            if t_enter > t_exit + 1e-5 {
                return None;
            }
        }
    }
    if t_exit < 0.0 {
        return None;
    }
    if t_enter <= 0.0001 {
        Some((0.0, t_exit, exit_normal, exit_face))
    } else {
        Some((t_enter, t_exit, hit_normal, hit_face))
    }
}

#[inline]
fn point_inside_occ(p: Vec3, occ: &OccProp, poly_occs: &[PolyOccData], shrink: f32) -> bool {
    if p.x <= occ.min.x + shrink
        || p.x >= occ.max.x - shrink
        || p.y <= occ.min.y + shrink
        || p.y >= occ.max.y - shrink
        || p.z <= occ.min.z + shrink
        || p.z >= occ.max.z - shrink
    {
        return false;
    }
    if occ.poly_idx != usize::MAX {
        let lp = if occ.is_id_rot {
            p - occ.pos
        } else {
            occ.inv_rot * (p - occ.pos)
        };
        for &(n, d) in &poly_occs[occ.poly_idx].local_planes {
            if n.dot(lp) >= d - shrink {
                return false;
            }
        }
        return true;
    }
    if occ.is_id_rot {
        return true;
    }
    let lp = occ.inv_rot * (p - occ.pos);
    lp.x.abs() < occ.half.x - shrink
        && lp.y.abs() < occ.half.y - shrink
        && lp.z.abs() < occ.half.z - shrink
}

#[inline]
fn ray_occ_t(ray: &Ray, occ: &OccProp, poly_occs: &[PolyOccData], pad: f32) -> Option<(f32, f32)> {
    if occ.poly_idx != usize::MAX {
        if ray_aabb_t(ray, occ.min - Vec3::splat(pad), occ.max + Vec3::splat(pad)).is_none() {
            return None;
        }
        let l_ray = if occ.is_id_rot {
            Ray {
                origin: ray.origin - occ.pos,
                dir: ray.dir,
            }
        } else {
            Ray {
                origin: occ.inv_rot * (ray.origin - occ.pos),
                dir: (occ.inv_rot * ray.dir).normalize_or_zero(),
            }
        };
        let (t0, t1, _, _) =
            ray_poly_local_t_normal_face(&l_ray, &poly_occs[occ.poly_idx].local_planes, pad)?;
        return Some((t0, t1));
    }
    if occ.is_id_rot {
        return ray_aabb_t(ray, occ.min - Vec3::splat(pad), occ.max + Vec3::splat(pad));
    }
    if ray_aabb_t(ray, occ.min - Vec3::splat(pad), occ.max + Vec3::splat(pad)).is_none() {
        return None;
    }
    let l_ray = Ray {
        origin: occ.inv_rot * (ray.origin - occ.pos),
        dir: (occ.inv_rot * ray.dir).normalize_or_zero(),
    };
    let h = occ.half + Vec3::splat(pad);
    ray_aabb_t(&l_ray, -h, h)
}

#[inline]
fn ray_occ_t_normal(
    ray: &Ray,
    occ: &OccProp,
    poly_occs: &[PolyOccData],
    pad: f32,
) -> Option<(f32, f32, Vec3)> {
    if occ.poly_idx != usize::MAX {
        if ray_aabb_t(ray, occ.min - Vec3::splat(pad), occ.max + Vec3::splat(pad)).is_none() {
            return None;
        }
        let l_ray = if occ.is_id_rot {
            Ray {
                origin: ray.origin - occ.pos,
                dir: ray.dir,
            }
        } else {
            Ray {
                origin: occ.inv_rot * (ray.origin - occ.pos),
                dir: (occ.inv_rot * ray.dir).normalize_or_zero(),
            }
        };
        let (t0, t1, l_norm, _) =
            ray_poly_local_t_normal_face(&l_ray, &poly_occs[occ.poly_idx].local_planes, pad)?;
        let w_norm = if occ.is_id_rot {
            l_norm
        } else {
            (occ.rot * l_norm).normalize_or_zero()
        };
        return Some((t0, t1, w_norm));
    }
    if occ.is_id_rot {
        return ray_aabb_t_normal(ray, occ.min - Vec3::splat(pad), occ.max + Vec3::splat(pad));
    }
    if ray_aabb_t(ray, occ.min - Vec3::splat(pad), occ.max + Vec3::splat(pad)).is_none() {
        return None;
    }
    let l_ray = Ray {
        origin: occ.inv_rot * (ray.origin - occ.pos),
        dir: (occ.inv_rot * ray.dir).normalize_or_zero(),
    };
    let h = occ.half + Vec3::splat(pad);
    let (t0, t1, l_norm) = ray_aabb_t_normal(&l_ray, -h, h)?;
    Some((t0, t1, (occ.rot * l_norm).normalize_or_zero()))
}

fn build_area_tris(verts: &[Vec3]) -> Vec<([Vec3; 3], f32)> {
    if verts.len() < 3 {
        return Vec::new();
    }
    let mut tris = Vec::with_capacity(verts.len() - 2);
    let mut cum = 0.0f32;
    for i in 1..(verts.len() - 1) {
        let area = 0.5 * (verts[i] - verts[0]).cross(verts[i + 1] - verts[0]).length();
        if area > 1e-6 {
            cum += area;
            tris.push(([verts[0], verts[i], verts[i + 1]], cum));
        }
    }
    if cum > 1e-6 {
        for (_, c) in &mut tris {
            *c /= cum;
        }
        if let Some(last) = tris.last_mut() {
            last.1 = 1.0;
        }
    }
    tris
}

#[inline]
fn sample_area_light_point(l: &AreaLightFace, ru: f32, rv: f32) -> Vec3 {
    if l.tris.is_empty() {
        let off_u = if l.half_u < 0.05 {
            0.0
        } else {
            (ru * 0.94 + 0.03 - 0.5) * 2.0 * l.half_u
        };
        let off_v = if l.half_v < 0.05 {
            0.0
        } else {
            (rv * 0.94 + 0.03 - 0.5) * 2.0 * l.half_v
        };
        return l.center + l.u_dir * off_u + l.v_dir * off_v;
    }
    let mut selected = &l.tris[l.tris.len() - 1].0;
    let mut prev_c = 0.0f32;
    let mut u_local = ru;
    for (tri, c) in &l.tris {
        if ru <= *c {
            selected = tri;
            let span = (*c - prev_c).max(1e-5);
            u_local = ((ru - prev_c) / span).clamp(0.0, 1.0);
            break;
        }
        prev_c = *c;
    }
    let s1 = (u_local * 0.94 + 0.03).clamp(0.0, 1.0).sqrt();
    let r2 = (rv * 0.94 + 0.03).clamp(0.0, 1.0);
    let w0 = 1.0 - s1;
    let w1 = s1 * (1.0 - r2);
    let w2 = s1 * r2;
    selected[0] * w0 + selected[1] * w1 + selected[2] * w2
}

#[inline]
fn closest_point_on_convex_poly_2d(pt: Vec2, poly: &[Vec2], centroid: Vec2) -> Vec2 {
    if point_in_convex_polygon_2d(pt, poly, 0.0) {
        return pt;
    }
    let mut best_p = centroid;
    let mut best_d2 = f32::INFINITY;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let ab = b - a;
        let len2 = ab.length_squared();
        let proj = if len2 > 1e-8 {
            a + ab * ((pt - a).dot(ab) / len2).clamp(0.0, 1.0)
        } else {
            a
        };
        let d2 = (proj - pt).length_squared();
        if d2 < best_d2 {
            best_d2 = d2;
            best_p = proj;
        }
    }
    best_p.lerp(centroid, 0.015)
}

struct DenseOccGrid {
    built: bool,
    min_c: [i32; 3],
    dims: [usize; 3],
    bounds_min: Vec3,
    bounds_max: Vec3,
    cells: Vec<(u32, u32)>,
    indices: Vec<usize>,
}

impl DenseOccGrid {
    fn build(occ_props: &[OccProp]) -> Self {
        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        let mut any_occ = false;
        for occ in occ_props {
            if occ.opacity < 0.005 && !occ.has_trans_tex {
                continue;
            }
            bmin = bmin.min(occ.min);
            bmax = bmax.max(occ.max);
            any_occ = true;
        }
        if !any_occ {
            return Self {
                built: true,
                min_c: [0; 3],
                dims: [0; 3],
                bounds_min: Vec3::ZERO,
                bounds_max: Vec3::ZERO,
                cells: Vec::new(),
                indices: Vec::new(),
            };
        }
        bmin -= Vec3::splat(0.15);
        bmax += Vec3::splat(0.15);
        let scx = (bmin.x / CHUNK_SIZE).floor() as i32;
        let scy = (bmin.y / CHUNK_SIZE).floor() as i32;
        let scz = (bmin.z / CHUNK_SIZE).floor() as i32;
        let ecx = (bmax.x / CHUNK_SIZE).floor() as i32;
        let ecy = (bmax.y / CHUNK_SIZE).floor() as i32;
        let ecz = (bmax.z / CHUNK_SIZE).floor() as i32;

        let nx = (ecx - scx + 1).max(1) as usize;
        let ny = (ecy - scy + 1).max(1) as usize;
        let nz = (ecz - scz + 1).max(1) as usize;
        let total_cells = nx.saturating_mul(ny).saturating_mul(nz);
        if total_cells > 32_768 {
            return Self {
                built: false,
                min_c: [0; 3],
                dims: [0; 3],
                bounds_min: bmin,
                bounds_max: bmax,
                cells: Vec::new(),
                indices: Vec::new(),
            };
        }

        let nxy = nx * ny;
        let mut counts = vec![0u32; total_cells];
        for occ in occ_props {
            if occ.opacity < 0.005 && !occ.has_trans_tex {
                continue;
            }
            let x0 = ((occ.min.x / CHUNK_SIZE).floor() as i32 - scx).clamp(0, nx as i32 - 1) as usize;
            let x1 = ((occ.max.x / CHUNK_SIZE).floor() as i32 - scx).clamp(0, nx as i32 - 1) as usize;
            let y0 = ((occ.min.y / CHUNK_SIZE).floor() as i32 - scy).clamp(0, ny as i32 - 1) as usize;
            let y1 = ((occ.max.y / CHUNK_SIZE).floor() as i32 - scy).clamp(0, ny as i32 - 1) as usize;
            let z0 = ((occ.min.z / CHUNK_SIZE).floor() as i32 - scz).clamp(0, nz as i32 - 1) as usize;
            let z1 = ((occ.max.z / CHUNK_SIZE).floor() as i32 - scz).clamp(0, nz as i32 - 1) as usize;
            for lz in z0..=z1 {
                for ly in y0..=y1 {
                    let row = lz * nxy + ly * nx;
                    for lx in x0..=x1 {
                        counts[row + lx] += 1;
                    }
                }
            }
        }

        let mut cells = vec![(0u32, 0u32); total_cells];
        let mut total_refs = 0u32;
        for i in 0..total_cells {
            cells[i] = (total_refs, 0);
            total_refs += counts[i];
        }
        let mut indices = vec![0usize; total_refs as usize];
        for (b_idx, occ) in occ_props.iter().enumerate() {
            if occ.opacity < 0.005 && !occ.has_trans_tex {
                continue;
            }
            let x0 = ((occ.min.x / CHUNK_SIZE).floor() as i32 - scx).clamp(0, nx as i32 - 1) as usize;
            let x1 = ((occ.max.x / CHUNK_SIZE).floor() as i32 - scx).clamp(0, nx as i32 - 1) as usize;
            let y0 = ((occ.min.y / CHUNK_SIZE).floor() as i32 - scy).clamp(0, ny as i32 - 1) as usize;
            let y1 = ((occ.max.y / CHUNK_SIZE).floor() as i32 - scy).clamp(0, ny as i32 - 1) as usize;
            let z0 = ((occ.min.z / CHUNK_SIZE).floor() as i32 - scz).clamp(0, nz as i32 - 1) as usize;
            let z1 = ((occ.max.z / CHUNK_SIZE).floor() as i32 - scz).clamp(0, nz as i32 - 1) as usize;
            for lz in z0..=z1 {
                for ly in y0..=y1 {
                    let row = lz * nxy + ly * nx;
                    for lx in x0..=x1 {
                        let ci = row + lx;
                        let (off, ref mut cur_len) = cells[ci];
                        indices[(off + *cur_len) as usize] = b_idx;
                        *cur_len += 1;
                    }
                }
            }
        }

        Self {
            built: true,
            min_c: [scx, scy, scz],
            dims: [nx, ny, nz],
            bounds_min: bmin,
            bounds_max: bmax,
            cells,
            indices,
        }
    }

    #[inline]
    fn cell_slice(&self, p: Vec3) -> &[usize] {
        if !self.built || self.indices.is_empty() {
            return &[];
        }
        let lx = (p.x / CHUNK_SIZE).floor() as i32 - self.min_c[0];
        let ly = (p.y / CHUNK_SIZE).floor() as i32 - self.min_c[1];
        let lz = (p.z / CHUNK_SIZE).floor() as i32 - self.min_c[2];
        if lx < 0 || ly < 0 || lz < 0 {
            return &[];
        }
        let (ux, uy, uz) = (lx as usize, ly as usize, lz as usize);
        if ux >= self.dims[0] || uy >= self.dims[1] || uz >= self.dims[2] {
            return &[];
        }
        let ci = uz * (self.dims[0] * self.dims[1]) + uy * self.dims[0] + ux;
        let (off, len) = self.cells[ci];
        &self.indices[off as usize..(off + len) as usize]
    }

    #[inline]
    fn traverse_ray<F>(&self, ray: &Ray, max_dist: f32, mut visitor: F)
    where
        F: FnMut(&[usize]) -> bool,
    {
        if self.indices.is_empty() {
            return;
        }
        let (t_entry, t_exit) = match ray_aabb_t(ray, self.bounds_min, self.bounds_max) {
            Some(te) => te,
            None => return,
        };
        let limit = max_dist.min(t_exit);
        if t_entry > limit {
            return;
        }
        let start_p = if t_entry > 0.0 {
            ray.origin + ray.dir * (t_entry + 1e-4)
        } else {
            ray.origin
        };

        let end_cx = self.min_c[0] + self.dims[0] as i32 - 1;
        let end_cy = self.min_c[1] + self.dims[1] as i32 - 1;
        let end_cz = self.min_c[2] + self.dims[2] as i32 - 1;
        let mut cx = ((start_p.x / CHUNK_SIZE).floor() as i32).clamp(self.min_c[0], end_cx);
        let mut cy = ((start_p.y / CHUNK_SIZE).floor() as i32).clamp(self.min_c[1], end_cy);
        let mut cz = ((start_p.z / CHUNK_SIZE).floor() as i32).clamp(self.min_c[2], end_cz);

        let setup = |origin_v: f32, dir_v: f32, cell_i: i32| -> (i32, f32, f32) {
            if dir_v.abs() < 1e-8 {
                (0, f32::INFINITY, f32::INFINITY)
            } else if dir_v > 0.0 {
                let nb = (cell_i as f32 + 1.0) * CHUNK_SIZE;
                (1, (nb - origin_v) / dir_v, CHUNK_SIZE / dir_v)
            } else {
                let nb = cell_i as f32 * CHUNK_SIZE;
                (-1, (nb - origin_v) / dir_v, -CHUNK_SIZE / dir_v)
            }
        };

        let (sx, mut tmax_x, tdel_x) = setup(ray.origin.x, ray.dir.x, cx);
        let (sy, mut tmax_y, tdel_y) = setup(ray.origin.y, ray.dir.y, cy);
        let (sz, mut tmax_z, tdel_z) = setup(ray.origin.z, ray.dir.z, cz);

        let nx = self.dims[0];
        let ny = self.dims[1];
        let nxy = nx * ny;
        let max_steps = nx + ny + self.dims[2] + 4;

        for _ in 0..max_steps {
            if cx < self.min_c[0] || cx > end_cx || cy < self.min_c[1] || cy > end_cy || cz < self.min_c[2] || cz > end_cz {
                break;
            }
            let lx = (cx - self.min_c[0]) as usize;
            let ly = (cy - self.min_c[1]) as usize;
            let lz = (cz - self.min_c[2]) as usize;
            let ci = lz * nxy + ly * nx + lx;
            let (off, len) = self.cells[ci];
            if len > 0 {
                let slice = &self.indices[off as usize..(off + len) as usize];
                if !visitor(slice) {
                    return;
                }
            }

            let t_next = if tmax_x <= tmax_y && tmax_x <= tmax_z {
                let t = tmax_x;
                tmax_x += tdel_x;
                cx += sx;
                t
            } else if tmax_y <= tmax_z {
                let t = tmax_y;
                tmax_y += tdel_y;
                cy += sy;
                t
            } else {
                let t = tmax_z;
                tmax_z += tdel_z;
                cz += sz;
                t
            };

            if t_next > limit {
                break;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct BounceVpl {
    ent_idx: usize,
    pos: Vec3,
    normal: Vec3,
    dir_rad: Vec3,
    sky_rad: Vec3,
    area: f32,
}

#[derive(Clone)]
struct BakePortal {
    uid: String,
    target_uid: String,
    dst_subspace: u8,
    src_occ_idx: usize,
    dst_occ_idx: usize,
    center: Vec3,
    right: Vec3,
    up: Vec3,
    normal: Vec3,
    hw: f32,
    hh: f32,
    bidirectional: bool,
    xform: Mat4,
    inv_xform: Mat4,
}

#[derive(Clone, Copy)]
struct PortalGateStep {
    center: Vec3,
    right: Vec3,
    up: Vec3,
    normal: Vec3,
    hw: f32,
    hh: f32,
    bidirectional: bool,
    dst_subspace: u8,
    src_occ_idx: usize,
    dst_occ_idx: usize,
    xform: Mat4,
}

#[derive(Clone)]
struct PortalAreaLight {
    light: AreaLightFace,
    gates: [Option<PortalGateStep>; 2],
    num_gates: usize,
}

#[derive(Clone)]
struct PortalBounceVpl {
    vpl: BounceVpl,
    gate: PortalGateStep,
}

struct SubspaceBakeCtx {
    subspace: u8,
    occ_entities: Vec<Entity>,
    static_grid: SpatialGrid,
    dense_grid: DenseOccGrid,
    occ_props: Vec<OccProp>,
    poly_occs: Vec<PolyOccData>,
    static_lights: Vec<AreaLightFace>,
    hole_aabbs: Vec<(Vec3, Vec3, Option<Vec<Vec2>>)>,
}

#[derive(Clone)]
struct BakeSurface {
    subspace: u8,
    key_ent: Option<(String, usize)>,
    key_floor: Option<(u8, i32, i32)>,
    ent_idx: usize,
    c1: Vec3,
    c2: Vec3,
    c4: Vec3,
    normal: Vec3,
    aabb_min: Vec3,
    aabb_max: Vec3,
    albedo_lin: Vec3,
    is_near_geometry: bool,
    poly_uv01: Option<Vec<Vec2>>,
    poly_area: f32,
    rect: LightmapRect,
}

/// Физический закон Бугера–Ламберта–Бера для прохождения света через цветной или плотный объект.
/// `glass_color` — линейный RGB цвет материала; `opacity = alpha * density`; `path_len` — толщина в метрах.
#[inline]
pub fn apply_glass_filter_physical(
    light_col: Vec3,
    opacity: f32,
    glass_color: Vec3,
    path_len: f32,
) -> Vec3 {
    if opacity >= 0.98 {
        return Vec3::ZERO;
    }
    if opacity <= 0.005 {
        return light_col;
    }

    let op = opacity.clamp(0.0, 0.98);
    let surf_trans = (1.0 - op).powf(1.35);
    let g_lin = glass_color.clamp(Vec3::splat(0.005), Vec3::ONE);

    let tint_mix = (op * 1.9).clamp(0.0, 1.0);
    let tint_surf = Vec3::ONE.lerp(g_lin, tint_mix);

    let base_sigma = -(1.0 - op * 0.92).max(0.02).ln() * 1.4;
    let tint_sigma = Vec3::new(-g_lin.x.ln(), -g_lin.y.ln(), -g_lin.z.ln()) * (0.45 + op * 2.2);
    let d = path_len.max(0.0);
    let vol_atten = Vec3::new(
        (-(base_sigma + tint_sigma.x) * d).exp(),
        (-(base_sigma + tint_sigma.y) * d).exp(),
        (-(base_sigma + tint_sigma.z) * d).exp(),
    );

    light_col * tint_surf * surf_trans * vol_atten
}

#[inline]
fn sample_occluder_face_rgba(
    ent: &Entity,
    hit_point: Vec3,
    normal: Vec3,
    textures: &HashMap<String, Arc<BakedTextureSample>>,
) -> (Vec3, f32) {
    let is_id = ent.is_identity_rot();
    let (local_hit, local_n) = if is_id {
        (hit_point - ent.pos, normal)
    } else {
        let inv_q = ent.rot_quat().inverse();
        (inv_q * (hit_point - ent.pos), inv_q * normal)
    };
    if let Some(ref poly) = ent.poly {
        if !poly.faces.is_empty() {
            let mut best_fi = 0usize;
            let mut best_dot = f32::NEG_INFINITY;
            for (fi, f) in poly.faces.iter().enumerate() {
                let d = local_n.dot(Vec3::from_array(f.normal));
                if d > best_dot {
                    best_dot = d;
                    best_fi = fi;
                }
            }
            let f = &poly.faces[best_fi];
            let mut rgb_srgb = Vec3::new(f.color[0], f.color[1], f.color[2]);
            let mut alpha = f.color[3].clamp(0.0, 1.0);
            if let Some(tex_path) = &f.texture {
                let smp_opt = textures
                    .get(tex_path)
                    .or_else(|| textures.get(&tex_path.replace('\\', "/")));
                if let Some(smp) = smp_opt {
                    let uv_o = Vec3::from_array(f.uv_origin);
                    let uv_u = Vec3::from_array(f.uv_u);
                    let uv_v = Vec3::from_array(f.uv_v);
                    let u_len = uv_u.length();
                    let v_len = uv_v.length();
                    let raw_u = if u_len > 1e-5 {
                        (local_hit - uv_o).dot(uv_u) / (u_len * u_len)
                    } else {
                        0.5
                    };
                    let raw_v = if v_len > 1e-5 {
                        (local_hit - uv_o).dot(uv_v) / (v_len * v_len)
                    } else {
                        0.5
                    };
                    let face_aspect = if v_len > 0.001 { u_len / v_len } else { 1.0 };
                    let curr = f
                        .uv_data
                        .transform_face_uv(Vec2::new(raw_u, raw_v), face_aspect);
                    let tex_rgba = smp.sample_uv(curr.x, curr.y, f.tiling);
                    rgb_srgb *= Vec3::new(tex_rgba[0], tex_rgba[1], tex_rgba[2]);
                    alpha *= tex_rgba[3];
                }
            }
            let lin_col = Vec3::new(
                rgb_srgb.x.max(0.0).powf(2.2),
                rgb_srgb.y.max(0.0).powf(2.2),
                rgb_srgb.z.max(0.0).powf(2.2),
            );
            return (lin_col, alpha * ent.density);
        }
    }
    let f_idx = if local_n.x.abs() > local_n.y.abs() && local_n.x.abs() > local_n.z.abs() {
        if local_n.x > 0.0 { 0 } else { 1 }
    } else if local_n.y.abs() > local_n.x.abs() && local_n.y.abs() > local_n.z.abs() {
        if local_n.y > 0.0 { 2 } else { 3 }
    } else if local_n.z > 0.0 {
        4
    } else {
        5
    };

    let c = ent.faces_colors[f_idx];
    let mut rgb_srgb = Vec3::new(c[0], c[1], c[2]);
    let mut alpha = c[3].clamp(0.0, 1.0);

    if let Some(tex_path) = &ent.faces_textures[f_idx] {
        let smp_opt = textures
            .get(tex_path)
            .or_else(|| textures.get(&tex_path.replace('\\', "/")));
        if let Some(smp) = smp_opt {
            let s = ent.scale;
            let min_p = -s * 0.5;
            let (raw_u, raw_v, face_aspect) = match f_idx {
                0 => (
                    if s.z > 1e-4 { 1.0 - (local_hit.z - min_p.z) / s.z } else { 0.5 },
                    if s.y > 1e-4 { (local_hit.y - min_p.y) / s.y } else { 0.5 },
                    if s.y > 0.001 { s.z / s.y } else { 1.0 },
                ),
                1 => (
                    if s.z > 1e-4 { (local_hit.z - min_p.z) / s.z } else { 0.5 },
                    if s.y > 1e-4 { (local_hit.y - min_p.y) / s.y } else { 0.5 },
                    if s.y > 0.001 { s.z / s.y } else { 1.0 },
                ),
                2 => (
                    if s.x > 1e-4 { (local_hit.x - min_p.x) / s.x } else { 0.5 },
                    if s.z > 1e-4 { 1.0 - (local_hit.z - min_p.z) / s.z } else { 0.5 },
                    if s.z > 0.001 { s.x / s.z } else { 1.0 },
                ),
                3 => (
                    if s.x > 1e-4 { (local_hit.x - min_p.x) / s.x } else { 0.5 },
                    if s.z > 1e-4 { (local_hit.z - min_p.z) / s.z } else { 0.5 },
                    if s.z > 0.001 { s.x / s.z } else { 1.0 },
                ),
                4 => (
                    if s.x > 1e-4 { (local_hit.x - min_p.x) / s.x } else { 0.5 },
                    if s.y > 1e-4 { (local_hit.y - min_p.y) / s.y } else { 0.5 },
                    if s.y > 0.001 { s.x / s.y } else { 1.0 },
                ),
                _ => (
                    if s.x > 1e-4 { 1.0 - (local_hit.x - min_p.x) / s.x } else { 0.5 },
                    if s.y > 1e-4 { (local_hit.y - min_p.y) / s.y } else { 0.5 },
                    if s.y > 0.001 { s.x / s.y } else { 1.0 },
                ),
            };

            let curr = ent.faces_uv_data[f_idx]
                .transform_face_uv(Vec2::new(raw_u, raw_v), face_aspect);

            let tex_rgba = smp.sample_uv(curr.x, curr.y, ent.faces_tiling[f_idx]);
            rgb_srgb *= Vec3::new(tex_rgba[0], tex_rgba[1], tex_rgba[2]);
            alpha *= tex_rgba[3];
        }
    }

    let lin_col = Vec3::new(
        rgb_srgb.x.max(0.0).powf(2.2),
        rgb_srgb.y.max(0.0).powf(2.2),
        rgb_srgb.z.max(0.0).powf(2.2),
    );
    (lin_col, alpha * ent.density)
}

pub struct LightmapBaker;

impl LightmapBaker {
    fn build_door_group_set(entities: &[Entity]) -> HashSet<String> {
        let mut door_gids = HashSet::new();
        for e in entities {
            if e.is_door {
                if let Some(gid) = &e.group_id {
                    door_gids.insert(gid.clone());
                }
            }
        }
        door_gids
    }

    #[inline]
    fn is_door_entity(ent: &Entity, door_gids: &HashSet<String>) -> bool {
        if ent.is_door {
            return true;
        }
        if let Some(gid) = &ent.group_id {
            return door_gids.contains(gid);
        }
        false
    }

    fn is_face_hidden_by_neighbor(
        ent: &Entity,
        ent_idx: usize,
        c_idx: usize,
        entities: &[Entity],
        grid: &SpatialGrid,
        door_gids: &HashSet<String>,
    ) -> bool {
        if ent.is_poly()
            || !ent.is_identity_rot()
            || ent.faces_colors[c_idx][3] < 0.99
            || ent.density < 0.99
            || ent.faces_reflectivity[c_idx] > 0.01
        {
            return false;
        }
        let (min_a, max_a) = ent.get_aabb();
        let opp_idx = match c_idx {
            0 => 1,
            1 => 0,
            2 => 3,
            3 => 2,
            4 => 5,
            5 => 4,
            _ => return false,
        };
        let eps = 0.005f32;
        let face_center = match c_idx {
            0 => Vec3::new(max_a.x, ent.pos.y, ent.pos.z),
            1 => Vec3::new(min_a.x, ent.pos.y, ent.pos.z),
            2 => Vec3::new(ent.pos.x, max_a.y, ent.pos.z),
            3 => Vec3::new(ent.pos.x, min_a.y, ent.pos.z),
            4 => Vec3::new(ent.pos.x, ent.pos.y, max_a.z),
            _ => Vec3::new(ent.pos.x, ent.pos.y, min_a.z),
        };
        let nearby = grid.get_nearby_entities_in_subspace(ent.subspace, face_center, 1);
        for other_idx in nearby {
            if other_idx == ent_idx || other_idx >= entities.len() {
                continue;
            }
            let other = &entities[other_idx];
            if other.subspace != ent.subspace
                || other.is_hole
                || other.is_portal
                || other.is_animating
                || other.is_poly()
                || !other.is_identity_rot()
                || Self::is_door_entity(other, door_gids)
            {
                continue;
            }
            if other.density < 0.99 || other.faces_colors[opp_idx][3] < 0.99 {
                continue;
            }
            if other.faces_textures[opp_idx]
                .as_deref()
                .map_or(false, |tp| !crate::render::is_audio_extension(tp))
            {
                continue;
            }
            let (min_b, max_b) = other.get_aabb();
            let covered = match c_idx {
                0 => (max_a.x - min_b.x).abs() < eps && min_b.y <= min_a.y + eps && max_b.y >= max_a.y - eps && min_b.z <= min_a.z + eps && max_b.z >= max_a.z - eps,
                1 => (min_a.x - max_b.x).abs() < eps && min_b.y <= min_a.y + eps && max_b.y >= max_a.y - eps && min_b.z <= min_a.z + eps && max_b.z >= max_a.z - eps,
                2 => (max_a.y - min_b.y).abs() < eps && min_b.x <= min_a.x + eps && max_b.x >= max_a.x - eps && min_b.z <= min_a.z + eps && max_b.z >= max_a.z - eps,
                3 => (min_a.y - max_b.y).abs() < eps && min_b.x <= min_a.x + eps && max_b.x >= max_a.x - eps && min_b.z <= min_a.z + eps && max_b.z >= max_a.z - eps,
                4 => (max_a.z - min_b.z).abs() < eps && min_b.x <= min_a.x + eps && max_b.x >= max_a.x - eps && min_b.y <= min_a.y + eps && max_b.y >= max_a.y - eps,
                5 => (min_a.z - max_b.z).abs() < eps && min_b.x <= min_a.x + eps && max_b.x >= max_a.x - eps && min_b.y <= min_a.y + eps && max_b.y >= max_a.y - eps,
                _ => false,
            };
            if covered {
                return true;
            }
        }
        false
    }

    fn pack_surfaces_paged(
        candidates: &[(u8, Option<(String, usize)>, Option<(u8, i32, i32)>, usize, Vec3, Vec3, Vec3, Vec3, Vec3, f32, f32, Vec3, bool)],
        obj_tpm: f32,
        floor_near_tpm: f32,
        floor_far_tpm: f32,
        max_face_dim: f32,
    ) -> (Vec<BakeSurface>, u32) {
        let mut sized: Vec<(usize, u32, u32)> = Vec::with_capacity(candidates.len());
        for (i, c) in candidates.iter().enumerate() {
            let tpm = if c.2.is_some() {
                if c.12 { floor_near_tpm } else { floor_far_tpm }
            } else {
                obj_tpm
            };
            let min_sz = if c.2.is_some() { 10.0 } else { 4.0 };
            let iw = (c.9 * tpm).round().clamp(min_sz, max_face_dim) as u32;
            let ih = (c.10 * tpm).round().clamp(min_sz, max_face_dim) as u32;
            sized.push((i, iw, ih));
        }
        sized.sort_unstable_by(|a, b| b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1)));

        let mut layer = 0u32;
        let mut pen_x = 0u32;
        let mut pen_y = 0u32;
        let mut row_h = 0u32;
        let inv = 1.0 / LIGHTMAP_ATLAS_SIZE as f32;
        let mut packed = Vec::with_capacity(candidates.len());

        for (idx, iw, ih) in sized {
            let cell_w = iw + 2;
            let cell_h = ih + 2;
            if pen_x + cell_w > LIGHTMAP_ATLAS_SIZE {
                pen_x = 0;
                pen_y += row_h;
                row_h = 0;
            }
            if pen_y + cell_h > LIGHTMAP_ATLAS_SIZE {
                if layer + 1 >= MAX_LIGHTMAP_LAYERS {
                    continue;
                }
                layer += 1;
                pen_x = 0;
                pen_y = 0;
                row_h = 0;
            }
            let ax = pen_x;
            let ay = pen_y;
            pen_x += cell_w;
            if cell_h > row_h {
                row_h = cell_h;
            }

            let c = &candidates[idx];
            let aabb_min = c.4.min(c.5).min(c.6).min(c.7);
            let aabb_max = c.4.max(c.5).max(c.6).max(c.7);

            let rect = LightmapRect {
                layer,
                ax,
                ay,
                inner_w: iw,
                inner_h: ih,
                uv_min: [(ax as f32 + 1.5) * inv, (ay as f32 + 1.5) * inv],
                uv_max: [(ax as f32 + 0.5 + iw as f32) * inv, (ay as f32 + 0.5 + ih as f32) * inv],
            };
            packed.push(BakeSurface {
                subspace: c.0,
                key_ent: c.1.clone(),
                key_floor: c.2,
                ent_idx: c.3,
                c1: c.4,
                c2: c.5,
                c4: c.7,
                normal: c.8,
                aabb_min,
                aabb_max,
                albedo_lin: c.11,
                is_near_geometry: c.12,
                poly_uv01: None,
                poly_area: c.9 * c.10,
                rect,
            });
        }
        (packed, layer + 1)
    }

    fn build_sub_portals(entities: &[Entity]) -> [Vec<BakePortal>; 10] {
        let mut sub_portals: [Vec<BakePortal>; 10] = std::array::from_fn(|_| Vec::new());
        for src in entities {
            if !src.is_portal {
                continue;
            }
            let Some(ref t_uid) = src.portal_target_uid else {
                continue;
            };
            let Some(dst) = entities.iter().find(|e| e.is_portal && &e.uid == t_uid) else {
                continue;
            };
            let (right, up, normal) = portal_axes(src);
            let (hw, hh, _) = portal_half_extents(src);
            let xform = compute_portal_transform(src, dst);
            let inv_xform = compute_portal_transform(dst, src);
            let sub = (src.subspace as usize).min(9);
            sub_portals[sub].push(BakePortal {
                uid: src.uid.clone(),
                target_uid: dst.uid.clone(),
                dst_subspace: dst.subspace.min(9),
                src_occ_idx: usize::MAX,
                dst_occ_idx: usize::MAX,
                center: src.pos,
                right,
                up,
                normal,
                hw,
                hh,
                bidirectional: src.portal_bidirectional,
                xform,
                inv_xform,
            });
        }
        sub_portals
    }

    fn attach_portal_occ_indices(
        sub_portals: &mut [Vec<BakePortal>; 10],
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
    ) {
        for sub_a in 0..10 {
            for p in &mut sub_portals[sub_a] {
                p.src_occ_idx = sub_ctxs[sub_a]
                    .as_ref()
                    .and_then(|c| c.occ_entities.iter().position(|e| e.uid == p.uid))
                    .unwrap_or(usize::MAX);
                let sub_b = (p.dst_subspace as usize).min(9);
                p.dst_occ_idx = sub_ctxs[sub_b]
                    .as_ref()
                    .and_then(|c| c.occ_entities.iter().position(|e| e.uid == p.target_uid))
                    .unwrap_or(usize::MAX);
            }
        }
    }

    #[inline]
    fn transform_area_light_face(src: &AreaLightFace, xform: Mat4) -> AreaLightFace {
        let mut verts = Vec::with_capacity(src.verts.len());
        let mut aabb_min = Vec3::splat(f32::INFINITY);
        let mut aabb_max = Vec3::splat(f32::NEG_INFINITY);
        for &q in &src.verts {
            let tq = (xform * q.extend(1.0)).truncate();
            verts.push(tq);
            aabb_min = aabb_min.min(tq);
            aabb_max = aabb_max.max(tq);
        }
        let tris = src
            .tris
            .iter()
            .map(|(tri, cum)| {
                (
                    [
                        (xform * tri[0].extend(1.0)).truncate(),
                        (xform * tri[1].extend(1.0)).truncate(),
                        (xform * tri[2].extend(1.0)).truncate(),
                    ],
                    *cum,
                )
            })
            .collect();
        AreaLightFace {
            ent_idx: src.ent_idx,
            center: (xform * src.center.extend(1.0)).truncate(),
            face_normal: xform.transform_vector3(src.face_normal).normalize_or_zero(),
            u_dir: xform.transform_vector3(src.u_dir).normalize_or_zero(),
            v_dir: xform.transform_vector3(src.v_dir).normalize_or_zero(),
            half_u: src.half_u,
            half_v: src.half_v,
            verts,
            tris,
            aabb_min,
            aabb_max,
            color: src.color,
            range_sq: src.range_sq,
        }
    }

    fn build_portal_area_lights(
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
        sub_portals: &[Vec<BakePortal>; 10],
    ) -> [Vec<PortalAreaLight>; 10] {
        let mut out: [Vec<PortalAreaLight>; 10] = std::array::from_fn(|_| Vec::new());

        // 1-й хоп: лампы мира B -> через выход B -> в мир A
        for sub_a in 0..10 {
            for p in &sub_portals[sub_a] {
                let sub_b = (p.dst_subspace as usize).min(9);
                let Some(ctx_b) = sub_ctxs[sub_b].as_ref() else {
                    continue;
                };
                let gate0 = PortalGateStep {
                    center: p.center,
                    right: p.right,
                    up: p.up,
                    normal: p.normal,
                    hw: p.hw,
                    hh: p.hh,
                    bidirectional: p.bidirectional,
                    dst_subspace: p.dst_subspace,
                    src_occ_idx: p.src_occ_idx,
                    dst_occ_idx: p.dst_occ_idx,
                    xform: p.xform,
                };
                for l in &ctx_b.static_lights {
                    let virt_l = Self::transform_area_light_face(l, p.inv_xform);
                    let rel = virt_l.center - p.center;
                    let d_norm = rel.dot(p.normal);
                    if !p.bidirectional && d_norm > 0.15 {
                        continue;
                    }
                    let cu = rel.dot(p.right).clamp(-p.hw, p.hw);
                    let cv = rel.dot(p.up).clamp(-p.hh, p.hh);
                    let closest_p = p.center + p.right * cu + p.up * cv;
                    let cp_l = closest_p.clamp(virt_l.aabb_min, virt_l.aabb_max);
                    if (cp_l - closest_p).length_squared() > virt_l.range_sq {
                        continue;
                    }
                    out[sub_a].push(PortalAreaLight {
                        light: virt_l,
                        gates: [Some(gate0), None],
                        num_gates: 1,
                    });
                }
            }
        }

        // 2-й хоп: проброшенные лампы мира C (уже в B) -> в мир A
        let hop1_snapshot = out.clone();
        for sub_a in 0..10 {
            for p in &sub_portals[sub_a] {
                let sub_b = (p.dst_subspace as usize).min(9);
                let gate0 = PortalGateStep {
                    center: p.center,
                    right: p.right,
                    up: p.up,
                    normal: p.normal,
                    hw: p.hw,
                    hh: p.hh,
                    bidirectional: p.bidirectional,
                    dst_subspace: p.dst_subspace,
                    src_occ_idx: p.src_occ_idx,
                    dst_occ_idx: p.dst_occ_idx,
                    xform: p.xform,
                };
                for h1 in &hop1_snapshot[sub_b] {
                    let Some(g1) = h1.gates[0] else { continue };
                    // Исключаем немедленный обратный цикл A -> B -> A
                    if (g1.center - (p.xform * p.center.extend(1.0)).truncate()).length_squared() < 1e-3 {
                        continue;
                    }
                    let virt_l = Self::transform_area_light_face(&h1.light, p.inv_xform);
                    let rel = virt_l.center - p.center;
                    let d_norm = rel.dot(p.normal);
                    if !p.bidirectional && d_norm > 0.15 {
                        continue;
                    }
                    let cu = rel.dot(p.right).clamp(-p.hw, p.hw);
                    let cv = rel.dot(p.up).clamp(-p.hh, p.hh);
                    let closest_p = p.center + p.right * cu + p.up * cv;
                    let cp_l = closest_p.clamp(virt_l.aabb_min, virt_l.aabb_max);
                    if (cp_l - closest_p).length_squared() > virt_l.range_sq {
                        continue;
                    }
                    out[sub_a].push(PortalAreaLight {
                        light: virt_l,
                        gates: [Some(gate0), Some(g1)],
                        num_gates: 2,
                    });
                }
            }
        }

        out
    }

    #[inline]
    fn intersect_ray_portal_plane(
        ray: &Ray,
        center: Vec3,
        right: Vec3,
        up: Vec3,
        normal: Vec3,
        hw: f32,
        hh: f32,
        bidirectional: bool,
    ) -> Option<(f32, Vec3, Vec3)> {
        let vn = ray.dir.dot(normal);
        if vn.abs() < 1e-6 {
            return None;
        }
        let eff_normal = if vn < 0.0 {
            normal
        } else if bidirectional {
            -normal
        } else {
            return None;
        };
        let d0 = (ray.origin - center).dot(eff_normal);
        if d0 < -0.002 {
            return None;
        }
        let denom = -ray.dir.dot(eff_normal);
        if denom <= 1e-6 {
            return None;
        }
        let t = (d0 / denom).max(0.0);
        let hit = ray.origin + ray.dir * t;
        let rel = hit - center;
        if rel.dot(right).abs() <= hw + 0.01 && rel.dot(up).abs() <= hh + 0.01 {
            Some((t, hit, eff_normal))
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn trace_segment_in_ctx(
        ctx: &SubspaceBakeCtx,
        ro: Vec3,
        to_p: Vec3,
        skip_ent_a: usize,
        skip_ent_b: usize,
        trim_end: f32,
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        visited: &mut [u32],
        stamp_id: &mut u32,
        use_stained_glass: bool,
    ) -> Vec3 {
        let diff = to_p - ro;
        let seg_dist = diff.length();
        if seg_dist <= trim_end + 0.004 {
            return Vec3::ONE;
        }
        let ray = Ray::new(ro, diff / seg_dist);
        let max_t = seg_dist - trim_end;
        let skip_end_inside = skip_ent_b != usize::MAX
            && !ctx.occ_props.get(skip_ent_b).map_or(false, |o| o.is_portal);
        *stamp_id = stamp_id.wrapping_add(1);
        if *stamp_id == 0 {
            visited.fill(0);
            *stamp_id = 1;
        }
        let cur_stamp = *stamp_id;
        let mut cur_vis = Vec3::ONE;

        if ctx.dense_grid.built {
            ctx.dense_grid.traverse_ray(&ray, max_t, |indices| {
                for &b_idx in indices {
                    if b_idx == skip_ent_a || b_idx == skip_ent_b || visited[b_idx] == cur_stamp {
                        continue;
                    }
                    visited[b_idx] = cur_stamp;
                    let occ = ctx.occ_props[b_idx];
                    if occ.is_portal {
                        let portal_ray = Ray::new(ro - ray.dir * 0.004, ray.dir);
                        if let Some((t_en, t_ex)) = ray_occ_t(&portal_ray, &occ, &ctx.poly_occs, 0.003) {
                            if t_en < max_t && t_ex > 0.0005 {
                                cur_vis = Vec3::ZERO;
                                return false;
                            }
                        }
                        continue;
                    }
                    let mut bcol = occ.color;
                    let mut op = occ.opacity;
                    if op < 0.005 && !occ.has_trans_tex {
                        continue;
                    }
                    if skip_end_inside
                        && point_inside_occ(to_p, &occ, &ctx.poly_occs, -0.005)
                    {
                        continue;
                    }
                    if let Some((t_en, t_ex, hit_n)) =
                        ray_occ_t_normal(&ray, &occ, &ctx.poly_occs, 0.003)
                    {
                        if t_en < max_t {
                            let path_len = (t_ex.min(max_t) - t_en.max(0.0)).max(0.0);
                            if (use_stained_glass && occ.has_trans_tex) || occ.is_mixed_trans {
                                let hit_t = if t_en > 0.0001 { t_en } else { t_ex };
                                let hit_pt = ray.origin + ray.dir * hit_t;
                                let (tc, ta) =
                                    sample_occluder_face_rgba(&ctx.occ_entities[b_idx], hit_pt, hit_n, textures);
                                bcol = tc;
                                op = ta;
                            } else if !use_stained_glass && op < 0.98 {
                                bcol = Vec3::splat(0.85);
                            }
                            cur_vis = apply_glass_filter_physical(cur_vis, op, bcol, path_len);
                            if cur_vis.length_squared() < 0.00001 {
                                cur_vis = Vec3::ZERO;
                                return false;
                            }
                        }
                    }
                }
                true
            });
        } else {
            ctx.static_grid.traverse_ray_chunks_in_subspace(ctx.subspace, &ray, max_t, |indices, _te| {
                for &b_idx in indices {
                    if b_idx == skip_ent_a || b_idx == skip_ent_b || visited[b_idx] == cur_stamp {
                        continue;
                    }
                    visited[b_idx] = cur_stamp;
                    let occ = ctx.occ_props[b_idx];
                    if occ.is_portal {
                        let portal_ray = Ray::new(ro - ray.dir * 0.004, ray.dir);
                        if let Some((t_en, t_ex)) = ray_occ_t(&portal_ray, &occ, &ctx.poly_occs, 0.003) {
                            if t_en < max_t && t_ex > 0.0005 {
                                cur_vis = Vec3::ZERO;
                                return Some(0.0);
                            }
                        }
                        continue;
                    }
                    let mut bcol = occ.color;
                    let mut op = occ.opacity;
                    if op < 0.005 && !occ.has_trans_tex {
                        continue;
                    }
                    if skip_end_inside
                        && point_inside_occ(to_p, &occ, &ctx.poly_occs, -0.005)
                    {
                        continue;
                    }
                    if let Some((t_en, t_ex, hit_n)) =
                        ray_occ_t_normal(&ray, &occ, &ctx.poly_occs, 0.003)
                    {
                        if t_en < max_t {
                            let path_len = (t_ex.min(max_t) - t_en.max(0.0)).max(0.0);
                            if (use_stained_glass && occ.has_trans_tex) || occ.is_mixed_trans {
                                let hit_t = if t_en > 0.0001 { t_en } else { t_ex };
                                let hit_pt = ray.origin + ray.dir * hit_t;
                                let (tc, ta) =
                                    sample_occluder_face_rgba(&ctx.occ_entities[b_idx], hit_pt, hit_n, textures);
                                bcol = tc;
                                op = ta;
                            } else if !use_stained_glass && op < 0.98 {
                                bcol = Vec3::splat(0.85);
                            }
                            cur_vis = apply_glass_filter_physical(cur_vis, op, bcol, path_len);
                            if cur_vis.length_squared() < 0.00001 {
                                cur_vis = Vec3::ZERO;
                                return Some(0.0);
                            }
                        }
                    }
                }
                None
            });
        }
        cur_vis
    }

    #[allow(clippy::too_many_arguments)]
    fn trace_sky_ray_with_portals(
        start_ro: Vec3,
        start_dir: Vec3,
        start_sub: u8,
        start_ent_idx: usize,
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
        sub_portals: &[Vec<BakePortal>; 10],
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        visited: &mut [u32],
        stamp_id: &mut u32,
        use_stained_glass: bool,
    ) -> Vec3 {
        let mut cur_ray = Ray::new(start_ro, start_dir);
        let mut cur_sub = start_sub.min(9);
        let mut cur_skip_ent = start_ent_idx;
        let mut skip_enter_occ = usize::MAX;
        let mut skip_portal_uid: Option<String> = None;
        let mut s_col = Vec3::ONE;
        let mut rem_dist = 80.0f32;

        for hop in 0..4 {
            let Some(ctx) = sub_ctxs[cur_sub as usize].as_ref() else {
                break;
            };

            // Находим ближайший портал, в который попадает луч
            let mut best_portal: Option<(f32, Vec3, &BakePortal, Vec3)> = None;
            for p in &sub_portals[cur_sub as usize] {
                if skip_portal_uid.as_deref() == Some(p.uid.as_str()) {
                    continue;
                }
                if let Some((t_p, hit_p, eff_n)) = Self::intersect_ray_portal_plane(
                    &cur_ray,
                    p.center,
                    p.right,
                    p.up,
                    p.normal,
                    p.hw,
                    p.hh,
                    p.bidirectional,
                ) {
                    if t_p > 0.0005 && t_p < rem_dist {
                        if best_portal.as_ref().map_or(true, |b| t_p < b.0) {
                            best_portal = Some((t_p, hit_p, p, eff_n));
                        }
                    }
                }
            }

            // После перехода через портал проверяем глобальный пол y = 0 (если луч направлен вниз и не в дыре)
            let mut ground_limit = rem_dist;
            let mut hit_ground = false;
            if hop > 0 && cur_ray.origin.y > 0.0 && cur_ray.dir.y < -1e-4 {
                let t_g = -cur_ray.origin.y / cur_ray.dir.y;
                if t_g > 0.0 && t_g < ground_limit {
                    let gx = cur_ray.origin.x + cur_ray.dir.x * t_g;
                    let gz = cur_ray.origin.z + cur_ray.dir.z * t_g;
                    let in_hole = ctx.hole_aabbs.iter().any(|(mn, mx, poly_opt)| {
                        if gx < mn.x || gx > mx.x || gz < mn.z || gz > mx.z {
                            return false;
                        }
                        match poly_opt {
                            Some(poly) => point_in_convex_polygon_2d(Vec2::new(gx, gz), poly, 0.0),
                            None => true,
                        }
                    });
                    if !in_hole {
                        ground_limit = t_g;
                        hit_ground = true;
                    }
                }
            }

            let trace_limit = if let Some((t_p, ..)) = best_portal {
                t_p.min(ground_limit)
            } else {
                ground_limit
            };
            let will_cross_portal = best_portal.as_ref().map_or(false, |(t_p, ..)| *t_p <= ground_limit);
            let skip_exit_occ = if will_cross_portal {
                best_portal.as_ref().map_or(usize::MAX, |(_, _, p, _)| p.src_occ_idx)
            } else {
                usize::MAX
            };
            let occ_limit = if will_cross_portal {
                (trace_limit - 0.002).max(0.0)
            } else {
                trace_limit
            };

            *stamp_id = stamp_id.wrapping_add(1);
            if *stamp_id == 0 {
                visited.fill(0);
                *stamp_id = 1;
            }
            let cur_stamp = *stamp_id;

            if occ_limit > 0.001 {
                if ctx.dense_grid.built {
                    ctx.dense_grid.traverse_ray(&cur_ray, occ_limit, |indices| {
                        for &b_idx in indices {
                            if b_idx == cur_skip_ent
                                || b_idx == skip_enter_occ
                                || b_idx == skip_exit_occ
                                || visited[b_idx] == cur_stamp
                            {
                                continue;
                            }
                            visited[b_idx] = cur_stamp;
                            let occ = ctx.occ_props[b_idx];
                            let mut bcol = occ.color;
                            let mut op = occ.opacity;
                            if occ.is_mixed_trans || (op < 0.005 && !occ.has_trans_tex) {
                                continue;
                            }
                            if let Some((t_en, t_ex, hit_n)) =
                                ray_occ_t_normal(&cur_ray, &occ, &ctx.poly_occs, 0.003)
                            {
                                if t_en < occ_limit {
                                    let path_len = (t_ex.min(occ_limit) - t_en.max(0.0)).max(0.0);
                                    if use_stained_glass && occ.has_trans_tex {
                                        let hit_t = if t_en > 0.0001 { t_en } else { t_ex };
                                        let hit_pt = cur_ray.origin + cur_ray.dir * hit_t;
                                        let (tc, ta) = sample_occluder_face_rgba(
                                            &ctx.occ_entities[b_idx],
                                            hit_pt,
                                            hit_n,
                                            textures,
                                        );
                                        bcol = tc;
                                        op = ta;
                                    } else if !use_stained_glass && op < 0.98 {
                                        bcol = Vec3::splat(0.85);
                                    }
                                    if op >= 0.98 {
                                        s_col = Vec3::ZERO;
                                        return false;
                                    } else {
                                        s_col = apply_glass_filter_physical(s_col, op, bcol, path_len);
                                        if s_col.length_squared() < 0.00005 {
                                            s_col = Vec3::ZERO;
                                            return false;
                                        }
                                    }
                                }
                            }
                        }
                        true
                    });
                } else {
                    ctx.static_grid.traverse_ray_chunks_in_subspace(ctx.subspace, &cur_ray, occ_limit, |indices, _te| {
                        for &b_idx in indices {
                            if b_idx == cur_skip_ent
                                || b_idx == skip_enter_occ
                                || b_idx == skip_exit_occ
                                || visited[b_idx] == cur_stamp
                            {
                                continue;
                            }
                            visited[b_idx] = cur_stamp;
                            let occ = ctx.occ_props[b_idx];
                            let mut bcol = occ.color;
                            let mut op = occ.opacity;
                            if occ.is_mixed_trans || (op < 0.005 && !occ.has_trans_tex) {
                                continue;
                            }
                            if let Some((t_en, t_ex, hit_n)) =
                                ray_occ_t_normal(&cur_ray, &occ, &ctx.poly_occs, 0.003)
                            {
                                if t_en < occ_limit {
                                    let path_len = (t_ex.min(occ_limit) - t_en.max(0.0)).max(0.0);
                                    if use_stained_glass && occ.has_trans_tex {
                                        let hit_t = if t_en > 0.0001 { t_en } else { t_ex };
                                        let hit_pt = cur_ray.origin + cur_ray.dir * hit_t;
                                        let (tc, ta) = sample_occluder_face_rgba(
                                            &ctx.occ_entities[b_idx],
                                            hit_pt,
                                            hit_n,
                                            textures,
                                        );
                                        bcol = tc;
                                        op = ta;
                                    } else if !use_stained_glass && op < 0.98 {
                                        bcol = Vec3::splat(0.85);
                                    }
                                    if op >= 0.98 {
                                        s_col = Vec3::ZERO;
                                        return Some(0.0);
                                    } else {
                                        s_col = apply_glass_filter_physical(s_col, op, bcol, path_len);
                                        if s_col.length_squared() < 0.00005 {
                                            s_col = Vec3::ZERO;
                                            return Some(0.0);
                                        }
                                    }
                                }
                            }
                        }
                        None
                    });
                }
            }

            if s_col.length_squared() < 0.00005 {
                return Vec3::ZERO;
            }

            if will_cross_portal {
                if let Some((t_p, hit_p, p, _eff_n)) = best_portal {
                    let new_dir = p.xform.transform_vector3(cur_ray.dir).normalize_or_zero();
                    let new_ro = (p.xform * hit_p.extend(1.0)).truncate() + new_dir * 0.002;
                    cur_ray = Ray::new(new_ro, new_dir);
                    cur_sub = p.dst_subspace;
                    cur_skip_ent = usize::MAX;
                    skip_enter_occ = p.dst_occ_idx;
                    skip_portal_uid = Some(p.target_uid.clone());
                    rem_dist = (rem_dist - t_p).max(1.0);
                    continue;
                }
            }

            if hit_ground {
                return Vec3::ZERO;
            }
            break;
        }
        s_col
    }

    #[allow(clippy::too_many_arguments)]
    fn sample_portal_area_light_visibility(
        ro: Vec3,
        p_ff: Vec3,
        surf_normal: Vec3,
        surf_sub: u8,
        surf_ent_idx: usize,
        texel_ij: (u32, u32),
        p_light: &PortalAreaLight,
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        visited: &mut [u32],
        stamp_id: &mut u32,
        n_area_rays: usize,
        use_bayer: bool,
        use_stained_glass: bool,
    ) -> Vec3 {
        let light = &p_light.light;
        let face_span = (light.half_u * 2.0).max(light.half_v * 2.0);
        let total_rays = if n_area_rays <= 1 {
            1
        } else if face_span > 1.5 {
            n_area_rays.max(16)
        } else {
            n_area_rays.max(12)
        };
        let (phase_u, phase_v) = if total_rays > 1 && use_bayer {
            let _ = texel_ij;
            Self::world_ign_phase(ro, surf_normal, light.ent_idx as u32)
        } else {
            (0.5, 0.5)
        };

        let mut vis_sum = Vec3::ZERO;
        let mut valid_cnt = 0.0f32;

        for k in 0..total_rays {
            let (ru, rv) = if total_rays == 1 {
                (0.5, 0.5)
            } else {
                Self::r2_sample(k, phase_u, phase_v)
            };
            let target_p = if total_rays == 1 {
                light.center
            } else {
                sample_area_light_point(light, ru, rv)
            };
            if (target_p - p_ff).dot(surf_normal) <= 0.0002 {
                continue;
            }
            valid_cnt += 1.0;

            let mut cur_ro = ro;
            let mut cur_target = target_p;
            let mut cur_sub = surf_sub.min(9);
            let mut cur_skip_a = surf_ent_idx;
            let mut cur_vis = Vec3::ONE;
            let mut blocked = false;

            for g_i in 0..p_light.num_gates {
                let Some(gate) = p_light.gates[g_i] else {
                    blocked = true;
                    break;
                };
                let to_t = cur_target - cur_ro;
                let seg_d = to_t.length();
                if seg_d < 1e-4 {
                    blocked = true;
                    break;
                }
                let ray = Ray::new(cur_ro, to_t / seg_d);
                let Some((t_p, hit_p, _)) = Self::intersect_ray_portal_plane(
                    &ray,
                    gate.center,
                    gate.right,
                    gate.up,
                    gate.normal,
                    gate.hw,
                    gate.hh,
                    gate.bidirectional,
                ) else {
                    blocked = true;
                    break;
                };
                if t_p >= seg_d - 0.001 {
                    blocked = true;
                    break;
                }
                if let Some(ctx) = sub_ctxs[cur_sub as usize].as_ref() {
                    let v = Self::trace_segment_in_ctx(
                        ctx,
                        cur_ro,
                        hit_p,
                        cur_skip_a,
                        gate.src_occ_idx,
                        0.002,
                        textures,
                        visited,
                        stamp_id,
                        use_stained_glass,
                    );
                    cur_vis *= v;
                    if cur_vis.length_squared() < 1e-5 {
                        blocked = true;
                        break;
                    }
                }
                let seg_dir_next = gate.xform.transform_vector3(ray.dir).normalize_or_zero();
                cur_ro = (gate.xform * hit_p.extend(1.0)).truncate() + seg_dir_next * 0.002;
                cur_target = (gate.xform * cur_target.extend(1.0)).truncate();
                cur_sub = gate.dst_subspace;
                cur_skip_a = gate.dst_occ_idx;
            }

            if blocked {
                continue;
            }
            if let Some(ctx) = sub_ctxs[cur_sub as usize].as_ref() {
                let v = Self::trace_segment_in_ctx(
                    ctx,
                    cur_ro,
                    cur_target,
                    cur_skip_a,
                    light.ent_idx,
                    0.0,
                    textures,
                    visited,
                    stamp_id,
                    use_stained_glass,
                );
                cur_vis *= v;
            }
            vis_sum += cur_vis;
        }

        if valid_cnt > 0.0 {
            vis_sum / valid_cnt
        } else {
            Vec3::ZERO
        }
    }

    fn collect_occluders_and_lights(
        entities: &[Entity],
        textures: &HashMap<String, Arc<BakedTextureSample>>,
    ) -> (
        Vec<Entity>,
        SpatialGrid,
        Vec<OccProp>,
        Vec<PolyOccData>,
        Vec<AreaLightFace>,
        HashSet<String>,
    ) {
        let door_gids = Self::build_door_group_set(entities);

        let mut occ_entities: Vec<Entity> = Vec::with_capacity(entities.len());
        for ent in entities {
            if ent.is_hole || ent.is_animating {
                continue;
            }
            if ent.is_portal && ent.portal_target_uid.is_none() {
                continue;
            }
            occ_entities.push(ent.clone());
        }
        let mut static_grid = SpatialGrid::new();
        static_grid.build(&occ_entities);

        let mut poly_occs: Vec<PolyOccData> = Vec::new();
        let mut occ_props: Vec<OccProp> = Vec::with_capacity(occ_entities.len());
        for e in &occ_entities {
            let (mn, mx) = e.get_aabb();
            let rot = e.rot_quat();
            let is_id_rot = e.is_identity_rot();
            if e.is_portal {
                let (pr, pu, pn) = portal_axes(e);
                let inv_q = rot.inverse();
                let (half_s, mn_exp, mx_exp) = if is_id_rot {
                    let hs = (e.scale * 0.5).max(Vec3::splat(0.006)) + pr.abs() * 0.025 + pu.abs() * 0.025;
                    (hs, e.pos - hs, e.pos + hs)
                } else {
                    let lr = (inv_q * pr).abs();
                    let lu = (inv_q * pu).abs();
                    let ln = (inv_q * pn).abs();
                    let hs = (e.scale * 0.5) + lr * 0.025 + lu * 0.025 + ln * 0.004;
                    let w_pad = pr.abs() * 0.025 + pu.abs() * 0.025 + pn.abs() * 0.004;
                    (hs, mn - w_pad, mx + w_pad)
                };
                occ_props.push(OccProp {
                    min: mn_exp,
                    max: mx_exp,
                    pos: e.pos,
                    half: half_s,
                    rot,
                    inv_rot: inv_q,
                    is_id_rot,
                    poly_idx: usize::MAX,
                    color: Vec3::ZERO,
                    opacity: 1.0,
                    has_trans_tex: false,
                    is_mixed_trans: false,
                    is_portal: true,
                    is_door: false,
                });
                continue;
            }
            let is_door_member = Self::is_door_entity(e, &door_gids);
            let mut sum_cw = Vec3::ZERO;
            let mut sum_a = 0.0f32;
            let mut sum_emit = 0.0f32;
            let mut max_emit = 0.0f32;
            let mut min_fa = 1.0f32;
            let mut max_fa = 0.0f32;
            let mut has_tex = false;
            let mut all_emissive = true;
            let f_cnt = e.face_count();
            for i in 0..f_cnt {
                let c = e.get_face_color(i);
                let a = c[3].clamp(0.0, 1.0);
                sum_cw += Vec3::new(c[0], c[1], c[2]) * a;
                sum_a += a;
                sum_emit += c[4];
                max_emit = max_emit.max(c[4]);
                min_fa = min_fa.min(a);
                max_fa = max_fa.max(a);
                if c[4] <= 0.05 {
                    all_emissive = false;
                }
                if e.get_face_texture(i)
                    .as_deref()
                    .map_or(false, |tp| !crate::render::is_audio_extension(tp))
                {
                    has_tex = true;
                }
            }
            let denom = (f_cnt as f32).max(1.0);
            let avg_a = sum_a / denom;
            let avg_emit = sum_emit / denom;
            let avg_c_srgb = if sum_a > 0.001 { sum_cw / sum_a } else { Vec3::ONE };
            let avg_c = Vec3::new(
                avg_c_srgb.x.max(0.0).powf(2.2),
                avg_c_srgb.y.max(0.0).powf(2.2),
                avg_c_srgb.z.max(0.0).powf(2.2),
            );
            let is_emissive_lamp = avg_emit > 0.25 || all_emissive || (is_door_member && max_emit > 0.25);
            let is_mixed_trans = !is_emissive_lamp && e.density >= 0.99 && min_fa < 0.98 && max_fa >= 0.98;
            let opacity = if is_emissive_lamp { 0.0 } else { avg_a * e.density };
            let mut any_alpha_tex = false;
            for i in 0..f_cnt {
                if let Some(p) = e.get_face_texture(i) {
                    if textures
                        .get(p)
                        .or_else(|| textures.get(&p.replace('\\', "/")))
                        .map_or(false, |s| s.has_alpha)
                    {
                        any_alpha_tex = true;
                        break;
                    }
                }
            }
            let has_trans_tex =
                is_mixed_trans || (!is_emissive_lamp && has_tex && (opacity < 0.98 || any_alpha_tex));
            let poly_idx = if e.is_poly() {
                let idx = poly_occs.len();
                poly_occs.push(PolyOccData {
                    local_planes: e.get_poly_local_planes(),
                });
                idx
            } else {
                usize::MAX
            };
            occ_props.push(OccProp {
                min: mn,
                max: mx,
                pos: e.pos,
                half: e.scale * 0.5,
                rot,
                inv_rot: rot.inverse(),
                is_id_rot,
                poly_idx,
                color: avg_c,
                opacity,
                has_trans_tex,
                is_mixed_trans,
                is_portal: false,
                is_door: is_door_member,
            });
        }

        // Площадные источники света строго по поверхности светящихся граней (как OBB, так и многогранников)
        let face_defs = [
            (0usize, Vec3::X, 2usize, 1usize),
            (1usize, Vec3::NEG_X, 2usize, 1usize),
            (2usize, Vec3::Y, 0usize, 2usize),
            (3usize, Vec3::NEG_Y, 0usize, 2usize),
            (4usize, Vec3::Z, 0usize, 1usize),
            (5usize, Vec3::NEG_Z, 0usize, 1usize),
        ];

        let mut static_lights: Vec<AreaLightFace> = Vec::new();
        for (e_idx, ent) in occ_entities.iter().enumerate() {
            if ent.is_portal || Self::is_door_entity(ent, &door_gids) {
                continue;
            }
            let is_id = ent.is_identity_rot();
            let q = ent.rot_quat();

            if let Some(ref poly) = ent.poly {
                let verts_v3: Vec<Vec3> = poly.verts.iter().map(|&v| Vec3::from_array(v)).collect();
                let xp = |lp: Vec3| if is_id { ent.pos + lp } else { ent.pos + q * lp };
                let xn = |ln: Vec3| if is_id { ln } else { (q * ln).normalize_or_zero() };
                for f in &poly.faces {
                    if f.indices.len() < 3 || f.color[4] <= 0.05 {
                        continue;
                    }
                    let emission = f.color[4];
                    let ln = Vec3::from_array(f.normal).normalize_or_zero();
                    let (lo, lu, lv) = default_face_uv_axes(&verts_v3, &f.indices, ln);
                    let w_verts: Vec<Vec3> = f
                        .indices
                        .iter()
                        .filter_map(|&vi| verts_v3.get(vi as usize).map(|&lp| xp(lp)))
                        .collect();
                    if w_verts.len() < 3 {
                        continue;
                    }
                    let mut aabb_min = Vec3::splat(f32::INFINITY);
                    let mut aabb_max = Vec3::splat(f32::NEG_INFINITY);
                    let mut sum_w = Vec3::ZERO;
                    for &wv in &w_verts {
                        aabb_min = aabb_min.min(wv);
                        aabb_max = aabb_max.max(wv);
                        sum_w += wv;
                    }
                    let center = sum_w / w_verts.len() as f32;
                    let tris = build_area_tris(&w_verts);
                    let mut area = 0.0f32;
                    for i in 1..(w_verts.len() - 1) {
                        area += 0.5 * (w_verts[i] - w_verts[0]).cross(w_verts[i + 1] - w_verts[0]).length();
                    }
                    let area = area.max(0.001);
                    let eff_scale = area.sqrt().clamp(0.30, 2.5);
                    let gain = (28.0 / eff_scale).clamp(10.0, 82.0) * emission;
                    let lin_rgb = Vec3::new(
                        f.color[0].max(0.0).powf(2.2),
                        f.color[1].max(0.0).powf(2.2),
                        f.color[2].max(0.0).powf(2.2),
                    );
                    let color = lin_rgb * gain;
                    let single_face_power = (area * gain).sqrt().clamp(0.8, 8.0);
                    let range = (5.5 + single_face_power * 4.2).clamp(6.5, 26.0);
                    let u_len = lu.length().max(0.01);
                    let v_len = lv.length().max(0.01);
                    let _ = lo;

                    static_lights.push(AreaLightFace {
                        ent_idx: e_idx,
                        center,
                        face_normal: xn(ln),
                        u_dir: xn(lu / u_len),
                        v_dir: xn(lv / v_len),
                        half_u: u_len * 0.5,
                        half_v: v_len * 0.5,
                        verts: w_verts,
                        tris,
                        aabb_min,
                        aabb_max,
                        color,
                        range_sq: range * range,
                    });
                }
                continue;
            }

            let half = ent.scale * 0.5;
            for &(f_idx, local_n, u_ax, v_ax) in &face_defs {
                let col_arr = ent.faces_colors[f_idx];
                let emission = col_arr[4];
                if emission <= 0.05 {
                    continue;
                }
                let u_len = ent.scale[u_ax].max(0.01);
                let v_len = ent.scale[v_ax].max(0.01);
                let half_u = u_len * 0.5;
                let half_v = v_len * 0.5;
                let mut lu_dir = Vec3::ZERO;
                lu_dir[u_ax] = 1.0;
                let mut lv_dir = Vec3::ZERO;
                lv_dir[v_ax] = 1.0;

                let (center, n, u_dir, v_dir) = if is_id {
                    (ent.pos + local_n * half, local_n, lu_dir, lv_dir)
                } else {
                    (
                        ent.pos + q * (local_n * half),
                        (q * local_n).normalize_or_zero(),
                        (q * lu_dir).normalize_or_zero(),
                        (q * lv_dir).normalize_or_zero(),
                    )
                };
                let u_vec = u_dir * half_u;
                let v_vec = v_dir * half_v;
                let quad = vec![
                    center - u_vec - v_vec,
                    center + u_vec - v_vec,
                    center + u_vec + v_vec,
                    center - u_vec + v_vec,
                ];
                let aabb_min = quad[0].min(quad[1]).min(quad[2]).min(quad[3]);
                let aabb_max = quad[0].max(quad[1]).max(quad[2]).max(quad[3]);
                let tris = build_area_tris(&quad);

                let area = (u_len * v_len).max(0.001);
                let eff_scale = area.sqrt().clamp(0.30, 2.5);
                let gain = (28.0 / eff_scale).clamp(10.0, 82.0) * emission;
                let lin_rgb = Vec3::new(
                    col_arr[0].max(0.0).powf(2.2),
                    col_arr[1].max(0.0).powf(2.2),
                    col_arr[2].max(0.0).powf(2.2),
                );
                let color = lin_rgb * gain;
                let single_face_power = (area * gain).sqrt().clamp(0.8, 8.0);
                let range = (5.5 + single_face_power * 4.2).clamp(6.5, 26.0);

                static_lights.push(AreaLightFace {
                    ent_idx: e_idx,
                    center,
                    face_normal: n,
                    u_dir,
                    v_dir,
                    half_u,
                    half_v,
                    verts: quad,
                    tris,
                    aabb_min,
                    aabb_max,
                    color,
                    range_sq: range * range,
                });
            }
        }

        (occ_entities, static_grid, occ_props, poly_occs, static_lights, door_gids)
    }

    /// Точный аналитический форм-фактор (облучённость / телесный угол в единицах пи)
    /// от произвольного светящегося выпуклого многоугольника с отсечением по плоскости (Sutherland-Hodgman).
    #[inline]
    fn quad_form_factor(p: Vec3, n: Vec3, verts: &[Vec3]) -> f32 {
        let vc = verts.len();
        if vc < 3 {
            return 0.0;
        }
        let mut d = [0.0f32; 32];
        let mut any_front = false;
        let lim = vc.min(32);
        for k in 0..lim {
            d[k] = (verts[k] - p).dot(n);
            if d[k] > 1e-5 {
                any_front = true;
            }
        }
        if !any_front {
            return 0.0;
        }

        let mut poly = [Vec3::ZERO; 36];
        let mut len = 0usize;
        for k in 0..lim {
            let kn = (k + 1) % lim;
            let da = d[k];
            let db = d[kn];
            let va = verts[k];
            let vb = verts[kn];
            if da >= 0.0 && len < 36 {
                poly[len] = va;
                len += 1;
            }
            if ((da >= 0.0) != (db >= 0.0)) && len < 36 {
                let denom = da - db;
                if denom.abs() > 1e-7 {
                    let t = (da / denom).clamp(0.0, 1.0);
                    poly[len] = va + (vb - va) * t;
                    len += 1;
                }
            }
        }

        if len < 3 {
            return 0.0;
        }

        let mut sum = 0.0f32;
        for i in 0..len {
            let a = poly[i] - p;
            let b = poly[(i + 1) % len] - p;
            let la = a.length().max(1e-4);
            let lb = b.length().max(1e-4);
            let cross = a.cross(b);
            let clen = cross.length();
            if clen > 1e-7 {
                let cos_theta = (a.dot(b) / (la * lb)).clamp(-1.0, 1.0);
                sum += (cross / clen).dot(n) * cos_theta.acos();
            }
        }

        (sum.abs() / std::f32::consts::TAU).clamp(0.0, 1.0)
    }

    #[inline]
    fn world_ign_phase(world_p: Vec3, normal: Vec3, salt: u32) -> (f32, f32) {
        let up_ref = if normal.y.abs() < 0.9 { Vec3::Y } else { Vec3::NEG_Z };
        let u_ax = up_ref.cross(normal).normalize_or_zero();
        let v_ax = normal.cross(u_ax).normalize_or_zero();
        let pu = (world_p.dot(u_ax) * 32.0).round() + (salt as f32) * 17.0;
        let pv = (world_p.dot(v_ax) * 32.0).round() + (salt as f32) * 31.0;
        let ign = |x: f32, y: f32| -> f32 {
            (52.9829189f32 * (0.06711056f32 * x + 0.00583715f32 * y).fract()).fract()
        };
        (ign(pu, pv), ign(pu + 13.0, pv + 29.0))
    }

    #[inline]
    fn r2_sample(k: usize, phase_u: f32, phase_v: f32) -> (f32, f32) {
        const A1: f32 = 0.7548776662466927;
        const A2: f32 = 0.5698402909980532;
        let kf = k as f32 + 0.5;
        ((phase_u + kf * A1).fract(), (phase_v + kf * A2).fract())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn sample_area_light_visibility(
        ro: Vec3,
        p_ff: Vec3,
        surf_normal: Vec3,
        surf_sub: u8,
        surf_ent_idx: usize,
        texel_ij: (u32, u32),
        closest_dist: f32,
        pot_contrib: f32,
        light: &AreaLightFace,
        surf_occ_opt: Option<&[usize]>,
        occ_entities: &[Entity],
        static_grid: &SpatialGrid,
        occ_props: &[OccProp],
        poly_occs: &[PolyOccData],
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        visited: &mut [u32],
        stamp_id: &mut u32,
        texel_occ: &mut Vec<usize>,
        n_area_rays: usize,
        use_bayer: bool,
        use_stained_glass: bool,
    ) -> Vec3 {
        if closest_dist < 0.006 {
            return Vec3::ONE;
        }

        if let Some(surf_occ) = surf_occ_opt {
            let seg_min = ro.min(light.aabb_min) - Vec3::splat(0.01);
            let seg_max = ro.max(light.aabb_max) + Vec3::splat(0.01);
            texel_occ.clear();
            for &b_idx in surf_occ {
                if b_idx == surf_ent_idx || b_idx == light.ent_idx {
                    continue;
                }
                let occ = occ_props[b_idx];
                if occ.opacity < 0.005 && !occ.has_trans_tex {
                    continue;
                }
                if occ.max.x < seg_min.x || occ.min.x > seg_max.x
                    || occ.max.y < seg_min.y || occ.min.y > seg_max.y
                    || occ.max.z < seg_min.z || occ.min.z > seg_max.z
                {
                    continue;
                }
                texel_occ.push(b_idx);
            }
            if texel_occ.is_empty() {
                return Vec3::ONE;
            }
        }

        let face_span = (light.half_u * 2.0).max(light.half_v * 2.0);
        let angular = face_span / closest_dist.max(0.15);
        let total_rays = if n_area_rays <= 1 {
            1
        } else if face_span > 1.5 {
            n_area_rays.max(16)
        } else if pot_contrib < 0.004 {
            n_area_rays.min(6)
        } else if face_span < 0.08 || angular < 0.04 {
            n_area_rays.min(8)
        } else if angular < 0.12 {
            n_area_rays.min(12)
        } else {
            n_area_rays
        };

        let (phase_u, phase_v) = if total_rays > 1 && use_bayer {
            let _ = texel_ij;
            Self::world_ign_phase(ro, surf_normal, light.ent_idx as u32)
        } else {
            (0.5, 0.5)
        };

        let mut vis_sum = Vec3::ZERO;
        let mut valid_cnt = 0.0f32;

        for k in 0..total_rays {
            let (ru, rv) = if total_rays == 1 {
                (0.5, 0.5)
            } else {
                Self::r2_sample(k, phase_u, phase_v)
            };
            let target_p = if total_rays == 1 {
                light.center
            } else {
                sample_area_light_point(light, ru, rv)
            };
            if (target_p - p_ff).dot(surf_normal) <= 0.0002 {
                continue;
            }
            valid_cnt += 1.0;

            let to_t = target_p - ro;
            let seg_dist = to_t.length();
            if seg_dist <= 0.008 {
                vis_sum += Vec3::ONE;
                continue;
            }

            let ray = Ray::new(ro, to_t / seg_dist);
            let mut cur_vis = Vec3::ONE;

            if surf_occ_opt.is_some() {
                for &b_idx in texel_occ.iter() {
                    let occ = occ_props[b_idx];
                    if occ.is_portal {
                        let portal_ray = Ray::new(ro - ray.dir * 0.004, ray.dir);
                        if let Some((t_en, t_ex)) = ray_occ_t(&portal_ray, &occ, poly_occs, 0.003) {
                            if t_en < seg_dist - 0.005 && t_ex > 0.0005 {
                                cur_vis = Vec3::ZERO;
                                break;
                            }
                        }
                        continue;
                    }
                    let mut bcol = occ.color;
                    let mut op = occ.opacity;
                    if point_inside_occ(target_p, &occ, poly_occs, -0.005) {
                        continue;
                    }
                            if let Some((t_en, t_ex, hit_n)) =
                                ray_occ_t_normal(&ray, &occ, poly_occs, 0.003)
                            {
                                if t_en < seg_dist - 0.01 {
                                    let path_len = (t_ex.min(seg_dist - 0.008) - t_en.max(0.0)).max(0.0);
                                    if (use_stained_glass && occ.has_trans_tex) || occ.is_mixed_trans {
                                        let hit_t = if t_en > 0.0001 { t_en } else { t_ex };
                                        let hit_pt = ray.origin + ray.dir * hit_t;
                                        let (tc, ta) = sample_occluder_face_rgba(&occ_entities[b_idx], hit_pt, hit_n, textures);
                                        bcol = tc;
                                        op = ta;
                                    } else if !use_stained_glass && op < 0.98 {
                                bcol = Vec3::splat(0.85);
                            }
                            cur_vis = apply_glass_filter_physical(cur_vis, op, bcol, path_len);
                            if cur_vis.length_squared() < 0.00001 {
                                cur_vis = Vec3::ZERO;
                                break;
                            }
                        }
                    }
                }
            } else {
                *stamp_id = stamp_id.wrapping_add(1);
                if *stamp_id == 0 {
                    visited.fill(0);
                    *stamp_id = 1;
                }
                let cur_stamp = *stamp_id;
                static_grid.traverse_ray_chunks_in_subspace(surf_sub, &ray, seg_dist, |indices, _te| {
                    for &b_idx in indices {
                        if b_idx == surf_ent_idx || b_idx == light.ent_idx || visited[b_idx] == cur_stamp {
                            continue;
                        }
                        visited[b_idx] = cur_stamp;
                        let occ = occ_props[b_idx];
                        if occ.is_portal {
                            let portal_ray = Ray::new(ro - ray.dir * 0.004, ray.dir);
                            if let Some((t_en, t_ex)) = ray_occ_t(&portal_ray, &occ, poly_occs, 0.003) {
                                if t_en < seg_dist - 0.005 && t_ex > 0.0005 {
                                    cur_vis = Vec3::ZERO;
                                    return Some(0.0);
                                }
                            }
                            continue;
                        }
                        let mut bcol = occ.color;
                        let mut op = occ.opacity;
                        if op < 0.005 && !occ.has_trans_tex {
                            continue;
                        }
                        if point_inside_occ(target_p, &occ, poly_occs, -0.005) {
                            continue;
                        }
                        if let Some((t_en, t_ex, hit_n)) =
                            ray_occ_t_normal(&ray, &occ, poly_occs, 0.003)
                        {
                            if t_en < seg_dist - 0.01 {
                                let path_len = (t_ex.min(seg_dist - 0.008) - t_en.max(0.0)).max(0.0);
                                if (use_stained_glass && occ.has_trans_tex) || occ.is_mixed_trans {
                                    let hit_t = if t_en > 0.0001 { t_en } else { t_ex };
                                    let hit_pt = ray.origin + ray.dir * hit_t;
                                    let (tc, ta) = sample_occluder_face_rgba(&occ_entities[b_idx], hit_pt, hit_n, textures);
                                    bcol = tc;
                                    op = ta;
                                } else if !use_stained_glass && op < 0.98 {
                                    bcol = Vec3::splat(0.85);
                                }
                                cur_vis = apply_glass_filter_physical(cur_vis, op, bcol, path_len);
                                if cur_vis.length_squared() < 0.00001 {
                                    cur_vis = Vec3::ZERO;
                                    return Some(0.0);
                                }
                            }
                        }
                    }
                    None
                });
            }

            vis_sum += cur_vis;
        }

        if valid_cnt > 0.0 {
            vis_sum / valid_cnt
        } else {
            Vec3::ZERO
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn evaluate_surface_texel(
        surf: &BakeSurface,
        uf: f32,
        vf: f32,
        texel_ij: (u32, u32),
        occ_entities: &[Entity],
        static_grid: &SpatialGrid,
        dense_grid: &DenseOccGrid,
        occ_props: &[OccProp],
        poly_occs: &[PolyOccData],
        relevant_lights: &[AreaLightFace],
        relevant_portal_lights: &[&PortalAreaLight],
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
        sub_portals: &[Vec<BakePortal>; 10],
        surf_occ_opt: Option<&[usize]>,
        has_near_ao: bool,
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        visited: &mut [u32],
        stamp_id: &mut u32,
        texel_occ: &mut Vec<usize>,
        hemi_dirs: &[Vec3],
        n_area_rays: usize,
        use_bayer: bool,
        use_stained_glass: bool,
    ) -> Option<([f32; 4], [u8; 4])> {
        let u_vec = surf.c2 - surf.c1;
        let v_vec = surf.c4 - surf.c1;
        let world_p = surf.c1 + u_vec * uf + v_vec * vf;
        let ro = world_p + surf.normal * 0.005;

        if dense_grid.built {
            for &c_idx in dense_grid.cell_slice(ro) {
                if c_idx == surf.ent_idx {
                    continue;
                }
                let occ = &occ_props[c_idx];
                if !occ.is_door
                    && !occ.is_portal
                    && !occ.has_trans_tex
                    && occ.opacity >= 0.98
                    && point_inside_occ(ro, occ, poly_occs, 0.001)
                {
                    return None;
                }
            }
        } else {
            let cell_cands = static_grid.get_nearby_entities_in_subspace(surf.subspace, ro, 0);
            for &c_idx in &cell_cands {
                if c_idx == surf.ent_idx || c_idx >= occ_props.len() {
                    continue;
                }
                let occ = &occ_props[c_idx];
                if !occ.is_door
                    && !occ.is_portal
                    && !occ.has_trans_tex
                    && occ.opacity >= 0.98
                    && point_inside_occ(ro, occ, poly_occs, 0.001)
                {
                    return None;
                }
            }
        }

        let p_ff = world_p - surf.normal * 0.002;

        // A. Статические площадные лампы: аналитический форм-фактор полигона + многолучевая видимость
        let mut sum_light = Vec3::ZERO;
        for l in relevant_lights {
            if (world_p - l.center).dot(l.face_normal) <= -0.005 {
                continue;
            }

            let rel = world_p - l.center;
            let uc = rel.dot(l.u_dir).clamp(-l.half_u, l.half_u);
            let vc = rel.dot(l.v_dir).clamp(-l.half_v, l.half_v);
            let closest_on_face = l.center + l.u_dir * uc + l.v_dir * vc;
            let d2_min = (closest_on_face - world_p).length_squared();
            if d2_min > l.range_sq {
                continue;
            }

            let max_dot_surf = (l.center - p_ff).dot(surf.normal)
                + l.half_u * l.u_dir.dot(surf.normal).abs()
                + l.half_v * l.v_dir.dot(surf.normal).abs();
            if max_dot_surf <= 0.0005 {
                continue;
            }

            let ff = Self::quad_form_factor(p_ff, surf.normal, &l.verts);
            if ff <= 1e-5 {
                continue;
            }

            let dist = d2_min.sqrt();
            let d_ratio = (d2_min / l.range_sq.max(0.001)).clamp(0.0, 1.0);
            let win = (1.0 - d_ratio) * (1.0 - d_ratio);
            if win <= 0.0005 {
                continue;
            }

            let soft_dist = dist;
            let dist_atten = win / (1.0 + 0.035 * soft_dist + 0.012 * soft_dist * soft_dist);
            let raw = l.color * (ff * dist_atten);
            let irrad = Vec3::new(
                raw.x / (1.0 + 0.30 * raw.x),
                raw.y / (1.0 + 0.30 * raw.y),
                raw.z / (1.0 + 0.30 * raw.z),
            );
            let pot_contrib = irrad.max_element();
            if pot_contrib <= 0.0003 {
                continue;
            }

            let vis = Self::sample_area_light_visibility(
                ro,
                p_ff,
                surf.normal,
                surf.subspace,
                surf.ent_idx,
                texel_ij,
                dist,
                pot_contrib,
                l,
                surf_occ_opt,
                occ_entities,
                static_grid,
                occ_props,
                poly_occs,
                textures,
                visited,
                stamp_id,
                texel_occ,
                n_area_rays,
                use_bayer,
                use_stained_glass,
            );
            if vis.length_squared() <= 0.00001 {
                continue;
            }
            sum_light += irrad * vis;
        }

        // A2. Статические лампы, проходящие сквозь 1–2 портала (с фильтрацией через витражи обоих миров)
        for &pl in relevant_portal_lights {
            let l = &pl.light;
            if (world_p - l.center).dot(l.face_normal) <= -0.005 {
                continue;
            }
            if let Some(gate0) = pl.gates[0] {
                if !gate0.bidirectional && (ro - gate0.center).dot(gate0.normal) <= -0.005 {
                    continue;
                }
            }
            let rel = world_p - l.center;
            let uc = rel.dot(l.u_dir).clamp(-l.half_u, l.half_u);
            let vc = rel.dot(l.v_dir).clamp(-l.half_v, l.half_v);
            let closest_on_face = l.center + l.u_dir * uc + l.v_dir * vc;
            let d2_min = (closest_on_face - world_p).length_squared();
            if d2_min > l.range_sq {
                continue;
            }
            let max_dot_surf = (l.center - p_ff).dot(surf.normal)
                + l.half_u * l.u_dir.dot(surf.normal).abs()
                + l.half_v * l.v_dir.dot(surf.normal).abs();
            if max_dot_surf <= 0.0005 {
                continue;
            }
            let ff = Self::quad_form_factor(p_ff, surf.normal, &l.verts);
            if ff <= 1e-5 {
                continue;
            }
            let dist = d2_min.sqrt();
            let d_ratio = (d2_min / l.range_sq.max(0.001)).clamp(0.0, 1.0);
            let win = (1.0 - d_ratio) * (1.0 - d_ratio);
            if win <= 0.0005 {
                continue;
            }
            let dist_atten = win / (1.0 + 0.035 * dist + 0.012 * dist * dist);
            let raw = l.color * (ff * dist_atten);
            let irrad = Vec3::new(
                raw.x / (1.0 + 0.30 * raw.x),
                raw.y / (1.0 + 0.30 * raw.y),
                raw.z / (1.0 + 0.30 * raw.z),
            );
            if irrad.max_element() <= 0.0003 {
                continue;
            }

            let vis = Self::sample_portal_area_light_visibility(
                ro,
                p_ff,
                surf.normal,
                surf.subspace,
                surf.ent_idx,
                texel_ij,
                pl,
                sub_ctxs,
                textures,
                visited,
                stamp_id,
                n_area_rays,
                use_bayer,
                use_stained_glass,
            );
            if vis.length_squared() <= 0.00001 {
                continue;
            }
            sum_light += irrad * vis;
        }

        // B. Непрерывная по-тексельная R2+IGN полусферическая видимость неба (RGB) через порталы и солнечная достижимость (A)
        let mut sky_acc = Vec3::ZERO;
        let mut sky_weight = 0.0f32;
        let mut sun_open_max = 0.0f32;
        let (sky_pu, sky_pv) = if use_bayer {
            Self::world_ign_phase(world_p, surf.normal, 97)
        } else {
            (0.5, 0.5)
        };
        let has_portals_here = !sub_portals[(surf.subspace as usize).min(9)].is_empty();
        let n_sky = hemi_dirs.len();
        let up_oriented = surf.normal.y > 0.707;
        let down_oriented = surf.normal.y < -0.707;
        let horiz_n = Vec3::new(surf.normal.x, 0.0, surf.normal.z).normalize_or_zero();
        let horiz_r = Vec3::Y.cross(horiz_n).normalize_or_zero();
        let tan_u = if surf.normal.y.abs() < 0.9 {
            surf.normal.cross(Vec3::Y).normalize_or_zero()
        } else {
            surf.normal.cross(Vec3::Z).normalize_or_zero()
        };
        let tan_v = surf.normal.cross(tan_u).normalize_or_zero();

        for k in 0..n_sky {
            let (s_dir, w) = if up_oriented {
                let (ru, rv) = Self::r2_sample(k, sky_pu, sky_pv);
                let phi = std::f32::consts::TAU * ru;
                let cos_t = (0.02 + 0.98 * rv).sqrt();
                let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
                let dir = (tan_u * (phi.cos() * sin_t) + tan_v * (phi.sin() * sin_t) + surf.normal * cos_t)
                    .normalize_or_zero();
                if dir.y <= 0.02 {
                    continue;
                }
                let nd = dir.dot(surf.normal);
                if nd <= 0.02 {
                    continue;
                }
                (dir, 1.0f32)
            } else if down_oriented {
                if !has_portals_here {
                    continue;
                }
                let (ru, rv) = Self::r2_sample(k, sky_pu, sky_pv);
                let phi = std::f32::consts::TAU * ru;
                let cos_t = (0.02 + 0.98 * rv).sqrt();
                let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
                let dir = (tan_u * (phi.cos() * sin_t) + tan_v * (phi.sin() * sin_t) + surf.normal * cos_t)
                    .normalize_or_zero();
                if dir.dot(surf.normal) <= 0.02 {
                    continue;
                }
                (dir, 1.0f32)
            } else if horiz_n.length_squared() > 0.2 {
                let (ru, rv) = Self::r2_sample(k, sky_pu, sky_pv);
                let phi = (ru - 0.5) * std::f32::consts::PI;
                let sin_el = 0.02 + 0.96 * rv;
                let cos_el = (1.0 - sin_el * sin_el).max(0.0).sqrt();
                let dir = (horiz_n * (phi.cos() * cos_el) + horiz_r * (phi.sin() * cos_el) + Vec3::Y * sin_el)
                    .normalize_or_zero();
                let nd = dir.dot(surf.normal);
                if nd <= 0.02 {
                    continue;
                }
                (dir, nd)
            } else {
                let dir = hemi_dirs[k];
                let nd = dir.dot(surf.normal);
                if nd <= 0.02 {
                    continue;
                }
                (dir, nd)
            };
            sky_weight += w;

            let s_col = if has_portals_here {
                Self::trace_sky_ray_with_portals(
                    ro,
                    s_dir,
                    surf.subspace,
                    surf.ent_idx,
                    sub_ctxs,
                    sub_portals,
                    textures,
                    visited,
                    stamp_id,
                    use_stained_glass,
                )
            } else {
                let ray = Ray::new(ro, s_dir);
                *stamp_id = stamp_id.wrapping_add(1);
                if *stamp_id == 0 {
                    visited.fill(0);
                    *stamp_id = 1;
                }
                let cur_stamp = *stamp_id;
                let mut col = Vec3::ONE;

                if dense_grid.built {
                    dense_grid.traverse_ray(&ray, 80.0, |indices| {
                        for &b_idx in indices {
                            if b_idx == surf.ent_idx || visited[b_idx] == cur_stamp {
                                continue;
                            }
                            visited[b_idx] = cur_stamp;
                            let occ = occ_props[b_idx];
                            let mut bcol = occ.color;
                            let mut op = occ.opacity;
                            if occ.is_mixed_trans || (op < 0.005 && !occ.has_trans_tex) {
                                continue;
                            }
                            if let Some((t_en, t_ex, hit_n)) =
                                ray_occ_t_normal(&ray, &occ, poly_occs, 0.003)
                            {
                                let path_len = (t_ex - t_en.max(0.0)).max(0.0);
                                if use_stained_glass && occ.has_trans_tex {
                                    let hit_t = if t_en > 0.0001 { t_en } else { t_ex };
                                    let hit_pt = ray.origin + ray.dir * hit_t;
                                    let (tc, ta) = sample_occluder_face_rgba(&occ_entities[b_idx], hit_pt, hit_n, textures);
                                    bcol = tc;
                                    op = ta;
                                } else if !use_stained_glass && op < 0.98 {
                                    bcol = Vec3::splat(0.85);
                                }
                                if op >= 0.98 {
                                    col = Vec3::ZERO;
                                    return false;
                                } else {
                                    col = apply_glass_filter_physical(col, op, bcol, path_len);
                                    if col.length_squared() < 0.00005 {
                                        col = Vec3::ZERO;
                                        return false;
                                    }
                                }
                            }
                        }
                        true
                    });
                } else {
                    static_grid.traverse_ray_chunks_in_subspace(surf.subspace, &ray, 80.0, |indices, _te| {
                        for &b_idx in indices {
                            if b_idx == surf.ent_idx || visited[b_idx] == cur_stamp {
                                continue;
                            }
                            visited[b_idx] = cur_stamp;
                            let occ = occ_props[b_idx];
                            let mut bcol = occ.color;
                            let mut op = occ.opacity;
                            if occ.is_mixed_trans || (op < 0.005 && !occ.has_trans_tex) {
                                continue;
                            }
                            if let Some((t_en, t_ex, hit_n)) =
                                ray_occ_t_normal(&ray, &occ, poly_occs, 0.003)
                            {
                                let path_len = (t_ex - t_en.max(0.0)).max(0.0);
                                if use_stained_glass && occ.has_trans_tex {
                                    let hit_t = if t_en > 0.0001 { t_en } else { t_ex };
                                    let hit_pt = ray.origin + ray.dir * hit_t;
                                    let (tc, ta) = sample_occluder_face_rgba(&occ_entities[b_idx], hit_pt, hit_n, textures);
                                    bcol = tc;
                                    op = ta;
                                } else if !use_stained_glass && op < 0.98 {
                                    bcol = Vec3::splat(0.85);
                                }
                                if op >= 0.98 {
                                    col = Vec3::ZERO;
                                    return Some(0.0);
                                } else {
                                    col = apply_glass_filter_physical(col, op, bcol, path_len);
                                    if col.length_squared() < 0.00005 {
                                        col = Vec3::ZERO;
                                        return Some(0.0);
                                    }
                                }
                            }
                        }
                        None
                    });
                }
                col
            };

            sky_acc += s_col * w;
            let max_s = s_col.x.max(s_col.y).max(s_col.z);
            if max_s > sun_open_max {
                sun_open_max = max_s;
            }
        }
        if sky_weight > 0.001 {
            sky_acc /= sky_weight;
        }

        // C. Baked Contact AO (5 лучей радиусом 0.55м) — пропускается для дальних пустых чанков
        let mut ao_val = 1.0f32;
        if has_near_ao {
            let fallback_ao;
            let ao_cands: &[usize] = if dense_grid.built {
                dense_grid.cell_slice(ro)
            } else {
                fallback_ao = static_grid.get_nearby_entities_in_subspace(surf.subspace, ro, 0);
                &fallback_ao
            };
            if !ao_cands.is_empty() {
                let tangent = if surf.normal.y.abs() < 0.9 {
                    surf.normal.cross(Vec3::Y).normalize()
                } else {
                    surf.normal.cross(Vec3::Z).normalize()
                };
                let bitangent = surf.normal.cross(tangent).normalize();
                let ao_dirs = [
                    surf.normal,
                    (surf.normal * 0.72 + tangent * 0.69).normalize(),
                    (surf.normal * 0.72 - tangent * 0.69).normalize(),
                    (surf.normal * 0.72 + bitangent * 0.69).normalize(),
                    (surf.normal * 0.72 - bitangent * 0.69).normalize(),
                ];
                let mut ao_occ = 0.0f32;
                let ao_range = 0.55f32;
                for &a_dir in &ao_dirs {
                    let ray = Ray::new(ro, a_dir);
                    let mut best_t = ao_range;
                    for &b_idx in ao_cands {
                        if b_idx == surf.ent_idx {
                            continue;
                        }
                        let occ = &occ_props[b_idx];
                        if occ.is_door || occ.is_portal || occ.opacity < 0.3 {
                            continue;
                        }
                        if let Some((t_en, _)) = ray_occ_t(&ray, occ, poly_occs, 0.0) {
                            if t_en > 0.001 && t_en < best_t {
                                best_t = t_en;
                            }
                        }
                    }
                    if best_t < ao_range {
                        ao_occ += (1.0 - best_t / ao_range) * 0.25;
                    }
                }
                ao_val = (1.0 - (ao_occ * 0.45).min(0.42)).clamp(0.58, 1.0);
            }
        }

        Some((
            [sum_light.x, sum_light.y, sum_light.z, ao_val],
            [
                (sky_acc.x * 255.0).clamp(0.0, 255.0) as u8,
                (sky_acc.y * 255.0).clamp(0.0, 255.0) as u8,
                (sky_acc.z * 255.0).clamp(0.0, 255.0) as u8,
                (sun_open_max * 255.0).clamp(0.0, 255.0) as u8,
            ],
        ))
    }

    fn collect_barrier_occluders(
        surf: &BakeSurface,
        static_grid: &SpatialGrid,
        dense_grid: &DenseOccGrid,
        occ_props: &[OccProp],
    ) -> Vec<usize> {
        let pad = Vec3::splat(0.08);
        let mn_s = surf.aabb_min - pad;
        let mx_s = surf.aabb_max + pad;
        if dense_grid.built && (mx_s.x < dense_grid.bounds_min.x || mn_s.x > dense_grid.bounds_max.x
            || mx_s.y < dense_grid.bounds_min.y || mn_s.y > dense_grid.bounds_max.y
            || mx_s.z < dense_grid.bounds_min.z || mn_s.z > dense_grid.bounds_max.z)
        {
            return Vec::new();
        }
        let scx = (mn_s.x / CHUNK_SIZE).floor() as i32;
        let scy = (mn_s.y / CHUNK_SIZE).floor() as i32;
        let scz = (mn_s.z / CHUNK_SIZE).floor() as i32;
        let ecx = (mx_s.x / CHUNK_SIZE).floor() as i32;
        let ecy = (mx_s.y / CHUNK_SIZE).floor() as i32;
        let ecz = (mx_s.z / CHUNK_SIZE).floor() as i32;

        let mut list = Vec::new();
        for cx in scx..=ecx {
            for cy in scy..=ecy {
                for cz in scz..=ecz {
                    let slice = if dense_grid.built {
                        let lx = cx - dense_grid.min_c[0];
                        let ly = cy - dense_grid.min_c[1];
                        let lz = cz - dense_grid.min_c[2];
                        if lx < 0 || ly < 0 || lz < 0
                            || lx as usize >= dense_grid.dims[0]
                            || ly as usize >= dense_grid.dims[1]
                            || lz as usize >= dense_grid.dims[2]
                        {
                            &[][..]
                        } else {
                            let ci = lz as usize * (dense_grid.dims[0] * dense_grid.dims[1])
                                + ly as usize * dense_grid.dims[0]
                                + lx as usize;
                            let (off, len) = dense_grid.cells[ci];
                            &dense_grid.indices[off as usize..(off + len) as usize]
                        }
                    } else {
                        static_grid.get_entities_in_chunk_subspace(surf.subspace, (cx, cy, cz))
                    };
                    for &b_idx in slice {
                        if b_idx == surf.ent_idx || list.contains(&b_idx) {
                            continue;
                        }
                        let occ = &occ_props[b_idx];
                        if occ.has_trans_tex || occ.opacity < 0.98 {
                            continue;
                        }
                        if occ.max.x >= mn_s.x && occ.min.x <= mx_s.x
                            && occ.max.y >= mn_s.y && occ.min.y <= mx_s.y
                            && occ.max.z >= mn_s.z && occ.min.z <= mx_s.z
                        {
                            list.push(b_idx);
                        }
                    }
                }
            }
        }
        list
    }

    #[inline]
    fn check_barrier_list(
        pa: Vec3,
        pb: Vec3,
        barrier_occ: &[usize],
        occ_props: &[OccProp],
        poly_occs: &[PolyOccData],
    ) -> bool {
        if barrier_occ.is_empty() {
            return false;
        }
        let diff = pb - pa;
        let seg_len = diff.length();
        if seg_len < 1e-4 {
            return false;
        }
        let ray = Ray::new(pa, diff / seg_len);
        for &b_idx in barrier_occ {
            let occ = &occ_props[b_idx];
            if let Some((t_en, _)) = ray_occ_t(&ray, occ, poly_occs, 0.001) {
                if t_en > 0.0005 && t_en < seg_len - 0.0005 {
                    return true;
                }
            }
        }
        false
    }

    #[inline]
    fn surface_uv_pad(len_m: f32, is_floor_patch: bool) -> (f32, f32) {
        if is_floor_patch || len_m < 1e-4 {
            return (0.0, 1.0);
        }
        let pad_u = (0.005f32 / len_m).clamp(0.0002, 0.05);
        (pad_u, 1.0 - 2.0 * pad_u)
    }

    /// Многомасштабный Edge-Aware À-Trous Wavelet Denoiser (с учётом барьеров и разности яркостей)
    fn atrous_denoise_patch(
        surf: &BakeSurface,
        iw: usize,
        ih: usize,
        is_floor_patch: bool,
        step: i32,
        valid_mask_raw: &[bool],
        barrier_occ: &[usize],
        occ_props: &[OccProp],
        poly_occs: &[PolyOccData],
        tex_direct: &mut Vec<[f32; 4]>,
        tex_sky: &mut Vec<[u8; 4]>,
    ) {
        let prev_d = tex_direct.clone();
        let prev_s = tex_sky.clone();
        let u_vec = surf.c2 - surf.c1;
        let v_vec = surf.c4 - surf.c1;
        let (u_off, u_span) = Self::surface_uv_pad(u_vec.length(), is_floor_patch);
        let (v_off, v_span) = Self::surface_uv_pad(v_vec.length(), is_floor_patch);
        let has_barriers = !barrier_occ.is_empty();
        let texel_pos = |ix: usize, iy: usize| -> Vec3 {
            let ru = if iw > 1 { ix as f32 / (iw - 1) as f32 } else { 0.5 };
            let rv = if ih > 1 { iy as f32 / (ih - 1) as f32 } else { 0.5 };
            let uf = ru * u_span + u_off;
            let vf = rv * v_span + v_off;
            surf.c1 + u_vec * uf + v_vec * vf + surf.normal * 0.005
        };

        for iy in 0..ih {
            for ix in 0..iw {
                let idx = iy * iw + ix;
                if !valid_mask_raw[idx] {
                    continue;
                }
                let pa = if has_barriers { texel_pos(ix, iy) } else { Vec3::ZERO };
                let c_d = prev_d[idx];
                let c_lum_d = c_d[0] * 0.2126 + c_d[1] * 0.7152 + c_d[2] * 0.0722;
                let c_s = prev_s[idx];
                let c_lum_s = (c_s[0] as f32 * 0.2126 + c_s[1] as f32 * 0.7152 + c_s[2] as f32 * 0.0722) / 255.0;

                let mut d_acc = [c_d[0] * 4.0, c_d[1] * 4.0, c_d[2] * 4.0];
                let mut w_sum_d = 4.0f32;
                let mut s_acc = [
                    c_s[0] as f32 * 4.0,
                    c_s[1] as f32 * 4.0,
                    c_s[2] as f32 * 4.0,
                    c_s[3] as f32 * 4.0,
                ];
                let mut w_sum_s = 4.0f32;

                for dy in -1i32..=1 {
                    let ny = iy as i32 + dy * step;
                    if ny < 0 || ny >= ih as i32 {
                        continue;
                    }
                    let row = ny as usize * iw;
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = ix as i32 + dx * step;
                        if nx < 0 || nx >= iw as i32 {
                            continue;
                        }
                        let nidx = row + nx as usize;
                        if !valid_mask_raw[nidx] {
                            continue;
                        }
                        let n_d = prev_d[nidx];
                        let n_s = prev_s[nidx];
                        if has_barriers {
                            let sky_diff = (c_s[0] as i32 - n_s[0] as i32).abs() > 10
                                || (c_s[1] as i32 - n_s[1] as i32).abs() > 10
                                || (c_s[2] as i32 - n_s[2] as i32).abs() > 10
                                || (c_s[3] as i32 - n_s[3] as i32).abs() > 10;
                            let dir_diff = (c_d[0] - n_d[0]).abs()
                                + (c_d[1] - n_d[1]).abs()
                                + (c_d[2] - n_d[2]).abs()
                                > 0.025;
                            if sky_diff || dir_diff {
                                let pb = texel_pos(nx as usize, ny as usize);
                                if Self::check_barrier_list(pa, pb, barrier_occ, occ_props, poly_occs) {
                                    continue;
                                }
                            }
                        }
                        let kw = if dx == 0 || dy == 0 { 2.0f32 } else { 1.0f32 };
                        let ao_diff = (c_d[3] - n_d[3]).abs();
                        let w_ao = (-(ao_diff * ao_diff) / 0.04).exp();

                        let n_lum_d = n_d[0] * 0.2126 + n_d[1] * 0.7152 + n_d[2] * 0.0722;
                        let sig_d = (0.45 * c_lum_d.max(n_lum_d) + 0.10).max(0.08);
                        let diff_d = (c_lum_d - n_lum_d) / sig_d;
                        let wd = kw * w_ao * (-(diff_d * diff_d)).exp();
                        d_acc[0] += n_d[0] * wd;
                        d_acc[1] += n_d[1] * wd;
                        d_acc[2] += n_d[2] * wd;
                        w_sum_d += wd;

                        let n_lum_s = (n_s[0] as f32 * 0.2126 + n_s[1] as f32 * 0.7152 + n_s[2] as f32 * 0.0722) / 255.0;
                        let diff_s = (c_lum_s - n_lum_s) / 0.35;
                        let ws = kw * w_ao * (-(diff_s * diff_s)).exp();
                        s_acc[0] += n_s[0] as f32 * ws;
                        s_acc[1] += n_s[1] as f32 * ws;
                        s_acc[2] += n_s[2] as f32 * ws;
                        s_acc[3] += n_s[3] as f32 * ws;
                        w_sum_s += ws;
                    }
                }

                tex_direct[idx][0] = d_acc[0] / w_sum_d;
                tex_direct[idx][1] = d_acc[1] / w_sum_d;
                tex_direct[idx][2] = d_acc[2] / w_sum_d;
                tex_sky[idx][0] = (s_acc[0] / w_sum_s).round().clamp(0.0, 255.0) as u8;
                tex_sky[idx][1] = (s_acc[1] / w_sum_s).round().clamp(0.0, 255.0) as u8;
                tex_sky[idx][2] = (s_acc[2] / w_sum_s).round().clamp(0.0, 255.0) as u8;
                tex_sky[idx][3] = (s_acc[3] / w_sum_s).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    /// Предотвращает билинейную утечку света через сверхтонкие (0.01–0.02 м) пересекающие стены и потолки (по всем 8 соседям)
    fn apply_thin_barrier_clamp(
        surf: &BakeSurface,
        iw: usize,
        ih: usize,
        valid_mask_raw: Option<&[bool]>,
        barrier_occ: &[usize],
        occ_props: &[OccProp],
        poly_occs: &[PolyOccData],
        tex_direct: &mut Vec<[f32; 4]>,
        tex_sky: &mut Vec<[u8; 4]>,
    ) {
        if barrier_occ.is_empty() {
            return;
        }
        let u_vec = surf.c2 - surf.c1;
        let v_vec = surf.c4 - surf.c1;
        let (u_off, u_span) = Self::surface_uv_pad(u_vec.length(), false);
        let (v_off, v_span) = Self::surface_uv_pad(v_vec.length(), false);
        let prev_d = tex_direct.clone();
        let prev_s = tex_sky.clone();

        let texel_pos = |ix: usize, iy: usize| -> Vec3 {
            let ru = if iw > 1 { ix as f32 / (iw - 1) as f32 } else { 0.5 };
            let rv = if ih > 1 { iy as f32 / (ih - 1) as f32 } else { 0.5 };
            let uf = ru * u_span + u_off;
            let vf = rv * v_span + v_off;
            surf.c1 + u_vec * uf + v_vec * vf + surf.normal * 0.005
        };

        for iy in 0..ih {
            for ix in 0..iw {
                let idx = iy * iw + ix;
                if let Some(mask) = valid_mask_raw {
                    if !mask[idx] {
                        continue;
                    }
                }
                let pa = texel_pos(ix, iy);
                for dy in -1i32..=1 {
                    let ny = iy as i32 + dy;
                    if ny < 0 || ny >= ih as i32 {
                        continue;
                    }
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = ix as i32 + dx;
                        if nx < 0 || nx >= iw as i32 {
                            continue;
                        }
                        let nidx = ny as usize * iw + nx as usize;
                        if let Some(mask) = valid_mask_raw {
                            if !mask[nidx] {
                                continue;
                            }
                        }
                        let sky_diff = (prev_s[idx][0] as i32 - prev_s[nidx][0] as i32).abs() > 16
                            || (prev_s[idx][1] as i32 - prev_s[nidx][1] as i32).abs() > 16
                            || (prev_s[idx][2] as i32 - prev_s[nidx][2] as i32).abs() > 16
                            || (prev_s[idx][3] as i32 - prev_s[nidx][3] as i32).abs() > 16;
                        let dir_diff = (prev_d[idx][0] - prev_d[nidx][0]).abs()
                            + (prev_d[idx][1] - prev_d[nidx][1]).abs()
                            + (prev_d[idx][2] - prev_d[nidx][2]).abs()
                            > 0.04;
                        if !sky_diff && !dir_diff {
                            continue;
                        }
                        let cur_lum = (prev_s[idx][0] as f32 + prev_s[idx][1] as f32 + prev_s[idx][2] as f32 + prev_s[idx][3] as f32) / 255.0
                            + prev_d[idx][0] + prev_d[idx][1] + prev_d[idx][2];
                        let nbr_lum = (prev_s[nidx][0] as f32 + prev_s[nidx][1] as f32 + prev_s[nidx][2] as f32 + prev_s[nidx][3] as f32) / 255.0
                            + prev_d[nidx][0] + prev_d[nidx][1] + prev_d[nidx][2];
                        if cur_lum <= nbr_lum {
                            continue;
                        }
                        let pb = texel_pos(nx as usize, ny as usize);
                        if Self::check_barrier_list(pa, pb, barrier_occ, occ_props, poly_occs) {
                            for c in 0..3 {
                                tex_direct[idx][c] = tex_direct[idx][c].min(prev_d[nidx][c]);
                            }
                            for c in 0..4 {
                                tex_sky[idx][c] = tex_sky[idx][c].min(prev_s[nidx][c]);
                            }
                        }
                    }
                }
            }
        }
    }

    fn build_hemi_dirs(sky_rings: usize) -> Vec<Vec3> {
        let count = match sky_rings {
            0 => 8usize,
            1 => 14,
            _ => 24,
        };
        let mut dirs = Vec::with_capacity(count);
        let golden_angle = std::f32::consts::PI * (3.0 - 5.0f32.sqrt());
        for i in 0..count {
            let y = 0.04 + 0.94 * ((i as f32 + 0.5) / count as f32);
            let r = (1.0 - y * y).sqrt();
            let theta = i as f32 * golden_angle;
            dirs.push(Vec3::new(theta.cos() * r, y, theta.sin() * r).normalize());
        }
        dirs
    }

    fn collect_surf_light_occluders(
        surf: &BakeSurface,
        relevant_lights: &[AreaLightFace],
        static_grid: &SpatialGrid,
        dense_grid: &DenseOccGrid,
        occ_props: &[OccProp],
    ) -> Option<Vec<usize>> {
        if relevant_lights.is_empty() {
            return Some(Vec::new());
        }
        let mut mn = surf.aabb_min;
        let mut mx = surf.aabb_max;
        for l in relevant_lights {
            mn = mn.min(l.aabb_min);
            mx = mx.max(l.aabb_max);
        }
        mn -= Vec3::splat(0.1);
        mx += Vec3::splat(0.1);

        let scx = (mn.x / CHUNK_SIZE).floor() as i32;
        let scy = (mn.y / CHUNK_SIZE).floor() as i32;
        let scz = (mn.z / CHUNK_SIZE).floor() as i32;
        let ecx = (mx.x / CHUNK_SIZE).floor() as i32;
        let ecy = (mx.y / CHUNK_SIZE).floor() as i32;
        let ecz = (mx.z / CHUNK_SIZE).floor() as i32;

        let nx = (ecx - scx + 1).max(0) as usize;
        let ny = (ecy - scy + 1).max(0) as usize;
        let nz = (ecz - scz + 1).max(0) as usize;
        if nx * ny * nz > 64 {
            return None;
        }

        let mut list = Vec::with_capacity(24);
        for cx in scx..=ecx {
            for cy in scy..=ecy {
                for cz in scz..=ecz {
                    let slice = if dense_grid.built {
                        let lx = cx - dense_grid.min_c[0];
                        let ly = cy - dense_grid.min_c[1];
                        let lz = cz - dense_grid.min_c[2];
                        if lx < 0 || ly < 0 || lz < 0
                            || lx as usize >= dense_grid.dims[0]
                            || ly as usize >= dense_grid.dims[1]
                            || lz as usize >= dense_grid.dims[2]
                        {
                            &[][..]
                        } else {
                            let ci = lz as usize * (dense_grid.dims[0] * dense_grid.dims[1])
                                + ly as usize * dense_grid.dims[0]
                                + lx as usize;
                            let (off, len) = dense_grid.cells[ci];
                            &dense_grid.indices[off as usize..(off + len) as usize]
                        }
                    } else {
                        static_grid.get_entities_in_chunk_subspace(surf.subspace, (cx, cy, cz))
                    };
                    for &b_idx in slice {
                        if b_idx == surf.ent_idx || list.contains(&b_idx) {
                            continue;
                        }
                        let occ = &occ_props[b_idx];
                        if occ.opacity < 0.005 && !occ.has_trans_tex {
                            continue;
                        }
                        if occ.max.x >= mn.x && occ.min.x <= mx.x
                            && occ.max.y >= mn.y && occ.min.y <= mx.y
                            && occ.max.z >= mn.z && occ.min.z <= mx.z
                        {
                            list.push(b_idx);
                        }
                    }
                }
            }
        }
        Some(list)
    }

    #[allow(clippy::too_many_arguments)]
    fn bake_probes(
        target_sub: u8,
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
        sub_portals: &[Vec<BakePortal>; 10],
        portal_lights: &[PortalAreaLight],
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        hemi_dirs: &[Vec3],
    ) -> ([u32; 3], Vec3, Vec3, Vec<f32>) {
        Self::bake_probes_region(
            target_sub,
            sub_ctxs,
            sub_portals,
            portal_lights,
            textures,
            hemi_dirs,
            None,
            &[],
            0.0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn bake_probes_region(
        target_sub: u8,
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
        sub_portals: &[Vec<BakePortal>; 10],
        portal_lights: &[PortalAreaLight],
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        hemi_dirs: &[Vec3],
        prev_probes: Option<&([u32; 3], Vec3, Vec3, Vec<f32>)>,
        focus_boxes: &[(Vec3, Vec3)],
        focus_radius: f32,
    ) -> ([u32; 3], Vec3, Vec3, Vec<f32>) {
        let Some(ctx) = sub_ctxs[(target_sub as usize).min(9)].as_ref() else {
            let mut flat = Vec::with_capacity(8 * 4);
            for _ in 0..8 {
                flat.extend_from_slice(&[0.0, 0.0, 0.0, 1.0]);
            }
            return ([2, 2, 2], Vec3::ZERO, Vec3::ONE, flat);
        };
        let occ_entities = &ctx.occ_entities;
        let static_grid = &ctx.static_grid;
        let dense_grid = &ctx.dense_grid;
        let occ_props = &ctx.occ_props;
        let poly_occs = &ctx.poly_occs;
        let static_lights = &ctx.static_lights;
        let portals_here = &sub_portals[(target_sub as usize).min(9)];

        if occ_entities.is_empty() && portals_here.is_empty() {
            let mut flat = Vec::with_capacity(8 * 4);
            for _ in 0..8 {
                flat.extend_from_slice(&[0.0, 0.0, 0.0, 1.0]);
            }
            return ([2, 2, 2], Vec3::ZERO, Vec3::ONE, flat);
        }
        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        for e in occ_entities {
            let (mn, mx) = e.get_aabb();
            bmin = bmin.min(mn);
            bmax = bmax.max(mx);
        }
        for p in portals_here {
            let ext = p.right.abs() * p.hw + p.up.abs() * p.hh + p.normal.abs() * 0.1;
            bmin = bmin.min(p.center - ext);
            bmax = bmax.max(p.center + ext);
        }
        bmin -= Vec3::splat(2.0);
        bmax += Vec3::splat(2.0);
        let span = (bmax - bmin).max(Vec3::ONE);
        let nx = (span.x / 2.0).round().clamp(4.0, 32.0) as u32;
        let ny = (span.y / 2.0).round().clamp(4.0, 16.0) as u32;
        let nz = (span.z / 2.0).round().clamp(4.0, 32.0) as u32;
        let total = (nx * ny * nz) as usize;
        let max_occ_len = sub_ctxs
            .iter()
            .filter_map(|c| c.as_ref().map(|x| x.occ_entities.len()))
            .max()
            .unwrap_or(0);

        let voxel_step = (span.x / nx as f32)
            .max(span.y / ny as f32)
            .max(span.z / nz as f32);
        let probe_rad = focus_radius + voxel_step * 1.8;
        let probe_rad_sq = probe_rad * probe_rad;
        let reuse_prev: Option<&[f32]> = prev_probes.and_then(|p| {
            if p.0 == [nx, ny, nz]
                && nx > 2
                && (p.1 - bmin).length_squared() < 1e-4
                && (p.2 - bmax).length_squared() < 1e-4
                && p.3.len() == total * 4
                && !focus_boxes.is_empty()
            {
                Some(p.3.as_slice())
            } else {
                None
            }
        });

        let coords: Vec<(u32, u32, u32)> = (0..total)
            .map(|i| {
                let z = (i as u32) / (nx * ny);
                let rem = (i as u32) % (nx * ny);
                let y = rem / nx;
                let x = rem % nx;
                (x, y, z)
            })
            .collect();

        let voxels: Vec<([f32; 4], bool)> = coords
            .par_iter()
            .enumerate()
            .map_init(
                || (vec![0u32; max_occ_len], 1u32),
                |(visited, stamp_id), (v_i, &(ix, iy, iz))| {
                    let fx = (ix as f32 + 0.5) / nx as f32;
                    let fy = (iy as f32 + 0.5) / ny as f32;
                    let fz = (iz as f32 + 0.5) / nz as f32;
                    let wp = Vec3::new(
                        bmin.x + span.x * fx,
                        bmin.y + span.y * fy,
                        bmin.z + span.z * fz,
                    );
                    if let Some(prev_data) = reuse_prev {
                        let in_focus = focus_boxes.iter().any(|&(mn, mx)| {
                            Self::aabb_dist_sq(wp, wp, mn, mx) <= probe_rad_sq
                        });
                        if !in_focus {
                            let off = v_i * 4;
                            return (
                                [
                                    prev_data[off],
                                    prev_data[off + 1],
                                    prev_data[off + 2],
                                    prev_data[off + 3],
                                ],
                                true,
                            );
                        }
                    }

                        let mut inside_solid = false;
                        if dense_grid.built {
                            for &b_idx in dense_grid.cell_slice(wp) {
                                let occ = &occ_props[b_idx];
                                if !occ.has_trans_tex
                                    && !occ.is_mixed_trans
                                    && occ.opacity >= 0.98
                                    && point_inside_occ(wp, occ, poly_occs, 0.001)
                                {
                                    inside_solid = true;
                                    break;
                                }
                            }
                        } else {
                            for &b_idx in &static_grid.get_nearby_entities_in_subspace(target_sub, wp, 0) {
                                if b_idx >= occ_props.len() {
                                    continue;
                                }
                                let occ = &occ_props[b_idx];
                                if !occ.has_trans_tex
                                    && !occ.is_mixed_trans
                                    && occ.opacity >= 0.98
                                    && point_inside_occ(wp, occ, poly_occs, 0.001)
                                {
                                    inside_solid = true;
                                    break;
                                }
                            }
                        }
                    if inside_solid {
                        return ([0.0; 4], false);
                    }

                    let mut sum_l = Vec3::ZERO;
                    for l in static_lights {
                        let rel = wp - l.center;
                        let uc = rel.dot(l.u_dir).clamp(-l.half_u, l.half_u);
                        let vc = rel.dot(l.v_dir).clamp(-l.half_v, l.half_v);
                        let closest_on_face = l.center + l.u_dir * uc + l.v_dir * vc;
                        let to_l = closest_on_face - wp;
                        let d2 = to_l.length_squared();
                        if d2 > l.range_sq {
                            continue;
                        }
                        let emit_forward = (-to_l).dot(l.face_normal);
                        if emit_forward <= -0.005 {
                            continue;
                        }
                        let dist = d2.sqrt().max(0.05);
                        let area = (l.half_u * 2.0) * (l.half_v * 2.0);
                        let emit_cos = (emit_forward.max(0.0) / dist).clamp(0.0, 1.0);
                        let ff_approx = (area * emit_cos) / (std::f32::consts::PI * dist * dist + area);
                        let d_ratio = (d2 / l.range_sq.max(0.001)).clamp(0.0, 1.0);
                        let win = (1.0 - d_ratio) * (1.0 - d_ratio);
                        let dist_atten = win / (1.0 + 0.035 * dist + 0.012 * dist * dist);

                        let cur_vis = Self::trace_segment_in_ctx(
                            ctx,
                            wp,
                            closest_on_face,
                            usize::MAX,
                            l.ent_idx,
                            0.01,
                            textures,
                            visited,
                            stamp_id,
                            true,
                        );
                        let raw = l.color * (ff_approx * dist_atten);
                        let irrad = Vec3::new(
                            raw.x / (1.0 + 0.30 * raw.x),
                            raw.y / (1.0 + 0.30 * raw.y),
                            raw.z / (1.0 + 0.30 * raw.z),
                        );
                        sum_l += irrad * cur_vis * 0.75;
                    }

                    for pl in portal_lights {
                        let l = &pl.light;
                        let rel = wp - l.center;
                        let uc = rel.dot(l.u_dir).clamp(-l.half_u, l.half_u);
                        let vc = rel.dot(l.v_dir).clamp(-l.half_v, l.half_v);
                        let closest_on_face = l.center + l.u_dir * uc + l.v_dir * vc;
                        let to_l = closest_on_face - wp;
                        let d2 = to_l.length_squared();
                        if d2 > l.range_sq {
                            continue;
                        }
                        let emit_forward = (-to_l).dot(l.face_normal);
                        if emit_forward <= -0.005 {
                            continue;
                        }
                        if let Some(gate0) = pl.gates[0] {
                            if !gate0.bidirectional && (wp - gate0.center).dot(gate0.normal) <= -0.005 {
                                continue;
                            }
                        }
                        let dist = d2.sqrt().max(0.05);
                        let area = (l.half_u * 2.0) * (l.half_v * 2.0);
                        let emit_cos = (emit_forward.max(0.0) / dist).clamp(0.0, 1.0);
                        let ff_approx = (area * emit_cos) / (std::f32::consts::PI * dist * dist + area);
                        let d_ratio = (d2 / l.range_sq.max(0.001)).clamp(0.0, 1.0);
                        let win = (1.0 - d_ratio) * (1.0 - d_ratio);
                        let dist_atten = win / (1.0 + 0.035 * dist + 0.012 * dist * dist);

                        let mut cur_ro = wp;
                        let mut cur_target = closest_on_face;
                        let mut cur_sub = target_sub;
                        let mut cur_skip_a = usize::MAX;
                        let mut cur_vis = Vec3::ONE;
                        let mut blocked = false;
                        for g_i in 0..pl.num_gates {
                            let Some(gate) = pl.gates[g_i] else {
                                blocked = true;
                                break;
                            };
                            let seg = cur_target - cur_ro;
                            let seg_d = seg.length();
                            if seg_d < 1e-4 {
                                blocked = true;
                                break;
                            }
                            let ray = Ray::new(cur_ro, seg / seg_d);
                            let Some((t_p, hit_p, _)) = Self::intersect_ray_portal_plane(
                                &ray,
                                gate.center,
                                gate.right,
                                gate.up,
                                gate.normal,
                                gate.hw,
                                gate.hh,
                                gate.bidirectional,
                            ) else {
                                blocked = true;
                                break;
                            };
                            if t_p >= seg_d - 0.001 {
                                blocked = true;
                                break;
                            }
                            if let Some(c_cur) = sub_ctxs[cur_sub as usize].as_ref() {
                                cur_vis *= Self::trace_segment_in_ctx(
                                    c_cur,
                                    cur_ro,
                                    hit_p,
                                    cur_skip_a,
                                    gate.src_occ_idx,
                                    0.002,
                                    textures,
                                    visited,
                                    stamp_id,
                                    true,
                                );
                                if cur_vis.length_squared() < 1e-5 {
                                    blocked = true;
                                    break;
                                }
                            }
                            let next_dir = gate.xform.transform_vector3(ray.dir).normalize_or_zero();
                            cur_ro = (gate.xform * hit_p.extend(1.0)).truncate() + next_dir * 0.002;
                            cur_target = (gate.xform * cur_target.extend(1.0)).truncate();
                            cur_sub = gate.dst_subspace;
                            cur_skip_a = gate.dst_occ_idx;
                        }
                        if blocked {
                            continue;
                        }
                        if let Some(c_dst) = sub_ctxs[cur_sub as usize].as_ref() {
                            cur_vis *= Self::trace_segment_in_ctx(
                                c_dst,
                                cur_ro,
                                cur_target,
                                cur_skip_a,
                                l.ent_idx,
                                0.01,
                                textures,
                                visited,
                                stamp_id,
                                true,
                            );
                        }
                        if cur_vis.length_squared() < 1e-5 {
                            continue;
                        }
                        let raw = l.color * (ff_approx * dist_atten);
                        let irrad = Vec3::new(
                            raw.x / (1.0 + 0.30 * raw.x),
                            raw.y / (1.0 + 0.30 * raw.y),
                            raw.z / (1.0 + 0.30 * raw.z),
                        );
                        sum_l += irrad * cur_vis * 0.75;
                    }

                    let mut sky_acc = 0.0f32;
                    let mut sky_cnt = 0.0f32;
                    for &s_dir in hemi_dirs.iter().take(12) {
                        if s_dir.y <= 0.02 {
                            continue;
                        }
                        sky_cnt += 1.0;
                        let s_col = if !portals_here.is_empty() {
                            Self::trace_sky_ray_with_portals(
                                wp,
                                s_dir,
                                target_sub,
                                usize::MAX,
                                sub_ctxs,
                                sub_portals,
                                textures,
                                visited,
                                stamp_id,
                                false,
                            )
                        } else {
                            let ray = Ray::new(wp, s_dir);
                            *stamp_id = stamp_id.wrapping_add(1);
                            if *stamp_id == 0 {
                                visited.fill(0);
                                *stamp_id = 1;
                            }
                            let cur_stamp = *stamp_id;
                            let mut vis = 1.0f32;
                            if dense_grid.built {
                                dense_grid.traverse_ray(&ray, 65.0, |indices| {
                                    for &b_idx in indices {
                                        if visited[b_idx] == cur_stamp {
                                            continue;
                                        }
                                        visited[b_idx] = cur_stamp;
                                        let occ = &occ_props[b_idx];
                                        if occ.is_mixed_trans || occ.opacity < 0.02 {
                                            continue;
                                        }
                                        if ray_occ_t(&ray, occ, poly_occs, 0.0).is_some() {
                                            if occ.opacity >= 0.98 {
                                                vis = 0.0;
                                                return false;
                                            } else {
                                                vis *= 1.0 - occ.opacity;
                                            }
                                        }
                                    }
                                    true
                                });
                            } else {
                                static_grid.traverse_ray_chunks_in_subspace(target_sub, &ray, 65.0, |indices, _te| {
                                    for &b_idx in indices {
                                        if visited[b_idx] == cur_stamp {
                                            continue;
                                        }
                                        visited[b_idx] = cur_stamp;
                                        let occ = &occ_props[b_idx];
                                        if occ.is_mixed_trans || occ.opacity < 0.02 {
                                            continue;
                                        }
                                        if ray_occ_t(&ray, occ, poly_occs, 0.0).is_some() {
                                            if occ.opacity >= 0.98 {
                                                vis = 0.0;
                                                return Some(0.0);
                                            } else {
                                                vis *= 1.0 - occ.opacity;
                                            }
                                        }
                                    }
                                    None
                                });
                            }
                            Vec3::splat(vis)
                        };
                        sky_acc += s_col.x.max(s_col.y).max(s_col.z);
                    }
                    let sky_v = if sky_cnt > 0.0 { sky_acc / sky_cnt } else { 0.0 };
                    ([sum_l.x, sum_l.y, sum_l.z, sky_v], true)
                },
            )
            .collect();

        let mut voxels_data: Vec<[f32; 4]> = Vec::with_capacity(total);
        let mut valid_mask: Vec<bool> = Vec::with_capacity(total);
        let mut any_invalid = false;
        for (v, ok) in voxels {
            voxels_data.push(v);
            valid_mask.push(ok);
            if !ok {
                any_invalid = true;
            }
        }

        if any_invalid {
            let nx_u = nx as usize;
            let ny_u = ny as usize;
            let nz_u = nz as usize;
            let nxy = nx_u * ny_u;
            let crosses_solid_ground = |px: f32, pz: f32, y_a: f32, y_b: f32| -> bool {
                if (y_a > 0.0) == (y_b > 0.0) {
                    return false;
                }
                !ctx.hole_aabbs.iter().any(|(mn, mx, poly_opt)| {
                    if px < mn.x || px > mx.x || pz < mn.z || pz > mx.z {
                        return false;
                    }
                    match poly_opt {
                        Some(poly) => point_in_convex_polygon_2d(Vec2::new(px, pz), poly, 0.0),
                        None => true,
                    }
                })
            };

            for _pass in 0..4 {
                let prev_data = voxels_data.clone();
                let prev_valid = valid_mask.clone();
                let mut changed = false;

                for iz in 0..nz_u {
                    let wp_z = bmin.z + span.z * ((iz as f32 + 0.5) / nz as f32);
                    for iy in 0..ny_u {
                        let wp_y = bmin.y + span.y * ((iy as f32 + 0.5) / ny as f32);
                        for ix in 0..nx_u {
                            let idx = iz * nxy + iy * nx_u + ix;
                            if prev_valid[idx] {
                                continue;
                            }
                            let wp_x = bmin.x + span.x * ((ix as f32 + 0.5) / nx as f32);
                            let mut rgb_sum = [0.0f32; 3];
                            let mut sky_min = f32::INFINITY;
                            let mut cnt = 0.0f32;

                            for (dx, dy, dz) in [
                                (-1i32, 0, 0), (1, 0, 0),
                                (0, -1, 0), (0, 1, 0),
                                (0, 0, -1), (0, 0, 1),
                            ] {
                                let nxi = ix as i32 + dx;
                                let nyi = iy as i32 + dy;
                                let nzi = iz as i32 + dz;
                                if nxi >= 0 && nxi < nx_u as i32
                                    && nyi >= 0 && nyi < ny_u as i32
                                    && nzi >= 0 && nzi < nz_u as i32
                                {
                                    let n_y = bmin.y + span.y * ((nyi as f32 + 0.5) / ny as f32);
                                    if crosses_solid_ground(wp_x, wp_z, wp_y, n_y) {
                                        continue;
                                    }
                                    let nidx = nzi as usize * nxy + nyi as usize * nx_u + nxi as usize;
                                    if prev_valid[nidx] {
                                        rgb_sum[0] += prev_data[nidx][0];
                                        rgb_sum[1] += prev_data[nidx][1];
                                        rgb_sum[2] += prev_data[nidx][2];
                                        if prev_data[nidx][3] < sky_min {
                                            sky_min = prev_data[nidx][3];
                                        }
                                        cnt += 1.0;
                                    }
                                }
                            }

                            if cnt == 0.0 {
                                for dz in -1i32..=1 {
                                    for dy in -1i32..=1 {
                                        for dx in -1i32..=1 {
                                            if dx == 0 && dy == 0 && dz == 0 {
                                                continue;
                                            }
                                            let nxi = ix as i32 + dx;
                                            let nyi = iy as i32 + dy;
                                            let nzi = iz as i32 + dz;
                                            if nxi >= 0 && nxi < nx_u as i32
                                                && nyi >= 0 && nyi < ny_u as i32
                                                && nzi >= 0 && nzi < nz_u as i32
                                            {
                                                let n_y = bmin.y + span.y * ((nyi as f32 + 0.5) / ny as f32);
                                                if crosses_solid_ground(wp_x, wp_z, wp_y, n_y) {
                                                    continue;
                                                }
                                                let nidx = nzi as usize * nxy + nyi as usize * nx_u + nxi as usize;
                                                if prev_valid[nidx] {
                                                    rgb_sum[0] += prev_data[nidx][0];
                                                    rgb_sum[1] += prev_data[nidx][1];
                                                    rgb_sum[2] += prev_data[nidx][2];
                                                    if prev_data[nidx][3] < sky_min {
                                                        sky_min = prev_data[nidx][3];
                                                    }
                                                    cnt += 1.0;
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            if cnt > 0.0 {
                                voxels_data[idx] = [
                                    rgb_sum[0] / cnt,
                                    rgb_sum[1] / cnt,
                                    rgb_sum[2] / cnt,
                                    sky_min,
                                ];
                                valid_mask[idx] = true;
                                changed = true;
                            }
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
        }

        let mut flat = Vec::with_capacity(total * 4);
        for v in voxels_data {
            flat.extend_from_slice(&v);
        }
        ([nx, ny, nz], bmin, bmax, flat)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_gi_pass(
        surfaces: &[BakeSurface],
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
        sub_portals: &[Vec<BakePortal>; 10],
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        gi_intensity: f32,
        quality_norm: f32,
        direct_rgba: &mut [f32],
        sky_rgba: &mut [u8],
        surface_filter: Option<&[usize]>,
    ) {
        if gi_intensity < 1.0 || surfaces.is_empty() {
            return;
        }
        let gi_scale = (gi_intensity / 100.0).clamp(0.0, 1.0);
        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let layer_floats = aw * aw * 4;
        let num_bounces = if gi_intensity >= 20.0 { 2usize } else { 1usize };
        let max_occ_len = sub_ctxs
            .iter()
            .filter_map(|c| c.as_ref().map(|x| x.occ_entities.len()))
            .max()
            .unwrap_or(0);

        let target_indices: Vec<usize> = match surface_filter {
            Some(list) => list.to_vec(),
            None => (0..surfaces.len()).collect(),
        };

        let mut prev_direct = direct_rgba.to_vec();
        let mut prev_sky = sky_rgba.to_vec();

        for bounce in 0..num_bounces {
            let bounce_dir_gain = if bounce == 0 { 1.25 } else { 0.48 } * gi_scale;
            let bounce_sky_gain = if bounce == 0 { 0.85 } else { 0.35 } * gi_scale;
            let max_vpls_patch = if bounce == 0 { 256usize } else { 96usize };
            let max_vpls_point = if bounce == 0 {
                if quality_norm > 0.80 { 72usize } else { 56usize }
            } else {
                24usize
            };
            let ctrl_step_m = if bounce == 0 {
                if quality_norm > 0.80 { 0.50f32 } else { 0.65f32 }
            } else {
                1.00f32
            };
            let ctrl_max_dim = if bounce == 0 {
                if quality_norm > 0.80 { 16usize } else { 12usize }
            } else {
                8usize
            };

            let mut sub_vpls: [Vec<BounceVpl>; 10] = std::array::from_fn(|_| Vec::new());
            let mut total_vpls = 0usize;
            for surf in surfaces {
                if surf.albedo_lin.max_element() < 0.01 {
                    continue;
                }
                let u_vec = surf.c2 - surf.c1;
                let v_vec = surf.c4 - surf.c1;
                let u_len = u_vec.length();
                let v_len = v_vec.length();
                if u_len < 0.05 || v_len < 0.05 {
                    continue;
                }

                let is_floor = surf.key_floor.is_some();
                if is_floor && !surf.is_near_geometry {
                    continue;
                }
                let (nu, nv) = if is_floor {
                    (4usize, 4usize)
                } else if bounce == 0 {
                    (
                        ((u_len / 1.15).round() as usize).clamp(1, 5),
                        ((v_len / 1.15).round() as usize).clamp(1, 5),
                    )
                } else {
                    (
                        ((u_len / 1.80).round() as usize).clamp(1, 3),
                        ((v_len / 1.80).round() as usize).clamp(1, 3),
                    )
                };

                let l_base = surf.rect.layer as usize * layer_floats;
                let ax = surf.rect.ax as usize;
                let ay = surf.rect.ay as usize;
                let iw = surf.rect.inner_w as usize;
                let ih = surf.rect.inner_h as usize;
                let s_i = (surf.subspace as usize).min(9);

                let mut poly_samples: Vec<(f32, f32)> = Vec::new();
                for iv in 0..nv {
                    let fv = (iv as f32 + 0.5) / nv as f32;
                    for iu in 0..nu {
                        let fu = (iu as f32 + 0.5) / nu as f32;
                        if let Some(ref poly01) = surf.poly_uv01 {
                            if !point_in_convex_polygon_2d(Vec2::new(fu, fv), poly01, 0.02) {
                                continue;
                            }
                        }
                        poly_samples.push((fu, fv));
                    }
                }
                if poly_samples.is_empty() {
                    if let Some(ref poly01) = surf.poly_uv01 {
                        if !poly01.is_empty() {
                            let c01 = poly01.iter().copied().sum::<Vec2>() / poly01.len() as f32;
                            poly_samples.push((c01.x, c01.y));
                        }
                    }
                }
                if poly_samples.is_empty() {
                    continue;
                }
                let eff_area = if surf.poly_uv01.is_some() && surf.poly_area > 1e-4 {
                    surf.poly_area
                } else {
                    u_len * v_len
                };
                let cell_area = eff_area / poly_samples.len() as f32;

                for (fu, fv) in poly_samples {
                    let iy = ((fv * (ih.saturating_sub(1)) as f32).round() as usize).min(ih.saturating_sub(1));
                    let ix = ((fu * (iw.saturating_sub(1)) as f32).round() as usize).min(iw.saturating_sub(1));

                    let idx = l_base + ((ay + 1 + iy) * aw + (ax + 1 + ix)) * 4;
                    let d_rgb = Vec3::new(prev_direct[idx], prev_direct[idx + 1], prev_direct[idx + 2]);
                    let s_rgb = Vec3::new(
                        prev_sky[idx] as f32 / 255.0,
                        prev_sky[idx + 1] as f32 / 255.0,
                        prev_sky[idx + 2] as f32 / 255.0,
                    );
                    let s_a = prev_sky[idx + 3] as f32 / 255.0;
                    let sun_bounce_boost = if is_floor { 1.0 } else { 1.0 + s_a * 0.95 };

                    let dir_rad = d_rgb * surf.albedo_lin * cell_area;
                    let sky_rad = s_rgb * surf.albedo_lin * cell_area * sun_bounce_boost;
                    if dir_rad.max_element() < 0.004 && sky_rad.max_element() < 0.004 {
                        continue;
                    }

                    let wp = surf.c1 + u_vec * fu + v_vec * fv + surf.normal * 0.03;
                    sub_vpls[s_i].push(BounceVpl {
                        ent_idx: surf.ent_idx,
                        pos: wp,
                        normal: surf.normal,
                        dir_rad,
                        sky_rad,
                        area: cell_area,
                    });
                    total_vpls += 1;
                }
            }

            if total_vpls == 0 {
                break;
            }

            // Пробрасываем VPL через порталы на 1 хоп для перетекания цветных отскоков света между комнатами
            let mut portal_vpls: [Vec<PortalBounceVpl>; 10] = std::array::from_fn(|_| Vec::new());
            for sub_a in 0..10 {
                for p in &sub_portals[sub_a] {
                    let sub_b = (p.dst_subspace as usize).min(9);
                    let gate = PortalGateStep {
                        center: p.center,
                        right: p.right,
                        up: p.up,
                        normal: p.normal,
                        hw: p.hw,
                        hh: p.hh,
                        bidirectional: p.bidirectional,
                        dst_subspace: p.dst_subspace,
                        src_occ_idx: p.src_occ_idx,
                        dst_occ_idx: p.dst_occ_idx,
                        xform: p.xform,
                    };
                    for v in &sub_vpls[sub_b] {
                        let vp = (p.inv_xform * v.pos.extend(1.0)).truncate();
                        let rel = vp - p.center;
                        if !p.bidirectional && rel.dot(p.normal) > 0.15 {
                            continue;
                        }
                        let cu = rel.dot(p.right).clamp(-p.hw, p.hw);
                        let cv = rel.dot(p.up).clamp(-p.hh, p.hh);
                        let closest_p = p.center + p.right * cu + p.up * cv;
                        if (vp - closest_p).length_squared() > 10.5 * 10.5 {
                            continue;
                        }
                        let vn = p.inv_xform.transform_vector3(v.normal).normalize_or_zero();
                        portal_vpls[sub_a].push(PortalBounceVpl {
                            vpl: BounceVpl {
                                ent_idx: v.ent_idx,
                                pos: vp,
                                normal: vn,
                                dir_rad: v.dir_rad,
                                sky_rad: v.sky_rad,
                                area: v.area,
                            },
                            gate,
                        });
                    }
                }
            }

            struct GiPatchUpdate {
                s_idx: usize,
                nx_ctrl: usize,
                ny_ctrl: usize,
                ctrl_dir: Vec<Vec3>,
                ctrl_sky: Vec<Vec3>,
                tex_dir: Option<Vec<Vec3>>,
                tex_sky: Option<Vec<Vec3>>,
            }

            let gi_updates: Vec<GiPatchUpdate> = target_indices
                .par_iter()
                .map_init(
                    || (vec![0u32; max_occ_len], 1u32),
                    |(visited, stamp_id), &s_idx| {
                    let surf = &surfaces[s_idx];
                    let s_sub = (surf.subspace as usize).min(9);
                    let ctx = match sub_ctxs[s_sub].as_ref() {
                        Some(c) => c,
                        None => return None,
                    };
                    let occ_entities = &ctx.occ_entities;
                    let static_grid = &ctx.static_grid;
                    let dense_grid = &ctx.dense_grid;
                    let occ_props = &ctx.occ_props;
                    let poly_occs = &ctx.poly_occs;

                    let u_vec = surf.c2 - surf.c1;
                    let v_vec = surf.c4 - surf.c1;
                    let u_len = u_vec.length();
                    let v_len = v_vec.length();
                    let is_floor = surf.key_floor.is_some();

                    let max_range = 10.5f32;
                    let max_range_sq = max_range * max_range;
                    let mut rel_vpls: Vec<(f32, &BounceVpl, Option<PortalGateStep>)> = Vec::new();
                    for vpl in &sub_vpls[s_sub] {
                        if vpl.ent_idx != usize::MAX && vpl.ent_idx == surf.ent_idx {
                            continue;
                        }
                        let cp = vpl.pos.clamp(surf.aabb_min, surf.aabb_max);
                        let d2 = (cp - vpl.pos).length_squared();
                        if d2 > max_range_sq {
                            continue;
                        }
                        if (cp - vpl.pos).dot(vpl.normal) <= -0.15 {
                            continue;
                        }
                        if (vpl.pos - cp).dot(surf.normal) <= -0.15 {
                            continue;
                        }
                        let energy = vpl.dir_rad.max_element() + vpl.sky_rad.max_element();
                        let score = energy / (d2 + 1.0);
                        rel_vpls.push((score, vpl, None));
                    }
                    for pv in &portal_vpls[s_sub] {
                        let vpl = &pv.vpl;
                        let cp = vpl.pos.clamp(surf.aabb_min, surf.aabb_max);
                        let d2 = (cp - vpl.pos).length_squared();
                        if d2 > max_range_sq {
                            continue;
                        }
                        if (cp - vpl.pos).dot(vpl.normal) <= -0.15 {
                            continue;
                        }
                        if (vpl.pos - cp).dot(surf.normal) <= -0.15 {
                            continue;
                        }
                        if !pv.gate.bidirectional && (cp - pv.gate.center).dot(pv.gate.normal) <= -0.05 {
                            continue;
                        }
                        let energy = vpl.dir_rad.max_element() + vpl.sky_rad.max_element();
                        let score = energy / (d2 + 1.0);
                        rel_vpls.push((score, vpl, Some(pv.gate)));
                    }
                    if rel_vpls.is_empty() {
                        return None;
                    }
                    if rel_vpls.len() > max_vpls_patch {
                        rel_vpls.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
                        rel_vpls.truncate(max_vpls_patch);
                    }

                    let mut gmn = surf.aabb_min;
                    let mut gmx = surf.aabb_max;
                    for &(_, vpl, g_opt) in &rel_vpls {
                        if g_opt.is_none() {
                            gmn = gmn.min(vpl.pos);
                            gmx = gmx.max(vpl.pos);
                        } else if let Some(g) = g_opt {
                            let ext = g.right.abs() * g.hw + g.up.abs() * g.hh;
                            gmn = gmn.min(g.center - ext);
                            gmx = gmx.max(g.center + ext);
                        }
                    }
                    gmn -= Vec3::splat(0.15);
                    gmx += Vec3::splat(0.15);

                    let scx = (gmn.x / CHUNK_SIZE).floor() as i32;
                    let scy = (gmn.y / CHUNK_SIZE).floor() as i32;
                    let scz = (gmn.z / CHUNK_SIZE).floor() as i32;
                    let ecx = (gmx.x / CHUNK_SIZE).floor() as i32;
                    let ecy = (gmx.y / CHUNK_SIZE).floor() as i32;
                    let ecz = (gmx.z / CHUNK_SIZE).floor() as i32;

                    let mut gi_occ = Vec::with_capacity(32);
                    for cx in scx..=ecx {
                        for cy in scy..=ecy {
                            for cz in scz..=ecz {
                                let slice = if dense_grid.built {
                                    let lx = cx - dense_grid.min_c[0];
                                    let ly = cy - dense_grid.min_c[1];
                                    let lz = cz - dense_grid.min_c[2];
                                    if lx < 0 || ly < 0 || lz < 0
                                        || lx as usize >= dense_grid.dims[0]
                                        || ly as usize >= dense_grid.dims[1]
                                        || lz as usize >= dense_grid.dims[2]
                                    {
                                        &[][..]
                                    } else {
                                        let ci = lz as usize * (dense_grid.dims[0] * dense_grid.dims[1])
                                            + ly as usize * dense_grid.dims[0]
                                            + lx as usize;
                                        let (off, len) = dense_grid.cells[ci];
                                        &dense_grid.indices[off as usize..(off + len) as usize]
                                    }
                                } else {
                                    static_grid.get_entities_in_chunk_subspace(surf.subspace, (cx, cy, cz))
                                };
                                    for &b_idx in slice {
                                        if b_idx == surf.ent_idx || gi_occ.contains(&b_idx) {
                                            continue;
                                        }
                                        let occ = &occ_props[b_idx];
                                        if occ.opacity < 0.005 && !occ.has_trans_tex {
                                            continue;
                                        }
                                        if occ.max.x >= gmn.x && occ.min.x <= gmx.x
                                            && occ.max.y >= gmn.y && occ.min.y <= gmx.y
                                            && occ.max.z >= gmn.z && occ.min.z <= gmx.z
                                        {
                                            gi_occ.push(b_idx);
                                        }
                                    }
                            }
                        }
                    }

                    let nx_ctrl = if is_floor { 4 } else { ((u_len / ctrl_step_m).ceil() as usize).clamp(2, ctrl_max_dim) };
                    let ny_ctrl = if is_floor { 4 } else { ((v_len / ctrl_step_m).ceil() as usize).clamp(2, ctrl_max_dim) };
                    let total_ctrl = nx_ctrl * ny_ctrl;
                    let mut ctrl_dir = vec![Vec3::ZERO; total_ctrl];
                    let mut ctrl_sky = vec![Vec3::ZERO; total_ctrl];
                    let mut ctrl_valid = vec![true; total_ctrl];

                    let (u_off, u_span) = if is_floor {
                        (0.0, 1.0)
                    } else if u_len > 0.08 {
                        let p = (0.03f32 / u_len).clamp(0.002, 0.08);
                        (p, 1.0 - 2.0 * p)
                    } else {
                        Self::surface_uv_pad(u_len, false)
                    };
                    let (v_off, v_span) = if is_floor {
                        (0.0, 1.0)
                    } else if v_len > 0.08 {
                        let p = (0.03f32 / v_len).clamp(0.002, 0.08);
                        (p, 1.0 - 2.0 * p)
                    } else {
                        Self::surface_uv_pad(v_len, false)
                    };

                    for cy in 0..ny_ctrl {
                        let raw_v = if ny_ctrl > 1 { cy as f32 / (ny_ctrl - 1) as f32 } else { 0.5 };
                        let vf = raw_v * v_span + v_off;
                        for cx in 0..nx_ctrl {
                            let raw_u = if nx_ctrl > 1 { cx as f32 / (nx_ctrl - 1) as f32 } else { 0.5 };
                            let uf = raw_u * u_span + u_off;
                            let world_p = surf.c1 + u_vec * uf + v_vec * vf;
                            let ro = world_p + surf.normal * 0.005;

                            let mut inside_solid = false;
                            let fallback_slice;
                            let check_cands: &[usize] = if dense_grid.built {
                                dense_grid.cell_slice(ro)
                            } else {
                                fallback_slice = static_grid.get_nearby_entities_in_subspace(surf.subspace, ro, 0);
                                &fallback_slice
                            };
                            for &c_idx in check_cands {
                                if c_idx == surf.ent_idx || c_idx >= occ_props.len() {
                                    continue;
                                }
                                let occ = &occ_props[c_idx];
                                if !occ.has_trans_tex
                                    && occ.opacity >= 0.98
                                    && point_inside_occ(ro, occ, poly_occs, 0.001)
                                {
                                    inside_solid = true;
                                    break;
                                }
                            }

                            let c_i = cy * nx_ctrl + cx;
                            if inside_solid {
                                ctrl_valid[c_i] = false;
                                continue;
                            }

                            let mut acc_dir = Vec3::ZERO;
                            let mut acc_sky = Vec3::ZERO;
                            let mut pt_vpls: Vec<(f32, &BounceVpl, Option<PortalGateStep>)> = Vec::new();
                            for &(_, vpl, g_opt) in &rel_vpls {
                                let d2 = (vpl.pos - world_p).length_squared();
                                if d2 > max_range_sq || d2 < 0.01 {
                                    continue;
                                }
                                let energy = vpl.dir_rad.max_element() + vpl.sky_rad.max_element();
                                pt_vpls.push((energy / (d2 + 1.0), vpl, g_opt));
                            }
                            if pt_vpls.len() > max_vpls_point {
                                pt_vpls.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
                                pt_vpls.truncate(max_vpls_point);
                            }

                            for &(_, vpl, g_opt) in &pt_vpls {
                                let to_v = vpl.pos - world_p;
                                let d2 = to_v.length_squared();
                                let dist = d2.sqrt();
                                let dir = to_v / dist;
                                let n_dot_surf = dir.dot(surf.normal);
                                let n_dot_vpl = (-dir).dot(vpl.normal);
                                if n_dot_surf <= 0.01 || n_dot_vpl <= 0.01 {
                                    continue;
                                }

                                let vis_col = if let Some(gate) = g_opt {
                                    let seg = vpl.pos - ro;
                                    let seg_len = seg.length();
                                    if seg_len <= 0.03 {
                                        Vec3::ZERO
                                    } else {
                                        let ray = Ray::new(ro, seg / seg_len);
                                        if let Some((t_p, hit_p, _)) = Self::intersect_ray_portal_plane(
                                            &ray,
                                            gate.center,
                                            gate.right,
                                            gate.up,
                                            gate.normal,
                                            gate.hw,
                                            gate.hh,
                                            gate.bidirectional,
                                        ) {
                                            if t_p > 0.0 && t_p < seg_len - 0.002 {
                                                let v_a = Self::trace_segment_in_ctx(
                                                    ctx,
                                                    ro,
                                                    hit_p,
                                                    surf.ent_idx,
                                                    gate.src_occ_idx,
                                                    0.002,
                                                    textures,
                                                    visited,
                                                    stamp_id,
                                                    true,
                                                );
                                                if v_a.length_squared() < 1e-4 {
                                                    Vec3::ZERO
                                                } else if let Some(ctx_b) = sub_ctxs[gate.dst_subspace as usize].as_ref() {
                                                    let next_dir = gate.xform.transform_vector3(ray.dir).normalize_or_zero();
                                                    let ro_b = (gate.xform * hit_p.extend(1.0)).truncate() + next_dir * 0.002;
                                                    let targ_b = (gate.xform * vpl.pos.extend(1.0)).truncate();
                                                    v_a * Self::trace_segment_in_ctx(
                                                        ctx_b,
                                                        ro_b,
                                                        targ_b,
                                                        gate.dst_occ_idx,
                                                        vpl.ent_idx,
                                                        0.01,
                                                        textures,
                                                        visited,
                                                        stamp_id,
                                                        true,
                                                    )
                                                } else {
                                                    v_a
                                                }
                                            } else {
                                                Vec3::ZERO
                                            }
                                        } else {
                                            Vec3::ZERO
                                        }
                                    }
                                } else {
                                    let seg = vpl.pos - ro;
                                    let seg_len = seg.length();
                                    let mut vis_c = Vec3::ONE;
                                    if seg_len > 0.03 && !gi_occ.is_empty() {
                                        let ray = Ray::new(ro, seg / seg_len);
                                        for &b_idx in &gi_occ {
                                            if b_idx == vpl.ent_idx {
                                                continue;
                                            }
                                            let occ = occ_props[b_idx];
                                            if occ.is_door {
                                                continue;
                                            }
                                            let mut bcol = occ.color;
                                            let mut op = occ.opacity;
                                            if !occ.is_portal && point_inside_occ(vpl.pos, &occ, poly_occs, -0.005) {
                                                continue;
                                            }
                                            if occ.is_portal {
                                                let portal_ray = Ray::new(ro - ray.dir * 0.004, ray.dir);
                                                if let Some((t_en, t_ex)) = ray_occ_t(&portal_ray, &occ, poly_occs, 0.003) {
                                                    if t_en < seg_len - 0.005 && t_ex > 0.0005 {
                                                        vis_c = Vec3::ZERO;
                                                        break;
                                                    }
                                                }
                                                continue;
                                            }
                                            if let Some((t_en, t_ex, hit_n)) =
                                                ray_occ_t_normal(&ray, &occ, poly_occs, 0.002)
                                            {
                                                let mut hits_occ = t_en > 0.001 && t_en < seg_len - 0.01;
                                                if !hits_occ && t_en <= 0.001 && t_ex > 0.008 && seg_len > 0.02 {
                                                    let probe_t = (t_ex.min(seg_len) * 0.5).min(0.025);
                                                    let mid_p = ro + ray.dir * probe_t;
                                                    if point_inside_occ(mid_p, &occ, poly_occs, -0.0005) {
                                                        hits_occ = true;
                                                    }
                                                }
                                                if hits_occ {
                                                    if op >= 0.98 && !occ.has_trans_tex {
                                                        vis_c = Vec3::ZERO;
                                                        break;
                                                    }
                                                    let path_len = (t_ex.min(seg_len - 0.008) - t_en.max(0.0)).max(0.0);
                                                    if occ.has_trans_tex {
                                                        let hit_pt = ray.origin + ray.dir * t_en.max(0.0);
                                                        let (tc, ta) = sample_occluder_face_rgba(&occ_entities[b_idx], hit_pt, hit_n, textures);
                                                        bcol = tc;
                                                        op = ta;
                                                    }
                                                    vis_c = apply_glass_filter_physical(vis_c, op, bcol, path_len);
                                                    if vis_c.length_squared() < 0.0001 {
                                                        vis_c = Vec3::ZERO;
                                                        break;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    vis_c
                                };

                                if vis_col.length_squared() <= 0.0001 {
                                    continue;
                                }
                                let ff = (n_dot_surf * n_dot_vpl) / (std::f32::consts::PI * d2 + vpl.area.max(0.25));
                                acc_dir += vis_col * vpl.dir_rad * (ff * bounce_dir_gain);
                                acc_sky += vis_col * vpl.sky_rad * (ff * bounce_sky_gain);
                            }

                            ctrl_dir[c_i] = acc_dir;
                            ctrl_sky[c_i] = acc_sky;
                        }
                    }

                    // Заполняем невалидные угловые точки минимумом от валидных соседей (исключает утечку через стены)
                    for _ in 0..2 {
                        let prev_d = ctrl_dir.clone();
                        let prev_s = ctrl_sky.clone();
                        let prev_v = ctrl_valid.clone();
                        for cy in 0..ny_ctrl {
                            for cx in 0..nx_ctrl {
                                let idx = cy * nx_ctrl + cx;
                                if prev_v[idx] {
                                    continue;
                                }
                                let mut found = false;
                                let mut min_d = Vec3::splat(f32::INFINITY);
                                let mut min_s = Vec3::splat(f32::INFINITY);
                                for dy in -1i32..=1 {
                                    for dx in -1i32..=1 {
                                        let nx = cx as i32 + dx;
                                        let ny = cy as i32 + dy;
                                        if nx >= 0 && nx < nx_ctrl as i32 && ny >= 0 && ny < ny_ctrl as i32 {
                                            let nidx = ny as usize * nx_ctrl + nx as usize;
                                            if prev_v[nidx] {
                                                found = true;
                                                min_d = min_d.min(prev_d[nidx]);
                                                min_s = min_s.min(prev_s[nidx]);
                                            }
                                        }
                                    }
                                }
                                if found {
                                    ctrl_dir[idx] = min_d;
                                    ctrl_sky[idx] = min_s;
                                    ctrl_valid[idx] = true;
                                }
                            }
                        }
                    }

                    let barrier_occ = Self::collect_barrier_occluders(
                        surf,
                        static_grid,
                        dense_grid,
                        occ_props,
                    );
                    let (tex_dir, tex_sky) = if !barrier_occ.is_empty() {
                        let iw = surf.rect.inner_w as usize;
                        let ih = surf.rect.inner_h as usize;
                        let mut td = Vec::with_capacity(iw * ih);
                        let mut ts = Vec::with_capacity(iw * ih);
                        let mut ctrl_pos = Vec::with_capacity(total_ctrl);
                        for cy in 0..ny_ctrl {
                            let raw_v = if ny_ctrl > 1 { cy as f32 / (ny_ctrl - 1) as f32 } else { 0.5 };
                            let vf = raw_v * v_span + v_off;
                            for cx in 0..nx_ctrl {
                                let raw_u = if nx_ctrl > 1 { cx as f32 / (nx_ctrl - 1) as f32 } else { 0.5 };
                                let uf = raw_u * u_span + u_off;
                                ctrl_pos.push(surf.c1 + u_vec * uf + v_vec * vf + surf.normal * 0.005);
                            }
                        }
                        let (tu_off, tu_span) = Self::surface_uv_pad(u_len, is_floor);
                        let (tv_off, tv_span) = Self::surface_uv_pad(v_len, is_floor);
                        for iy in 0..ih {
                            let raw_v = if ih > 1 { iy as f32 / (ih - 1) as f32 } else { 0.5 };
                            let tvf = raw_v * tv_span + tv_off;
                            let vf_norm = ((tvf - v_off) / v_span.max(1e-4)).clamp(0.0, 1.0);
                            let fy = vf_norm * (ny_ctrl - 1) as f32;
                            let y0 = (fy.floor() as usize).min(ny_ctrl - 1);
                            let y1 = (y0 + 1).min(ny_ctrl - 1);
                            let ty = fy - y0 as f32;
                            for ix in 0..iw {
                                let raw_u = if iw > 1 { ix as f32 / (iw - 1) as f32 } else { 0.5 };
                                let tuf = raw_u * tu_span + tu_off;
                                let uf_norm = ((tuf - u_off) / u_span.max(1e-4)).clamp(0.0, 1.0);
                                let fx = uf_norm * (nx_ctrl - 1) as f32;
                                let x0 = (fx.floor() as usize).min(nx_ctrl - 1);
                                let x1 = (x0 + 1).min(nx_ctrl - 1);
                                let tx = fx - x0 as f32;

                                let t_wp = surf.c1 + u_vec * tuf + v_vec * tvf + surf.normal * 0.005;
                                let c_idxs = [
                                    y0 * nx_ctrl + x0,
                                    y0 * nx_ctrl + x1,
                                    y1 * nx_ctrl + x0,
                                    y1 * nx_ctrl + x1,
                                ];
                                let c_ws = [
                                    (1.0 - tx) * (1.0 - ty),
                                    tx * (1.0 - ty),
                                    (1.0 - tx) * ty,
                                    tx * ty,
                                ];
                                let mut sum_d = Vec3::ZERO;
                                let mut sum_s = Vec3::ZERO;
                                let mut w_tot = 0.0f32;
                                let mut min_d = Vec3::splat(f32::INFINITY);
                                let mut min_s = Vec3::splat(f32::INFINITY);
                                for k in 0..4 {
                                    let ci = c_idxs[k];
                                    min_d = min_d.min(ctrl_dir[ci]);
                                    min_s = min_s.min(ctrl_sky[ci]);
                                }
                                let inside_barrier = barrier_occ.iter().any(|&b_idx| {
                                    point_inside_occ(t_wp, &occ_props[b_idx], poly_occs, -0.001)
                                });
                                if !inside_barrier {
                                    for k in 0..4 {
                                        let ci = c_idxs[k];
                                        if !Self::check_barrier_list(t_wp, ctrl_pos[ci], &barrier_occ, occ_props, poly_occs) {
                                            let w = c_ws[k];
                                            sum_d += ctrl_dir[ci] * w;
                                            sum_s += ctrl_sky[ci] * w;
                                            w_tot += w;
                                        }
                                    }
                                }
                                if w_tot > 1e-4 {
                                    td.push(sum_d / w_tot);
                                    ts.push(sum_s / w_tot);
                                } else {
                                    td.push(min_d);
                                    ts.push(min_s);
                                }
                            }
                        }
                        (Some(td), Some(ts))
                    } else {
                        (None, None)
                    };

                    Some(GiPatchUpdate {
                        s_idx,
                        nx_ctrl,
                        ny_ctrl,
                        ctrl_dir,
                        ctrl_sky,
                        tex_dir,
                        tex_sky,
                    })
                })
                .filter_map(|x| x)
                .collect();

            if bounce + 1 < num_bounces {
                prev_direct.fill(0.0);
                prev_sky.fill(0);
            }

            for upd in gi_updates {
                let surf = &surfaces[upd.s_idx];
                let l_base = surf.rect.layer as usize * layer_floats;
                let ax = surf.rect.ax as usize;
                let ay = surf.rect.ay as usize;
                let iw = surf.rect.inner_w as usize;
                let ih = surf.rect.inner_h as usize;

                for iy in 0..ih {
                    let fv = if ih > 1 { iy as f32 / (ih - 1) as f32 } else { 0.5 };
                    let fy = fv * (upd.ny_ctrl - 1) as f32;
                    let y0 = (fy.floor() as usize).min(upd.ny_ctrl - 1);
                    let y1 = (y0 + 1).min(upd.ny_ctrl - 1);
                    let ty = fy - y0 as f32;

                    for ix in 0..iw {
                        let (gi_d, gi_s) = if let (Some(td), Some(ts)) = (&upd.tex_dir, &upd.tex_sky) {
                            let li = iy * iw + ix;
                            (td[li], ts[li])
                        } else {
                            let fu = if iw > 1 { ix as f32 / (iw - 1) as f32 } else { 0.5 };
                            let fx = fu * (upd.nx_ctrl - 1) as f32;
                            let x0 = (fx.floor() as usize).min(upd.nx_ctrl - 1);
                            let x1 = (x0 + 1).min(upd.nx_ctrl - 1);
                            let tx = fx - x0 as f32;

                            let d00 = upd.ctrl_dir[y0 * upd.nx_ctrl + x0];
                            let d10 = upd.ctrl_dir[y0 * upd.nx_ctrl + x1];
                            let d01 = upd.ctrl_dir[y1 * upd.nx_ctrl + x0];
                            let d11 = upd.ctrl_dir[y1 * upd.nx_ctrl + x1];
                            let gd = d00.lerp(d10, tx).lerp(d01.lerp(d11, tx), ty);

                            let s00 = upd.ctrl_sky[y0 * upd.nx_ctrl + x0];
                            let s10 = upd.ctrl_sky[y0 * upd.nx_ctrl + x1];
                            let s01 = upd.ctrl_sky[y1 * upd.nx_ctrl + x0];
                            let s11 = upd.ctrl_sky[y1 * upd.nx_ctrl + x1];
                            let gs = s00.lerp(s10, tx).lerp(s01.lerp(s11, tx), ty);
                            (gd, gs)
                        };

                        let idx = l_base + ((ay + 1 + iy) * aw + (ax + 1 + ix)) * 4;
                        let ao = direct_rgba[idx + 3];
                        let add_dx = gi_d.x * ao;
                        let add_dy = gi_d.y * ao;
                        let add_dz = gi_d.z * ao;
                        direct_rgba[idx] += add_dx;
                        direct_rgba[idx + 1] += add_dy;
                        direct_rgba[idx + 2] += add_dz;

                        let add_sx = (gi_s.x * ao * 255.0).clamp(0.0, 255.0);
                        let add_sy = (gi_s.y * ao * 255.0).clamp(0.0, 255.0);
                        let add_sz = (gi_s.z * ao * 255.0).clamp(0.0, 255.0);

                        sky_rgba[idx] = (sky_rgba[idx] as f32 + add_sx).clamp(0.0, 255.0) as u8;
                        sky_rgba[idx + 1] = (sky_rgba[idx + 1] as f32 + add_sy).clamp(0.0, 255.0) as u8;
                        sky_rgba[idx + 2] = (sky_rgba[idx + 2] as f32 + add_sz).clamp(0.0, 255.0) as u8;

                        if bounce + 1 < num_bounces {
                            prev_direct[idx] = add_dx;
                            prev_direct[idx + 1] = add_dy;
                            prev_direct[idx + 2] = add_dz;
                            prev_sky[idx] = add_sx as u8;
                            prev_sky[idx + 1] = add_sy as u8;
                            prev_sky[idx + 2] = add_sz as u8;
                        }
                    }
                }
            }
        }
    }

    fn post_gi_barrier_clamp(
        surfaces: &[BakeSurface],
        static_grid: &SpatialGrid,
        dense_grid: &DenseOccGrid,
        occ_props: &[OccProp],
        poly_occs: &[PolyOccData],
        direct_rgba: &mut [f32],
        sky_rgba: &mut [u8],
        surface_filter: Option<&[usize]>,
    ) {
        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let layer_floats = aw * aw * 4;
        let target_indices: Vec<usize> = match surface_filter {
            Some(list) => list.to_vec(),
            None => (0..surfaces.len()).collect(),
        };

        struct ClampedPatch {
            rect: LightmapRect,
            direct: Vec<[f32; 4]>,
            sky: Vec<[u8; 4]>,
        }

        let clamped: Vec<ClampedPatch> = target_indices
            .par_iter()
            .filter_map(|&s_idx| {
                let surf = &surfaces[s_idx];
                if surf.key_floor.is_some() {
                    return None;
                }
                let iw = surf.rect.inner_w as usize;
                let ih = surf.rect.inner_h as usize;
                if iw < 2 || ih < 2 {
                    return None;
                }
                let barrier_occ = Self::collect_barrier_occluders(surf, static_grid, dense_grid, occ_props);
                if barrier_occ.is_empty() {
                    return None;
                }

                let l_base = surf.rect.layer as usize * layer_floats;
                let ax = surf.rect.ax as usize;
                let ay = surf.rect.ay as usize;
                let mut tex_direct = vec![[0.0f32; 4]; iw * ih];
                let mut tex_sky = vec![[0u8; 4]; iw * ih];
                for iy in 0..ih {
                    for ix in 0..iw {
                        let dst_i = l_base + ((ay + 1 + iy) * aw + (ax + 1 + ix)) * 4;
                        let loc = iy * iw + ix;
                        tex_direct[loc].copy_from_slice(&direct_rgba[dst_i..dst_i + 4]);
                        tex_sky[loc].copy_from_slice(&sky_rgba[dst_i..dst_i + 4]);
                    }
                }

                Self::apply_thin_barrier_clamp(
                    surf,
                    iw,
                    ih,
                    None,
                    &barrier_occ,
                    occ_props,
                    poly_occs,
                    &mut tex_direct,
                    &mut tex_sky,
                );
                Some(ClampedPatch {
                    rect: surf.rect,
                    direct: tex_direct,
                    sky: tex_sky,
                })
            })
            .collect();

        for p in clamped {
            let l_base = p.rect.layer as usize * layer_floats;
            let ax = p.rect.ax as usize;
            let ay = p.rect.ay as usize;
            let iw = p.rect.inner_w as usize;
            let ih = p.rect.inner_h as usize;
            for iy in 0..ih {
                for ix in 0..iw {
                    let src_i = iy * iw + ix;
                    let dst_i = l_base + ((ay + 1 + iy) * aw + (ax + 1 + ix)) * 4;
                    direct_rgba[dst_i..dst_i + 4].copy_from_slice(&p.direct[src_i]);
                    sky_rgba[dst_i..dst_i + 4].copy_from_slice(&p.sky[src_i]);
                }
            }
        }
    }

    fn stitch_coplanar_entity_seams(
        surfaces: &[BakeSurface],
        direct_rgba: &mut [f32],
        sky_rgba: &mut [u8],
    ) {
        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let layer_floats = aw * aw * 4;
        let n_surfs = surfaces.len();

        let sample_edge_avg = |surf: &BakeSurface,
                               is_u_edge: bool,
                               edge_end: bool,
                               t: f32,
                               direct: &[f32],
                               sky: &[u8]|
         -> ([f32; 4], [u8; 4]) {
            let iw = surf.rect.inner_w as usize;
            let ih = surf.rect.inner_h as usize;
            let l_base = surf.rect.layer as usize * layer_floats;
            let ax = surf.rect.ax as usize;
            let ay = surf.rect.ay as usize;
            let (ix, iy) = if is_u_edge {
                let x = if edge_end { iw.saturating_sub(1) } else { 0 };
                let y = (t.clamp(0.0, 1.0) * (ih.saturating_sub(1)) as f32).round() as usize;
                (x, y.min(ih.saturating_sub(1)))
            } else {
                let y = if edge_end { ih.saturating_sub(1) } else { 0 };
                let x = (t.clamp(0.0, 1.0) * (iw.saturating_sub(1)) as f32).round() as usize;
                (x.min(iw.saturating_sub(1)), y)
            };
            let idx = l_base + ((ay + 1 + iy) * aw + (ax + 1 + ix)) * 4;
            (
                [direct[idx], direct[idx + 1], direct[idx + 2], direct[idx + 3]],
                [sky[idx], sky[idx + 1], sky[idx + 2], sky[idx + 3]],
            )
        };

        let write_edge_val = |surf: &BakeSurface,
                              is_u_edge: bool,
                              edge_end: bool,
                              t: f32,
                              d_val: [f32; 3],
                              s_val: [u8; 4],
                              direct: &mut [f32],
                              sky: &mut [u8]| {
            let iw = surf.rect.inner_w as usize;
            let ih = surf.rect.inner_h as usize;
            let l_base = surf.rect.layer as usize * layer_floats;
            let ax = surf.rect.ax as usize;
            let ay = surf.rect.ay as usize;
            let (ix, iy) = if is_u_edge {
                let x = if edge_end { iw.saturating_sub(1) } else { 0 };
                let y = (t.clamp(0.0, 1.0) * (ih.saturating_sub(1)) as f32).round() as usize;
                (x, y.min(ih.saturating_sub(1)))
            } else {
                let y = if edge_end { ih.saturating_sub(1) } else { 0 };
                let x = (t.clamp(0.0, 1.0) * (iw.saturating_sub(1)) as f32).round() as usize;
                (x.min(iw.saturating_sub(1)), y)
            };
            let idx = l_base + ((ay + 1 + iy) * aw + (ax + 1 + ix)) * 4;
            direct[idx] = d_val[0];
            direct[idx + 1] = d_val[1];
            direct[idx + 2] = d_val[2];
            sky[idx] = s_val[0];
            sky[idx + 1] = s_val[1];
            sky[idx + 2] = s_val[2];
            sky[idx + 3] = s_val[3];
        };

        let mut seam_writes: Vec<(usize, bool, bool, f32, [f32; 3], [u8; 4])> = Vec::new();
        for i in 0..n_surfs {
            let sa = &surfaces[i];
            if sa.key_ent.is_none() || sa.poly_uv01.is_some() {
                continue;
            }
            for j in (i + 1)..n_surfs {
                let sb = &surfaces[j];
                if sb.key_ent.is_none() || sb.poly_uv01.is_some() || sa.subspace != sb.subspace {
                    continue;
                }
                if sa.aabb_max.x < sb.aabb_min.x - 0.03
                    || sa.aabb_min.x > sb.aabb_max.x + 0.03
                    || sa.aabb_max.y < sb.aabb_min.y - 0.03
                    || sa.aabb_min.y > sb.aabb_max.y + 0.03
                    || sa.aabb_max.z < sb.aabb_min.z - 0.03
                    || sa.aabb_min.z > sb.aabb_max.z + 0.03
                {
                    continue;
                }
                if sa.normal.dot(sb.normal) <= 0.999 {
                    continue;
                }
                if (sb.c1 - sa.c1).dot(sa.normal).abs() > 0.008 {
                    continue;
                }

                let ua = sa.c2 - sa.c1;
                let va = sa.c4 - sa.c1;
                let ub = sb.c2 - sb.c1;
                let vb = sb.c4 - sb.c1;

                let edges_a = [
                    (true, false, sa.c1, sa.c4, va),
                    (true, true, sa.c2, sa.c2 + va, va),
                    (false, false, sa.c1, sa.c2, ua),
                    (false, true, sa.c4, sa.c4 + ua, ua),
                ];
                let edges_b = [
                    (true, false, sb.c1, sb.c4, vb),
                    (true, true, sb.c2, sb.c2 + vb, vb),
                    (false, false, sb.c1, sb.c2, ub),
                    (false, true, sb.c4, sb.c4 + ub, ub),
                ];

                for &(a_is_u, a_end, a0, _a1, a_dir) in &edges_a {
                    let a_len = a_dir.length();
                    if a_len < 0.02 {
                        continue;
                    }
                    let a_unit = a_dir / a_len;
                    let a_perp = a_unit.cross(sa.normal).normalize_or_zero();
                    for &(b_is_u, b_end, b0, _b1, b_dir) in &edges_b {
                        let b_len = b_dir.length();
                        if b_len < 0.02 {
                            continue;
                        }
                        let b_unit = b_dir / b_len;
                        if a_unit.dot(b_unit).abs() < 0.995 {
                            continue;
                        }
                        if (b0 - a0).dot(a_perp).abs() > 0.012 {
                            continue;
                        }
                        let tb0 = (b0 - a0).dot(a_unit);
                        let tb1 = (b0 + b_dir - a0).dot(a_unit);
                        let o0 = tb0.min(tb1).max(0.0);
                        let o1 = tb0.max(tb1).min(a_len);
                        if o1 - o0 <= 0.02 {
                            continue;
                        }
                        let steps = (((o1 - o0) * 24.0).ceil() as usize).clamp(2, 256);
                        for s_k in 0..=steps {
                            let frac = s_k as f32 / steps as f32;
                            let wp = a0 + a_unit * (o0 + (o1 - o0) * frac);
                            let ta = ((wp - a0).dot(a_unit) / a_len).clamp(0.0, 1.0);
                            let tb = ((wp - b0).dot(b_unit) / b_len).clamp(0.0, 1.0);
                            let (da, sa_px) = sample_edge_avg(sa, a_is_u, a_end, ta, direct_rgba, sky_rgba);
                            let (db, sb_px) = sample_edge_avg(sb, b_is_u, b_end, tb, direct_rgba, sky_rgba);
                            let avg_d = [
                                (da[0] + db[0]) * 0.5,
                                (da[1] + db[1]) * 0.5,
                                (da[2] + db[2]) * 0.5,
                            ];
                            let avg_s = [
                                ((sa_px[0] as u16 + sb_px[0] as u16) / 2) as u8,
                                ((sa_px[1] as u16 + sb_px[1] as u16) / 2) as u8,
                                ((sa_px[2] as u16 + sb_px[2] as u16) / 2) as u8,
                                ((sa_px[3] as u16 + sb_px[3] as u16) / 2) as u8,
                            ];
                            seam_writes.push((i, a_is_u, a_end, ta, avg_d, avg_s));
                            seam_writes.push((j, b_is_u, b_end, tb, avg_d, avg_s));
                        }
                    }
                }
            }
        }
        for (s_idx, is_u, end, t, d_val, s_val) in seam_writes {
            write_edge_val(&surfaces[s_idx], is_u, end, t, d_val, s_val, direct_rgba, sky_rgba);
        }
    }

    fn stitch_floor_seams_and_borders(
        surfaces: &[BakeSurface],
        floor_rects_by_subspace: &[HashMap<(i32, i32), LightmapRect>; 10],
        direct_rgba: &mut [f32],
        sky_rgba: &mut [u8],
    ) {
        Self::stitch_coplanar_entity_seams(surfaces, direct_rgba, sky_rgba);
        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let layer_floats = aw * aw * 4;

        for floor_rects in floor_rects_by_subspace {
            if floor_rects.is_empty() {
                continue;
            }
            let mut floor_coords: Vec<(i32, i32)> = floor_rects.keys().copied().collect();
            floor_coords.sort_unstable();

            for &(cx, cz) in &floor_coords {
                let rect_a = floor_rects[&(cx, cz)];
                let base_a = rect_a.layer as usize * layer_floats;
                let ax_a = rect_a.ax as usize;
                let ay_a = rect_a.ay as usize;
                let iw_a = rect_a.inner_w as usize;
                let ih_a = rect_a.inner_h as usize;

                if let Some(&rect_b) = floor_rects.get(&(cx + 1, cz)) {
                    let base_b = rect_b.layer as usize * layer_floats;
                    let ax_b = rect_b.ax as usize;
                    let ay_b = rect_b.ay as usize;
                    let ih_b = rect_b.inner_h as usize;
                    if ih_a == ih_b {
                        for iy in 0..ih_a {
                            let ia = base_a + ((ay_a + 1 + iy) * aw + (ax_a + iw_a)) * 4;
                            let ib = base_b + ((ay_b + 1 + iy) * aw + (ax_b + 1)) * 4;
                            for c in 0..4 {
                                let avg_d = (direct_rgba[ia + c] + direct_rgba[ib + c]) * 0.5;
                                direct_rgba[ia + c] = avg_d;
                                direct_rgba[ib + c] = avg_d;
                                let avg_s = ((sky_rgba[ia + c] as u16 + sky_rgba[ib + c] as u16) / 2) as u8;
                                sky_rgba[ia + c] = avg_s;
                                sky_rgba[ib + c] = avg_s;
                            }
                        }
                    } else if ih_a > ih_b {
                        for iy_b in 0..ih_b {
                            let iy_a = ((iy_b as f32 / (ih_b - 1).max(1) as f32) * (ih_a - 1) as f32).round() as usize;
                            let ia = base_a + ((ay_a + 1 + iy_a) * aw + (ax_a + iw_a)) * 4;
                            let ib = base_b + ((ay_b + 1 + iy_b) * aw + (ax_b + 1)) * 4;
                            for c in 0..4 {
                                direct_rgba[ib + c] = direct_rgba[ia + c];
                                sky_rgba[ib + c] = sky_rgba[ia + c];
                            }
                        }
                    } else {
                        for iy_a in 0..ih_a {
                            let iy_b = ((iy_a as f32 / (ih_a - 1).max(1) as f32) * (ih_b - 1) as f32).round() as usize;
                            let ia = base_a + ((ay_a + 1 + iy_a) * aw + (ax_a + iw_a)) * 4;
                            let ib = base_b + ((ay_b + 1 + iy_b) * aw + (ax_b + 1)) * 4;
                            for c in 0..4 {
                                direct_rgba[ia + c] = direct_rgba[ib + c];
                                sky_rgba[ia + c] = sky_rgba[ib + c];
                            }
                        }
                    }
                }

                if let Some(&rect_b) = floor_rects.get(&(cx, cz + 1)) {
                    let base_b = rect_b.layer as usize * layer_floats;
                    let ax_b = rect_b.ax as usize;
                    let ay_b = rect_b.ay as usize;
                    let iw_b = rect_b.inner_w as usize;
                    let ih_b = rect_b.inner_h as usize;
                    if iw_a == iw_b {
                        for ix in 0..iw_a {
                            let ia = base_a + ((ay_a + 1) * aw + (ax_a + 1 + ix)) * 4;
                            let ib = base_b + ((ay_b + ih_b) * aw + (ax_b + 1 + ix)) * 4;
                            for c in 0..4 {
                                let avg_d = (direct_rgba[ia + c] + direct_rgba[ib + c]) * 0.5;
                                direct_rgba[ia + c] = avg_d;
                                direct_rgba[ib + c] = avg_d;
                                let avg_s = ((sky_rgba[ia + c] as u16 + sky_rgba[ib + c] as u16) / 2) as u8;
                                sky_rgba[ia + c] = avg_s;
                                sky_rgba[ib + c] = avg_s;
                            }
                        }
                    } else if iw_a > iw_b {
                        for ix_b in 0..iw_b {
                            let ix_a = ((ix_b as f32 / (iw_b - 1).max(1) as f32) * (iw_a - 1) as f32).round() as usize;
                            let ia = base_a + ((ay_a + 1) * aw + (ax_a + 1 + ix_a)) * 4;
                            let ib = base_b + ((ay_b + ih_b) * aw + (ax_b + 1 + ix_b)) * 4;
                            for c in 0..4 {
                                direct_rgba[ib + c] = direct_rgba[ia + c];
                                sky_rgba[ib + c] = sky_rgba[ia + c];
                            }
                        }
                    } else {
                        for ix_a in 0..iw_a {
                            let ix_b = ((ix_a as f32 / (iw_a - 1).max(1) as f32) * (iw_b - 1) as f32).round() as usize;
                            let ia = base_a + ((ay_a + 1) * aw + (ax_a + 1 + ix_a)) * 4;
                            let ib = base_b + ((ay_b + ih_b) * aw + (ax_b + 1 + ix_b)) * 4;
                            for c in 0..4 {
                                direct_rgba[ia + c] = direct_rgba[ib + c];
                                sky_rgba[ia + c] = sky_rgba[ib + c];
                            }
                        }
                    }
                }
            }
        }

        // 2. Обновляем 1px clamp-бордюры вокруг каждого патча
        for surf in surfaces {
            let l_base = surf.rect.layer as usize * layer_floats;
            let ax = surf.rect.ax as usize;
            let ay = surf.rect.ay as usize;
            let iw = surf.rect.inner_w as usize;
            let ih = surf.rect.inner_h as usize;

            for iy in 0..ih {
                let row_y = ay + 1 + iy;
                let left_src = l_base + (row_y * aw + (ax + 1)) * 4;
                let left_dst = l_base + (row_y * aw + ax) * 4;
                direct_rgba.copy_within(left_src..left_src + 4, left_dst);
                sky_rgba.copy_within(left_src..left_src + 4, left_dst);

                let right_src = l_base + (row_y * aw + (ax + iw)) * 4;
                let right_dst = l_base + (row_y * aw + (ax + iw + 1)) * 4;
                direct_rgba.copy_within(right_src..right_src + 4, right_dst);
                sky_rgba.copy_within(right_src..right_src + 4, right_dst);
            }

            let span = (iw + 2) * 4;
            let top_src = l_base + ((ay + 1) * aw + ax) * 4;
            let top_dst = l_base + (ay * aw + ax) * 4;
            direct_rgba.copy_within(top_src..top_src + span, top_dst);
            sky_rgba.copy_within(top_src..top_src + span, top_dst);

            let bot_src = l_base + ((ay + ih) * aw + ax) * 4;
            let bot_dst = l_base + ((ay + ih + 1) * aw + ax) * 4;
            direct_rgba.copy_within(bot_src..bot_src + span, bot_dst);
            sky_rgba.copy_within(bot_src..bot_src + span, bot_dst);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bake_surface_patch_texels(
        surf: &BakeSurface,
        ctx: &SubspaceBakeCtx,
        sub_ctxs: &[Option<SubspaceBakeCtx>; 10],
        sub_portals: &[Vec<BakePortal>; 10],
        sub_portal_lights: &[Vec<PortalAreaLight>; 10],
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        visited: &mut [u32],
        stamp_id: &mut u32,
        texel_occ: &mut Vec<usize>,
        hemi_dirs: &[Vec3],
        hemi_dirs_far: &[Vec3],
        n_area_rays: usize,
        smooth_passes: usize,
        use_bayer: bool,
        use_stained_glass: bool,
    ) -> (Vec<[f32; 4]>, Vec<[u8; 4]>) {
        let iw = surf.rect.inner_w as usize;
        let ih = surf.rect.inner_h as usize;
        let mut tex_direct = vec![[0.0f32; 4]; iw * ih];
        let mut tex_sky = vec![[0u8; 4]; iw * ih];
        let surf_sub_i = (surf.subspace as usize).min(9);

        let mut valid_mask_raw = vec![true; iw * ih];
        let mut outside_poly_mask = vec![false; iw * ih];
        let mut any_invalid = false;

        let relevant_lights: Vec<AreaLightFace> = ctx
            .static_lights
            .iter()
            .filter(|l| {
                if l.ent_idx == surf.ent_idx {
                    return false;
                }
                let cp = l.center.clamp(surf.aabb_min, surf.aabb_max);
                let cp_l = cp.clamp(l.aabb_min, l.aabb_max);
                let d2 = (cp - cp_l).length_squared();
                if d2 > l.range_sq {
                    return false;
                }
                let max_d_surf = (l.center - cp).dot(surf.normal)
                    + l.half_u * l.u_dir.dot(surf.normal).abs()
                    + l.half_v * l.v_dir.dot(surf.normal).abs();
                max_d_surf > -0.2
            })
            .cloned()
            .collect();

        let relevant_portal_lights: Vec<&PortalAreaLight> = sub_portal_lights[surf_sub_i]
            .iter()
            .filter(|pl| {
                let l = &pl.light;
                let cp = l.center.clamp(surf.aabb_min, surf.aabb_max);
                let cp_l = cp.clamp(l.aabb_min, l.aabb_max);
                if (cp - cp_l).length_squared() > l.range_sq {
                    return false;
                }
                let max_d_surf = (l.center - cp).dot(surf.normal)
                    + l.half_u * l.u_dir.dot(surf.normal).abs()
                    + l.half_v * l.v_dir.dot(surf.normal).abs();
                if max_d_surf <= -0.2 {
                    return false;
                }
                if let Some(gate0) = pl.gates[0] {
                    if !gate0.bidirectional {
                        let max_d_gate = (cp - gate0.center).dot(gate0.normal)
                            + (surf.aabb_max.x - surf.aabb_min.x) * 0.5 * gate0.normal.x.abs()
                            + (surf.aabb_max.y - surf.aabb_min.y) * 0.5 * gate0.normal.y.abs()
                            + (surf.aabb_max.z - surf.aabb_min.z) * 0.5 * gate0.normal.z.abs();
                        if max_d_gate <= -0.05 {
                            return false;
                        }
                    }
                }
                true
            })
            .collect();

        let surf_occ_opt = Self::collect_surf_light_occluders(
            surf,
            &relevant_lights,
            &ctx.static_grid,
            &ctx.dense_grid,
            &ctx.occ_props,
        );

        let is_floor_patch = surf.key_floor.is_some();
        let patch_ao = surf.is_near_geometry;
        let patch_hemi: &[Vec3] = if surf.is_near_geometry {
            hemi_dirs
        } else {
            hemi_dirs_far
        };
        let patch_rays = if surf.is_near_geometry {
            n_area_rays
        } else {
            n_area_rays.min(4)
        };
        let (u_off, u_span) = Self::surface_uv_pad((surf.c2 - surf.c1).length(), is_floor_patch);
        let (v_off, v_span) = Self::surface_uv_pad((surf.c4 - surf.c1).length(), is_floor_patch);
        let floor_base = surf.key_floor.map(|(_, cx, cz)| {
            (
                (cx.wrapping_mul(iw as i32)) as u32,
                (cz.wrapping_mul(ih as i32)) as u32,
            )
        });

        let poly_centroid = surf.poly_uv01.as_ref().and_then(|p| {
            if p.is_empty() {
                None
            } else {
                Some(p.iter().copied().sum::<Vec2>() / p.len() as f32)
            }
        });
        let centroid_ij = poly_centroid.map(|c| {
            let cx = ((c.x - u_off) / u_span.max(1e-4) * (iw.saturating_sub(1)) as f32)
                .round()
                .clamp(0.0, iw.saturating_sub(1) as f32) as usize;
            let cy = ((c.y - v_off) / v_span.max(1e-4) * (ih.saturating_sub(1)) as f32)
                .round()
                .clamp(0.0, ih.saturating_sub(1) as f32) as usize;
            (cx, cy)
        });
        let pad_poly = 0.75 / (iw.min(ih) as f32).max(1.0);

        for iy in 0..ih {
            let raw_v = if ih > 1 {
                iy as f32 / (ih - 1) as f32
            } else {
                0.5
            };
            let vf = raw_v * v_span + v_off;
            for ix in 0..iw {
                let raw_u = if iw > 1 {
                    ix as f32 / (iw - 1) as f32
                } else {
                    0.5
                };
                let uf = raw_u * u_span + u_off;

                let (eval_u, eval_v) = if let (Some(poly01), Some(cent)) = (&surf.poly_uv01, poly_centroid) {
                    let pt = Vec2::new(uf, vf);
                    let is_cent_cell = centroid_ij == Some((ix, iy));
                    if !is_cent_cell && !point_in_convex_polygon_2d(pt, poly01, pad_poly) {
                        let idx = iy * iw + ix;
                        valid_mask_raw[idx] = false;
                        outside_poly_mask[idx] = true;
                        any_invalid = true;
                        continue;
                    }
                    let clamped = closest_point_on_convex_poly_2d(pt, poly01, cent);
                    (clamped.x, clamped.y)
                } else {
                    (uf, vf)
                };

                let texel_ij = match floor_base {
                    Some((bx, bz)) => (bx.wrapping_add(ix as u32), bz.wrapping_add(iy as u32)),
                    None => (ix as u32, iy as u32),
                };
                if let Some((d_val, s_val)) = Self::evaluate_surface_texel(
                    surf,
                    eval_u,
                    eval_v,
                    texel_ij,
                    &ctx.occ_entities,
                    &ctx.static_grid,
                    &ctx.dense_grid,
                    &ctx.occ_props,
                    &ctx.poly_occs,
                    &relevant_lights,
                    &relevant_portal_lights,
                    sub_ctxs,
                    sub_portals,
                    surf_occ_opt.as_deref(),
                    patch_ao,
                    textures,
                    visited,
                    stamp_id,
                    texel_occ,
                    patch_hemi,
                    patch_rays,
                    use_bayer,
                    use_stained_glass,
                ) {
                    let idx = iy * iw + ix;
                    tex_direct[idx] = d_val;
                    tex_sky[idx] = s_val;
                } else {
                    valid_mask_raw[iy * iw + ix] = false;
                    any_invalid = true;
                }
            }
        }

        let fill_invalid_min = |valid_mask_raw: &[bool],
                                outside_poly_mask: &[bool],
                                tex_direct: &mut Vec<[f32; 4]>,
                                tex_sky: &mut Vec<[u8; 4]>| {
            let mut valid_mask = valid_mask_raw.to_vec();
            let max_passes = if surf.poly_uv01.is_some() {
                (iw.max(ih) / 2).clamp(6, 64)
            } else {
                6
            };
            for _pass in 0..max_passes {
                let mut changed = false;
                let prev_d = tex_direct.clone();
                let prev_s = tex_sky.clone();
                let prev_m = valid_mask.clone();
                for iy in 0..ih {
                    for ix in 0..iw {
                        let idx = iy * iw + ix;
                        if prev_m[idx] {
                            continue;
                        }
                        if outside_poly_mask[idx] {
                            let mut sum_d = [0.0f32; 4];
                            let mut sum_s = [0.0f32; 4];
                            let mut cnt = 0.0f32;
                            for dy in -1i32..=1 {
                                for dx in -1i32..=1 {
                                    let nx = ix as i32 + dx;
                                    let ny = iy as i32 + dy;
                                    if nx >= 0 && nx < iw as i32 && ny >= 0 && ny < ih as i32 {
                                        let nidx = ny as usize * iw + nx as usize;
                                        if prev_m[nidx] {
                                            let w = if dx == 0 || dy == 0 { 2.0 } else { 1.0 };
                                            for c in 0..4 {
                                                sum_d[c] += prev_d[nidx][c] * w;
                                                sum_s[c] += prev_s[nidx][c] as f32 * w;
                                            }
                                            cnt += w;
                                        }
                                    }
                                }
                            }
                            if cnt > 0.0 {
                                for c in 0..4 {
                                    tex_direct[idx][c] = sum_d[c] / cnt;
                                    tex_sky[idx][c] = (sum_s[c] / cnt).round().clamp(0.0, 255.0) as u8;
                                }
                                valid_mask[idx] = true;
                                changed = true;
                            }
                        } else {
                            let mut found_any = false;
                            let mut min_d = [f32::INFINITY; 4];
                            let mut min_s = [255u8; 4];
                            for dy in -1i32..=1 {
                                for dx in -1i32..=1 {
                                    let nx = ix as i32 + dx;
                                    let ny = iy as i32 + dy;
                                    if nx >= 0 && nx < iw as i32 && ny >= 0 && ny < ih as i32 {
                                        let nidx = ny as usize * iw + nx as usize;
                                        if prev_m[nidx] {
                                            found_any = true;
                                            for c in 0..4 {
                                                if prev_d[nidx][c] < min_d[c] {
                                                    min_d[c] = prev_d[nidx][c];
                                                }
                                                if prev_s[nidx][c] < min_s[c] {
                                                    min_s[c] = prev_s[nidx][c];
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if found_any {
                                tex_direct[idx] = min_d;
                                tex_sky[idx] = min_s;
                                valid_mask[idx] = true;
                                changed = true;
                            }
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
        };

        if any_invalid {
            fill_invalid_min(&valid_mask_raw, &outside_poly_mask, &mut tex_direct, &mut tex_sky);
        }

        let barrier_occ =
            Self::collect_barrier_occluders(surf, &ctx.static_grid, &ctx.dense_grid, &ctx.occ_props);

        if iw >= 3 && ih >= 3 && smooth_passes > 0 {
            let steps: &[i32] = if smooth_passes >= 2 { &[1, 2, 4] } else { &[1, 2] };
            for &step in steps {
                Self::atrous_denoise_patch(
                    surf,
                    iw,
                    ih,
                    is_floor_patch,
                    step,
                    &valid_mask_raw,
                    &barrier_occ,
                    &ctx.occ_props,
                    &ctx.poly_occs,
                    &mut tex_direct,
                    &mut tex_sky,
                );
            }
            if any_invalid {
                fill_invalid_min(&valid_mask_raw, &outside_poly_mask, &mut tex_direct, &mut tex_sky);
            }
        }

        if !is_floor_patch && iw >= 2 && ih >= 2 {
            Self::apply_thin_barrier_clamp(
                surf,
                iw,
                ih,
                Some(&valid_mask_raw),
                &barrier_occ,
                &ctx.occ_props,
                &ctx.poly_occs,
                &mut tex_direct,
                &mut tex_sky,
            );
        }

        (tex_direct, tex_sky)
    }

    pub fn bake_scene_with_settings(
        entities: &[Entity],
        version: u64,
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        settings: &BakeSettings,
    ) -> BakedAtlasPayload {
        Self::bake_scene_prioritized_steps(
            entities,
            version,
            textures,
            settings,
            &[],
            None,
            None,
            |_| {},
        )
        .expect("Single-pass bake cannot be cancelled without cancel_check")
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bake_scene_prioritized_steps<F>(
        entities: &[Entity],
        version: u64,
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        settings: &BakeSettings,
        focus_points: &[(u8, Vec3)],
        cancel_target_ver: Option<&AtomicU64>,
        prev_payload: Option<&BakedAtlasPayload>,
        mut on_prelim: F,
    ) -> Option<BakedAtlasPayload>
    where
        F: FnMut(BakedAtlasPayload),
    {
        let is_cancelled = || -> bool {
            cancel_target_ver
                .map_or(false, |tv| tv.load(Ordering::Relaxed) > version)
        };
        let q = (settings.lightmap_quality / 100.0).clamp(0.0, 1.0);
        let obj_tpm = 5.5 + 16.5 * q;
        let floor_near_tpm = 2.5 + 7.5 * q;
        let floor_far_tpm = 1.6 + 1.6 * q;
        let max_face_dim = 128.0 + 224.0 * q;
        let n_area_rays = if q < 0.15 {
            1usize
        } else if q < 0.45 {
            6
        } else if q <= 0.76 {
            10
        } else if q < 0.90 {
            16
        } else {
            24
        };
        let sky_rings = if q < 0.30 { 0 } else if q < 0.85 { 1 } else { 2 };
        let smooth_passes = if q < 0.28 { 0usize } else if q < 0.70 { 1 } else { 2 };
        let use_bayer = smooth_passes > 0;
        let use_stained_glass = settings.stained_glass_quality >= 5.0;

        let ground_lin = Vec3::new(
            COLOR_GROUND.x.powf(2.2),
            COLOR_GROUND.y.powf(2.2),
            COLOR_GROUND.z.powf(2.2),
        );

        let mut buckets: [Vec<Entity>; 10] = std::array::from_fn(|_| Vec::new());
        let mut hole_buckets: [Vec<(Vec3, Vec3, Option<Vec<Vec2>>)>; 10] =
            std::array::from_fn(|_| Vec::new());
        for ent in entities {
            let s_i = (ent.subspace as usize).min(9);
            if ent.is_hole || (is_ground_level_portal(ent) && ent.portal_target_uid.is_some()) {
                let (hmin, hmax) = ent.get_aabb();
                let hpoly = if ent.is_poly() {
                    let pts: Vec<Vec2> = ent
                        .get_world_vertices()
                        .into_iter()
                        .map(|v| Vec2::new(v.x, v.z))
                        .collect();
                    Some(compute_convex_hull_2d_f32(&pts))
                } else {
                    None
                };
                hole_buckets[s_i].push((hmin, hmax, hpoly));
            }
            if !ent.is_hole && !ent.is_animating && (!ent.is_portal || ent.portal_target_uid.is_some()) {
                buckets[s_i].push(ent.clone());
            }
        }
        let mut sub_portals = Self::build_sub_portals(entities);

        let mut sub_ctxs: [Option<SubspaceBakeCtx>; 10] = std::array::from_fn(|_| None);
        let mut candidates: Vec<(
            u8,
            Option<(String, usize)>,
            Option<(u8, i32, i32)>,
            usize,
            Vec3,
            Vec3,
            Vec3,
            Vec3,
            Vec3,
            f32,
            f32,
            Vec3,
            bool,
            Option<Vec<Vec2>>,
            f32,
            Vec3,
            Vec3,
        )> = Vec::new();
        let mut total_floor_chunks = 0usize;

        for sub_idx in 0..10 {
            if buckets[sub_idx].is_empty() && sub_portals[sub_idx].is_empty() {
                continue;
            }
            let (occ_entities, static_grid, occ_props, poly_occs, static_lights, door_gids) =
                Self::collect_occluders_and_lights(&buckets[sub_idx], textures);
            let dense_grid = DenseOccGrid::build(&occ_props);

            let mut active_floor_chunks: HashSet<(i32, i32)> = HashSet::new();
            let mut near_floor_chunks: HashSet<(i32, i32)> = HashSet::new();

            for p in &sub_portals[sub_idx] {
                let floor_pad = 14.0f32;
                let near_pad = 7.0f32;
                let c_min_x = ((p.center.x - floor_pad) / CHUNK_SIZE).floor() as i32;
                let c_max_x = ((p.center.x + floor_pad) / CHUNK_SIZE).floor() as i32;
                let c_min_z = ((p.center.z - floor_pad) / CHUNK_SIZE).floor() as i32;
                let c_max_z = ((p.center.z + floor_pad) / CHUNK_SIZE).floor() as i32;
                let n_min_x = ((p.center.x - near_pad) / CHUNK_SIZE).floor() as i32;
                let n_max_x = ((p.center.x + near_pad) / CHUNK_SIZE).floor() as i32;
                let n_min_z = ((p.center.z - near_pad) / CHUNK_SIZE).floor() as i32;
                let n_max_z = ((p.center.z + near_pad) / CHUNK_SIZE).floor() as i32;
                if p.center.y < 30.0 && p.center.y > -2.0 {
                    for cx in c_min_x..=c_max_x {
                        for cz in c_min_z..=c_max_z {
                            active_floor_chunks.insert((cx, cz));
                            if cx >= n_min_x && cx <= n_max_x && cz >= n_min_z && cz <= n_max_z {
                                near_floor_chunks.insert((cx, cz));
                            }
                        }
                    }
                }
            }

            for (s_idx, ent) in occ_entities.iter().enumerate() {
                if ent.is_portal {
                    continue;
                }
                let is_door = Self::is_door_entity(ent, &door_gids);
                let is_emitter = ent.faces_colors.iter().any(|c| c[4] > 0.05);
                let floor_pad = if is_emitter { 18.0 } else { 11.0 };
                let near_pad = if is_emitter { 8.0 } else { 5.0 };
                let (mn, mx) = ent.get_aabb();
                let c_min_x = ((mn.x - floor_pad) / CHUNK_SIZE).floor() as i32;
                let c_max_x = ((mx.x + floor_pad) / CHUNK_SIZE).floor() as i32;
                let c_min_z = ((mn.z - floor_pad) / CHUNK_SIZE).floor() as i32;
                let c_max_z = ((mx.z + floor_pad) / CHUNK_SIZE).floor() as i32;
                let n_min_x = ((mn.x - near_pad) / CHUNK_SIZE).floor() as i32;
                let n_max_x = ((mx.x + near_pad) / CHUNK_SIZE).floor() as i32;
                let n_min_z = ((mn.z - near_pad) / CHUNK_SIZE).floor() as i32;
                let n_max_z = ((mx.z + near_pad) / CHUNK_SIZE).floor() as i32;
                if mn.y < 30.0 && mx.y > -2.0 {
                    for cx in c_min_x..=c_max_x {
                        for cz in c_min_z..=c_max_z {
                            active_floor_chunks.insert((cx, cz));
                            if cx >= n_min_x && cx <= n_max_x && cz >= n_min_z && cz <= n_max_z {
                                near_floor_chunks.insert((cx, cz));
                            }
                        }
                    }
                }
                if is_door {
                    continue;
                }

                let is_id_rot = ent.is_identity_rot();
                let q = ent.rot_quat();
                let xp = |lp: Vec3| if is_id_rot { ent.pos + lp } else { ent.pos + q * lp };
                let xn = |ln: Vec3| if is_id_rot { ln } else { (q * ln).normalize_or_zero() };

                if let Some(ref poly) = ent.poly {
                    let verts_v3: Vec<Vec3> = poly.verts.iter().map(|&v| Vec3::from_array(v)).collect();
                    for (f_idx, f) in poly.faces.iter().enumerate() {
                        if f.indices.len() < 3 {
                            continue;
                        }
                        let local_n = Vec3::from_array(f.normal).normalize_or_zero();
                        let (lo, lu, lv) = default_face_uv_axes(&verts_v3, &f.indices, local_n);
                        let span_u = lu.length().max(0.01);
                        let span_v = lv.length().max(0.01);
                        let u_dir_l = lu / span_u;
                        let v_dir_l = lv / span_v;

                        let c1 = xp(lo);
                        let c2 = xp(lo + lu);
                        let c3 = xp(lo + lu + lv);
                        let c4 = xp(lo + lv);
                        let norm = xn(local_n);

                        let mut poly01 = Vec::with_capacity(f.indices.len());
                        let mut f_min = Vec3::splat(f32::INFINITY);
                        let mut f_max = Vec3::splat(f32::NEG_INFINITY);
                        let mut w_pts = Vec::with_capacity(f.indices.len());
                        for &vi in &f.indices {
                            if let Some(&lp) = verts_v3.get(vi as usize) {
                                let u01 = ((lp - lo).dot(u_dir_l) / span_u).clamp(0.0, 1.0);
                                let v01 = ((lp - lo).dot(v_dir_l) / span_v).clamp(0.0, 1.0);
                                poly01.push(Vec2::new(u01, v01));
                                let wp = xp(lp);
                                f_min = f_min.min(wp);
                                f_max = f_max.max(wp);
                                w_pts.push(wp);
                            }
                        }
                        let mut real_area = 0.0f32;
                        for i in 1..(w_pts.len().saturating_sub(1)) {
                            real_area += 0.5 * (w_pts[i] - w_pts[0]).cross(w_pts[i + 1] - w_pts[0]).length();
                        }

                        let fc = f.color;
                        let mut albedo_srgb = Vec3::new(fc[0], fc[1], fc[2]);
                        if let Some(tex_p) = &f.texture {
                            if let Some(smp) = textures.get(tex_p).or_else(|| textures.get(&tex_p.replace('\\', "/"))) {
                                let s0 = smp.sample_uv(0.25, 0.25, true);
                                let s1 = smp.sample_uv(0.75, 0.25, true);
                                let s2 = smp.sample_uv(0.25, 0.75, true);
                                let s3 = smp.sample_uv(0.75, 0.75, true);
                                let avg_tex = Vec3::new(
                                    (s0[0] + s1[0] + s2[0] + s3[0]) * 0.25,
                                    (s0[1] + s1[1] + s2[1] + s3[1]) * 0.25,
                                    (s0[2] + s1[2] + s2[2] + s3[2]) * 0.25,
                                );
                                albedo_srgb *= avg_tex;
                            }
                        }
                        let albedo_lin = Vec3::new(
                            albedo_srgb.x.max(0.0).powf(2.2),
                            albedo_srgb.y.max(0.0).powf(2.2),
                            albedo_srgb.z.max(0.0).powf(2.2),
                        );
                        candidates.push((
                            sub_idx as u8,
                            Some((ent.uid.clone(), f_idx)),
                            None,
                            s_idx,
                            c1,
                            c2,
                            c3,
                            c4,
                            norm,
                            span_u,
                            span_v,
                            albedo_lin,
                            true,
                            Some(poly01),
                            real_area,
                            f_min,
                            f_max,
                        ));
                    }
                    continue;
                }

                let dx = ent.scale.x * 0.5;
                let dy = ent.scale.y * 0.5;
                let dz = ent.scale.z * 0.5;

                let pb1 = xp(Vec3::new(-dx, -dy, dz));
                let pb2 = xp(Vec3::new(dx, -dy, dz));
                let pb3 = xp(Vec3::new(dx, -dy, -dz));
                let pb4 = xp(Vec3::new(-dx, -dy, -dz));
                let pt1 = xp(Vec3::new(-dx, dy, dz));
                let pt2 = xp(Vec3::new(dx, dy, dz));
                let pt3 = xp(Vec3::new(dx, dy, -dz));
                let pt4 = xp(Vec3::new(-dx, dy, -dz));

                let face_defs = [
                    (0usize, pb2, pb3, pt3, pt2, xn(Vec3::X), ent.scale.z, ent.scale.y),
                    (1usize, pb4, pb1, pt1, pt4, xn(Vec3::NEG_X), ent.scale.z, ent.scale.y),
                    (2usize, pt1, pt2, pt3, pt4, xn(Vec3::Y), ent.scale.x, ent.scale.z),
                    (3usize, pb4, pb3, pb2, pb1, xn(Vec3::NEG_Y), ent.scale.x, ent.scale.z),
                    (4usize, pb1, pb2, pt2, pt1, xn(Vec3::Z), ent.scale.x, ent.scale.y),
                    (5usize, pb3, pb4, pt4, pt3, xn(Vec3::NEG_Z), ent.scale.x, ent.scale.y),
                ];

                for (c_idx, c1, c2, c3, c4, norm, w_m, h_m) in face_defs {
                    if Self::is_face_hidden_by_neighbor(ent, s_idx, c_idx, &occ_entities, &static_grid, &door_gids) {
                        continue;
                    }
                    let fc = ent.faces_colors[c_idx];
                    let mut albedo_srgb = Vec3::new(fc[0], fc[1], fc[2]);
                    if let Some(tex_p) = &ent.faces_textures[c_idx] {
                        if let Some(smp) = textures.get(tex_p).or_else(|| textures.get(&tex_p.replace('\\', "/"))) {
                            let s0 = smp.sample_uv(0.25, 0.25, true);
                            let s1 = smp.sample_uv(0.75, 0.25, true);
                            let s2 = smp.sample_uv(0.25, 0.75, true);
                            let s3 = smp.sample_uv(0.75, 0.75, true);
                            let avg_tex = Vec3::new(
                                (s0[0] + s1[0] + s2[0] + s3[0]) * 0.25,
                                (s0[1] + s1[1] + s2[1] + s3[1]) * 0.25,
                                (s0[2] + s1[2] + s2[2] + s3[2]) * 0.25,
                            );
                            albedo_srgb *= avg_tex;
                        }
                    }
                    let albedo_lin = Vec3::new(
                        albedo_srgb.x.max(0.0).powf(2.2),
                        albedo_srgb.y.max(0.0).powf(2.2),
                        albedo_srgb.z.max(0.0).powf(2.2),
                    );
                    let fmin = c1.min(c2).min(c3).min(c4);
                    let fmax = c1.max(c2).max(c3).max(c4);
                    candidates.push((
                        sub_idx as u8,
                        Some((ent.uid.clone(), c_idx)),
                        None,
                        s_idx,
                        c1,
                        c2,
                        c3,
                        c4,
                        norm,
                        w_m,
                        h_m,
                        albedo_lin,
                        true,
                        None,
                        w_m * h_m,
                        fmin,
                        fmax,
                    ));
                }
            }

            total_floor_chunks += active_floor_chunks.len();
            for &(cx, cz) in &active_floor_chunks {
                let x0 = cx as f32 * CHUNK_SIZE;
                let z0 = cz as f32 * CHUNK_SIZE;
                let x1 = x0 + CHUNK_SIZE;
                let z1 = z0 + CHUNK_SIZE;
                let p1 = Vec3::new(x0, 0.0, z1);
                let p2 = Vec3::new(x1, 0.0, z1);
                let p3 = Vec3::new(x1, 0.0, z0);
                let p4 = Vec3::new(x0, 0.0, z0);
                let is_near = near_floor_chunks.contains(&(cx, cz));
                let fmin = p1.min(p2).min(p3).min(p4);
                let fmax = p1.max(p2).max(p3).max(p4);
                candidates.push((
                    sub_idx as u8,
                    None,
                    Some((sub_idx as u8, cx, cz)),
                    usize::MAX,
                    p1,
                    p2,
                    p3,
                    p4,
                    Vec3::Y,
                    CHUNK_SIZE,
                    CHUNK_SIZE,
                    ground_lin,
                    is_near,
                    None,
                    CHUNK_SIZE * CHUNK_SIZE,
                    fmin,
                    fmax,
                ));
            }

            sub_ctxs[sub_idx] = Some(SubspaceBakeCtx {
                subspace: sub_idx as u8,
                occ_entities,
                static_grid,
                dense_grid,
                occ_props,
                poly_occs,
                static_lights,
                hole_aabbs: std::mem::take(&mut hole_buckets[sub_idx]),
            });
        }
        Self::attach_portal_occ_indices(&mut sub_portals, &sub_ctxs);
        let sub_portal_lights = Self::build_portal_area_lights(&sub_ctxs, &sub_portals);
        let (surfaces, layers) = {
            let mut sized: Vec<(usize, u32, u32)> = Vec::with_capacity(candidates.len());
            for (i, c) in candidates.iter().enumerate() {
                let tpm = if c.2.is_some() {
                    if c.12 { floor_near_tpm } else { floor_far_tpm }
                } else {
                    obj_tpm
                };
                let min_sz = if c.2.is_some() { 10.0 } else { 4.0 };
                let iw = (c.9 * tpm).round().clamp(min_sz, max_face_dim) as u32;
                let ih = (c.10 * tpm).round().clamp(min_sz, max_face_dim) as u32;
                sized.push((i, iw, ih));
            }
            sized.sort_unstable_by(|a, b| b.2.cmp(&a.2).then_with(|| b.1.cmp(&a.1)));

            let mut layer = 0u32;
            let mut pen_x = 0u32;
            let mut pen_y = 0u32;
            let mut row_h = 0u32;
            let inv = 1.0 / LIGHTMAP_ATLAS_SIZE as f32;
            let mut packed = Vec::with_capacity(candidates.len());

            for (idx, iw, ih) in sized {
                let cell_w = iw + 2;
                let cell_h = ih + 2;
                if pen_x + cell_w > LIGHTMAP_ATLAS_SIZE {
                    pen_x = 0;
                    pen_y += row_h;
                    row_h = 0;
                }
                if pen_y + cell_h > LIGHTMAP_ATLAS_SIZE {
                    if layer + 1 >= MAX_LIGHTMAP_LAYERS {
                        continue;
                    }
                    layer += 1;
                    pen_x = 0;
                    pen_y = 0;
                    row_h = 0;
                }
                let ax = pen_x;
                let ay = pen_y;
                pen_x += cell_w;
                if cell_h > row_h {
                    row_h = cell_h;
                }
                let c = &candidates[idx];
                let rect = LightmapRect {
                    layer,
                    ax,
                    ay,
                    inner_w: iw,
                    inner_h: ih,
                    uv_min: [(ax as f32 + 1.5) * inv, (ay as f32 + 1.5) * inv],
                    uv_max: [
                        (ax as f32 + 0.5 + iw as f32) * inv,
                        (ay as f32 + 0.5 + ih as f32) * inv,
                    ],
                };
                packed.push(BakeSurface {
                    subspace: c.0,
                    key_ent: c.1.clone(),
                    key_floor: c.2,
                    ent_idx: c.3,
                    c1: c.4,
                    c2: c.5,
                    c4: c.7,
                    normal: c.8,
                    aabb_min: c.15,
                    aabb_max: c.16,
                    albedo_lin: c.11,
                    is_near_geometry: c.12,
                    poly_uv01: c.13.clone(),
                    poly_area: c.14,
                    rect,
                });
            }
            let _ = Self::pack_surfaces_paged;
            (packed, layer + 1)
        };
        let layer_texels = (LIGHTMAP_ATLAS_SIZE * LIGHTMAP_ATLAS_SIZE) as usize;
        let total_texels = layer_texels * layers as usize;
        let mut direct_rgba = vec![0.0f32; total_texels * 4];
        let mut sky_rgba = vec![255u8; total_texels * 4];

        let mut layout = LightmapLayout {
            version,
            face_rects: HashMap::with_capacity(surfaces.len()),
            floor_rects: HashMap::with_capacity(total_floor_chunks),
            floor_rects_by_subspace: std::array::from_fn(|_| HashMap::new()),
        };
        for s in &surfaces {
            if let Some(ref k) = s.key_ent {
                layout.face_rects.insert(k.clone(), s.rect);
            }
            if let Some((f_sub, cx, cz)) = s.key_floor {
                let s_i = (f_sub as usize).min(9);
                layout.floor_rects_by_subspace[s_i].insert((cx, cz), s.rect);
                if s_i == 0 {
                    layout.floor_rects.insert((cx, cz), s.rect);
                }
            }
        }

        let hemi_dirs = Self::build_hemi_dirs(sky_rings);
        let hemi_dirs_far = Self::build_hemi_dirs(0);

        struct BakedPatch {
            rect: LightmapRect,
            direct: Vec<[f32; 4]>,
            sky: Vec<[u8; 4]>,
        }

        let max_occ_len = sub_ctxs
            .iter()
            .filter_map(|c| c.as_ref().map(|x| x.occ_entities.len()))
            .max()
            .unwrap_or(0);

        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let layer_floats = aw * aw * 4;

        let mut sub_probes: [([u32; 3], Vec3, Vec3, Vec<f32>); 10] = std::array::from_fn(|_| {
            ([2, 2, 2], Vec3::ZERO, Vec3::ONE, vec![0.0, 0.0, 0.0, 1.0].repeat(8))
        });
        if let Some(prev) = prev_payload {
            for s_i in 0..10 {
                if sub_ctxs[s_i].is_some() && prev.sub_probes[s_i].0[0] > 2 {
                    sub_probes[s_i] = prev.sub_probes[s_i].clone();
                }
            }
        }

        let mut expanded_focus: Vec<(u8, Vec3, f32)> = focus_points
            .iter()
            .map(|&(s, p)| (s.min(9), p, 30.0f32 * 30.0f32))
            .collect();
        for &(fs, fp, fr_sq) in &focus_points
            .iter()
            .map(|&(s, p)| (s.min(9), p, 30.0f32 * 30.0f32))
            .collect::<Vec<_>>()
        {
            for p in &sub_portals[fs as usize] {
                if (p.center - fp).length_squared() <= fr_sq {
                    let tp = (p.xform * p.center.extend(1.0)).truncate();
                    if !expanded_focus
                        .iter()
                        .any(|&(es, ep, _)| es == p.dst_subspace && (ep - tp).length_squared() < 16.0)
                    {
                        expanded_focus.push((p.dst_subspace, tp, 24.0 * 24.0));
                    }
                }
            }
        }

        let near_indices: Vec<usize>;
        let mut far_indices: Vec<usize> = Vec::new();
        if !expanded_focus.is_empty() && surfaces.len() > 80 {
            let mut near_scored: Vec<(f32, usize)> = Vec::new();
            let mut far_scored: Vec<(f32, usize)> = Vec::new();
            for (i, s) in surfaces.iter().enumerate() {
                let mut best_d2 = f32::INFINITY;
                let mut is_near_focus = false;
                for &(fs, fp, fr_sq) in &expanded_focus {
                    if s.subspace == fs {
                        let d2 = (fp.clamp(s.aabb_min, s.aabb_max) - fp).length_squared();
                        if d2 <= fr_sq {
                            is_near_focus = true;
                        }
                        if d2 < best_d2 {
                            best_d2 = d2;
                        }
                    }
                }
                if is_near_focus {
                    near_scored.push((best_d2, i));
                } else {
                    far_scored.push((best_d2, i));
                }
            }
            near_scored.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            far_scored.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            near_indices = near_scored.into_iter().map(|(_, i)| i).collect();
            far_indices = far_scored.into_iter().map(|(_, i)| i).collect();
        } else {
            near_indices = (0..surfaces.len()).collect();
        }

        let bake_subset_and_write = |subset: &[usize],
                                     direct_buf: &mut [f32],
                                     sky_buf: &mut [u8]|
         -> bool {
            for batch in subset.chunks(192) {
                if is_cancelled() {
                    return false;
                }
                let patches: Vec<BakedPatch> = batch
                    .par_iter()
                    .map_init(
                        || (vec![0u32; max_occ_len], 1u32, Vec::<usize>::with_capacity(32)),
                        |(visited, stamp_id, texel_occ), &s_idx| {
                            let surf = &surfaces[s_idx];
                            let iw = surf.rect.inner_w as usize;
                            let ih = surf.rect.inner_h as usize;
                            let Some(ctx) = sub_ctxs.get(surf.subspace as usize).and_then(|c| c.as_ref()) else {
                                return BakedPatch {
                                    rect: surf.rect,
                                    direct: vec![[0.0f32; 4]; iw * ih],
                                    sky: vec![[0u8; 4]; iw * ih],
                                };
                            };
                            let (tex_direct, tex_sky) = Self::bake_surface_patch_texels(
                                surf,
                                ctx,
                                &sub_ctxs,
                                &sub_portals,
                                &sub_portal_lights,
                                textures,
                                visited,
                                stamp_id,
                                texel_occ,
                                &hemi_dirs,
                                &hemi_dirs_far,
                                n_area_rays,
                                smooth_passes,
                                use_bayer,
                                use_stained_glass,
                            );
                            BakedPatch {
                                rect: surf.rect,
                                direct: tex_direct,
                                sky: tex_sky,
                            }
                        },
                    )
                    .collect();

                for p in patches {
                    let l_base = p.rect.layer as usize * layer_floats;
                    let ax = p.rect.ax as usize;
                    let ay = p.rect.ay as usize;
                    let iw = p.rect.inner_w as usize;
                    let ih = p.rect.inner_h as usize;

                    for iy in 0..ih {
                        for ix in 0..iw {
                            let src_i = iy * iw + ix;
                            let dst_i = l_base + ((ay + 1 + iy) * aw + (ax + 1 + ix)) * 4;
                            direct_buf[dst_i..dst_i + 4].copy_from_slice(&p.direct[src_i]);
                            sky_buf[dst_i..dst_i + 4].copy_from_slice(&p.sky[src_i]);
                        }
                    }
                }
            }
            true
        };

        if !far_indices.is_empty() && !near_indices.is_empty() {
            if let Some(prev) = prev_payload {
                for &fi in &far_indices {
                    let s_new = &surfaces[fi];
                    let prev_rect_opt = if let Some(ref ke) = s_new.key_ent {
                        prev.layout.face_rects.get(ke).copied()
                    } else if let Some((fsub, cx, cz)) = s_new.key_floor {
                        prev.layout.floor_rects_by_subspace[(fsub as usize).min(9)]
                            .get(&(cx, cz))
                            .copied()
                    } else {
                        None
                    };
                    if let Some(pr) = prev_rect_opt {
                        if pr.inner_w == s_new.rect.inner_w
                            && pr.inner_h == s_new.rect.inner_h
                            && (pr.layer as usize * layer_floats) < prev.direct_rgba.len()
                        {
                            let iw = s_new.rect.inner_w as usize;
                            let ih = s_new.rect.inner_h as usize;
                            let src_base = pr.layer as usize * layer_floats;
                            let dst_base = s_new.rect.layer as usize * layer_floats;
                            for iy in 0..ih {
                                for ix in 0..iw {
                                    let si = src_base + ((pr.ay as usize + 1 + iy) * aw + (pr.ax as usize + 1 + ix)) * 4;
                                    let di = dst_base + ((s_new.rect.ay as usize + 1 + iy) * aw + (s_new.rect.ax as usize + 1 + ix)) * 4;
                                    direct_rgba[di..di + 4].copy_from_slice(&prev.direct_rgba[si..si + 4]);
                                    sky_rgba[di..di + 4].copy_from_slice(&prev.sky_rgba[si..si + 4]);
                                }
                            }
                        }
                    }
                }
            }

            if !bake_subset_and_write(&near_indices, &mut direct_rgba, &mut sky_rgba) {
                return None;
            }
            if is_cancelled() {
                return None;
            }

            if settings.gi_intensity >= 1.0 {
                Self::apply_gi_pass(
                    &surfaces,
                    &sub_ctxs,
                    &sub_portals,
                    textures,
                    settings.gi_intensity,
                    q,
                    &mut direct_rgba,
                    &mut sky_rgba,
                    Some(&near_indices),
                );
                for sub_idx in 0..10 {
                    let Some(ref ctx) = sub_ctxs[sub_idx] else {
                        continue;
                    };
                    let sub_near: Vec<usize> = near_indices
                        .iter()
                        .copied()
                        .filter(|&i| surfaces[i].subspace == sub_idx as u8)
                        .collect();
                    if !sub_near.is_empty() {
                        Self::post_gi_barrier_clamp(
                            &surfaces,
                            &ctx.static_grid,
                            &ctx.dense_grid,
                            &ctx.occ_props,
                            &ctx.poly_occs,
                            &mut direct_rgba,
                            &mut sky_rgba,
                            Some(&sub_near),
                        );
                    }
                }
            }

            Self::stitch_floor_seams_and_borders(&surfaces, &layout.floor_rects_by_subspace, &mut direct_rgba, &mut sky_rgba);

            let mut focus_subs = [false; 10];
            for &(fs, _, _) in &expanded_focus {
                focus_subs[(fs as usize).min(9)] = true;
            }
            for sub_idx in 0..10 {
                if focus_subs[sub_idx] && sub_ctxs[sub_idx].is_some() {
                    if is_cancelled() {
                        return None;
                    }
                    sub_probes[sub_idx] = Self::bake_probes(
                        sub_idx as u8,
                        &sub_ctxs,
                        &sub_portals,
                        &sub_portal_lights[sub_idx],
                        textures,
                        &hemi_dirs,
                    );
                }
            }

            if !is_cancelled() {
                let (p_dims, p_min, p_max, p_rgba) = sub_probes[0].clone();
                on_prelim(BakedAtlasPayload {
                    version,
                    layers,
                    layout: layout.clone(),
                    direct_rgba: direct_rgba.clone(),
                    sky_rgba: sky_rgba.clone(),
                    probe_dims: p_dims,
                    probe_min: p_min,
                    probe_max: p_max,
                    probe_rgba: p_rgba,
                    sub_probes: sub_probes.clone(),
                    bake_settings: *settings,
                    surfaces: surfaces.clone(),
                });
            } else {
                return None;
            }

            // Фаза 2: допекаем дальнюю часть сцены поверх уже посчитанного ближнего круга
            if !bake_subset_and_write(&far_indices, &mut direct_rgba, &mut sky_rgba) {
                return None;
            }
            if is_cancelled() {
                return None;
            }

            if settings.gi_intensity >= 1.0 {
                Self::apply_gi_pass(
                    &surfaces,
                    &sub_ctxs,
                    &sub_portals,
                    textures,
                    settings.gi_intensity,
                    q,
                    &mut direct_rgba,
                    &mut sky_rgba,
                    Some(&far_indices),
                );
                for sub_idx in 0..10 {
                    let Some(ref ctx) = sub_ctxs[sub_idx] else {
                        continue;
                    };
                    let sub_far: Vec<usize> = far_indices
                        .iter()
                        .copied()
                        .filter(|&i| surfaces[i].subspace == sub_idx as u8)
                        .collect();
                    if !sub_far.is_empty() {
                        Self::post_gi_barrier_clamp(
                            &surfaces,
                            &ctx.static_grid,
                            &ctx.dense_grid,
                            &ctx.occ_props,
                            &ctx.poly_occs,
                            &mut direct_rgba,
                            &mut sky_rgba,
                            Some(&sub_far),
                        );
                    }
                }
            }

            Self::stitch_floor_seams_and_borders(&surfaces, &layout.floor_rects_by_subspace, &mut direct_rgba, &mut sky_rgba);

            for sub_idx in 0..10 {
                if !focus_subs[sub_idx] && sub_ctxs[sub_idx].is_some() {
                    if is_cancelled() {
                        return None;
                    }
                    sub_probes[sub_idx] = Self::bake_probes(
                        sub_idx as u8,
                        &sub_ctxs,
                        &sub_portals,
                        &sub_portal_lights[sub_idx],
                        textures,
                        &hemi_dirs,
                    );
                }
            }
        } else {
            if !bake_subset_and_write(&near_indices, &mut direct_rgba, &mut sky_rgba) {
                return None;
            }
            if is_cancelled() {
                return None;
            }
            if settings.gi_intensity >= 1.0 {
                Self::apply_gi_pass(
                    &surfaces,
                    &sub_ctxs,
                    &sub_portals,
                    textures,
                    settings.gi_intensity,
                    q,
                    &mut direct_rgba,
                    &mut sky_rgba,
                    None,
                );
                for sub_idx in 0..10 {
                    let Some(ref ctx) = sub_ctxs[sub_idx] else {
                        continue;
                    };
                    let sub_surfaces: Vec<BakeSurface> = surfaces
                        .iter()
                        .filter(|s| s.subspace == sub_idx as u8)
                        .cloned()
                        .collect();
                    if sub_surfaces.is_empty() {
                        continue;
                    }
                    Self::post_gi_barrier_clamp(
                        &sub_surfaces,
                        &ctx.static_grid,
                        &ctx.dense_grid,
                        &ctx.occ_props,
                        &ctx.poly_occs,
                        &mut direct_rgba,
                        &mut sky_rgba,
                        None,
                    );
                }
            }

            Self::stitch_floor_seams_and_borders(&surfaces, &layout.floor_rects_by_subspace, &mut direct_rgba, &mut sky_rgba);

            for sub_idx in 0..10 {
                if sub_ctxs[sub_idx].is_some() {
                    if is_cancelled() {
                        return None;
                    }
                    sub_probes[sub_idx] = Self::bake_probes(
                        sub_idx as u8,
                        &sub_ctxs,
                        &sub_portals,
                        &sub_portal_lights[sub_idx],
                        textures,
                        &hemi_dirs,
                    );
                }
            }
        }

        let (probe_dims, probe_min, probe_max, probe_rgba) = sub_probes[0].clone();

        Some(BakedAtlasPayload {
            version,
            layers,
            layout,
            direct_rgba,
            sky_rgba,
            probe_dims,
            probe_min,
            probe_max,
            probe_rgba,
            sub_probes,
            bake_settings: *settings,
            surfaces,
        })
    }

    #[inline]
    fn aabb_dist_sq(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> f32 {
        let dx = (a_min.x - b_max.x).max(b_min.x - a_max.x).max(0.0);
        let dy = (a_min.y - b_max.y).max(b_min.y - a_max.y).max(0.0);
        let dz = (a_min.z - b_max.z).max(b_min.z - a_max.z).max(0.0);
        dx * dx + dy * dy + dz * dz
    }

    pub fn rebake_regions_in_subspace(
        prev: &BakedAtlasPayload,
        entities: &[Entity],
        target_subspace: u8,
        focus_boxes: &[(Vec3, Vec3)],
        focus_radius: f32,
        version: u64,
        textures: &HashMap<String, Arc<BakedTextureSample>>,
    ) -> BakedAtlasPayload {
        let sub = target_subspace.min(9);
        let mut buckets: [Vec<Entity>; 10] = std::array::from_fn(|_| Vec::new());
        let mut hole_buckets: [Vec<(Vec3, Vec3, Option<Vec<Vec2>>)>; 10] =
            std::array::from_fn(|_| Vec::new());
        for ent in entities {
            let s_i = (ent.subspace as usize).min(9);
            if ent.is_hole || (is_ground_level_portal(ent) && ent.portal_target_uid.is_some()) {
                let (hmin, hmax) = ent.get_aabb();
                let hpoly = if ent.is_poly() {
                    let pts: Vec<Vec2> = ent
                        .get_world_vertices()
                        .into_iter()
                        .map(|v| Vec2::new(v.x, v.z))
                        .collect();
                    Some(compute_convex_hull_2d_f32(&pts))
                } else {
                    None
                };
                hole_buckets[s_i].push((hmin, hmax, hpoly));
            }
            if !ent.is_hole && !ent.is_animating && (!ent.is_portal || ent.portal_target_uid.is_some()) {
                buckets[s_i].push(ent.clone());
            }
        }
        let mut sub_portals = Self::build_sub_portals(entities);
        let mut sub_ctxs: [Option<SubspaceBakeCtx>; 10] = std::array::from_fn(|_| None);
        for s_i in 0..10 {
            if buckets[s_i].is_empty() && sub_portals[s_i].is_empty() {
                continue;
            }
            let (occ_entities, static_grid, occ_props, poly_occs, static_lights, _) =
                Self::collect_occluders_and_lights(&buckets[s_i], textures);
            let dense_grid = DenseOccGrid::build(&occ_props);
            sub_ctxs[s_i] = Some(SubspaceBakeCtx {
                subspace: s_i as u8,
                occ_entities,
                static_grid,
                dense_grid,
                occ_props,
                poly_occs,
                static_lights,
                hole_aabbs: std::mem::take(&mut hole_buckets[s_i]),
            });
        }
        Self::attach_portal_occ_indices(&mut sub_portals, &sub_ctxs);
        let sub_portal_lights = Self::build_portal_area_lights(&sub_ctxs, &sub_portals);
        let max_occ_len = sub_ctxs
            .iter()
            .filter_map(|c| c.as_ref().map(|x| x.occ_entities.len()))
            .max()
            .unwrap_or(0);

        let settings = prev.bake_settings;
        let q = (settings.lightmap_quality / 100.0).clamp(0.0, 1.0);
        let n_area_rays = if q < 0.15 {
            1usize
        } else if q < 0.45 {
            6
        } else if q <= 0.76 {
            10
        } else if q < 0.90 {
            16
        } else {
            24
        };
        let sky_rings = if q < 0.30 { 0 } else if q < 0.85 { 1 } else { 2 };
        let smooth_passes = if q < 0.28 { 0usize } else if q < 0.70 { 1 } else { 2 };
        let use_bayer = smooth_passes > 0;
        let use_stained_glass = settings.stained_glass_quality >= 5.0;
        let hemi_dirs = Self::build_hemi_dirs(sky_rings);
        let hemi_dirs_far = Self::build_hemi_dirs(0);
        let rad_sq = focus_radius * focus_radius;

        let mut focus_regions: Vec<(u8, Vec3, Vec3, f32)> = focus_boxes
            .iter()
            .map(|&(mn, mx)| (sub, mn, mx, rad_sq))
            .collect();
        for &(b_min, b_max) in focus_boxes {
            for p in &sub_portals[sub as usize] {
                let p_ext = p.right.abs() * p.hw + p.up.abs() * p.hh + Vec3::splat(0.1);
                if Self::aabb_dist_sq(p.center - p_ext, p.center + p_ext, b_min, b_max) <= rad_sq {
                    let corners = [
                        Vec3::new(b_min.x, b_min.y, b_min.z),
                        Vec3::new(b_max.x, b_min.y, b_min.z),
                        Vec3::new(b_min.x, b_max.y, b_min.z),
                        Vec3::new(b_max.x, b_max.y, b_min.z),
                        Vec3::new(b_min.x, b_min.y, b_max.z),
                        Vec3::new(b_max.x, b_min.y, b_max.z),
                        Vec3::new(b_min.x, b_max.y, b_max.z),
                        Vec3::new(b_max.x, b_max.y, b_max.z),
                    ];
                    let mut d_mn = Vec3::splat(f32::INFINITY);
                    let mut d_mx = Vec3::splat(f32::NEG_INFINITY);
                    for c in corners {
                        let tc = (p.xform * c.extend(1.0)).truncate();
                        d_mn = d_mn.min(tc);
                        d_mx = d_mx.max(tc);
                    }
                    focus_regions.push((p.dst_subspace, d_mn, d_mx, rad_sq));
                }
            }
        }

        let mut next = prev.clone();
        next.version = version;
        next.layout.version = version;

        let affected_indices: Vec<usize> = next
            .surfaces
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                focus_regions.iter().any(|&(r_sub, r_min, r_max, r_sq)| {
                    if s.subspace != r_sub {
                        return false;
                    }
                    Self::aabb_dist_sq(s.aabb_min, s.aabb_max, r_min, r_max) <= r_sq
                })
            })
            .map(|(i, _)| i)
            .collect();

        struct BakedPatch {
            rect: LightmapRect,
            direct: Vec<[f32; 4]>,
            sky: Vec<[u8; 4]>,
        }

        let patches: Vec<BakedPatch> = affected_indices
            .par_iter()
            .map_init(
                || (vec![0u32; max_occ_len], 1u32, Vec::<usize>::with_capacity(32)),
                |(visited, stamp_id, texel_occ), &s_idx| {
                    let surf = &next.surfaces[s_idx];
                    let iw = surf.rect.inner_w as usize;
                    let ih = surf.rect.inner_h as usize;
                    let surf_sub_i = (surf.subspace as usize).min(9);
                    let Some(ctx) = sub_ctxs[surf_sub_i].as_ref() else {
                        return BakedPatch {
                            rect: surf.rect,
                            direct: vec![[0.0f32; 4]; iw * ih],
                            sky: vec![[0u8; 4]; iw * ih],
                        };
                    };
                    let (tex_direct, tex_sky) = Self::bake_surface_patch_texels(
                        surf,
                        ctx,
                        &sub_ctxs,
                        &sub_portals,
                        &sub_portal_lights,
                        textures,
                        visited,
                        stamp_id,
                        texel_occ,
                        &hemi_dirs,
                        &hemi_dirs_far,
                        n_area_rays,
                        smooth_passes,
                        use_bayer,
                        use_stained_glass,
                    );
                    BakedPatch {
                        rect: surf.rect,
                        direct: tex_direct,
                        sky: tex_sky,
                    }
                },
            )
            .collect();

        let aw = LIGHTMAP_ATLAS_SIZE as usize;
        let layer_floats = aw * aw * 4;
        for p in patches {
            let l_base = p.rect.layer as usize * layer_floats;
            let ax = p.rect.ax as usize;
            let ay = p.rect.ay as usize;
            let iw = p.rect.inner_w as usize;
            let ih = p.rect.inner_h as usize;

            for iy in 0..ih {
                for ix in 0..iw {
                    let src_i = iy * iw + ix;
                    let dst_i = l_base + ((ay + 1 + iy) * aw + (ax + 1 + ix)) * 4;
                    next.direct_rgba[dst_i..dst_i + 4].copy_from_slice(&p.direct[src_i]);
                    next.sky_rgba[dst_i..dst_i + 4].copy_from_slice(&p.sky[src_i]);
                }
            }
        }

        if settings.gi_intensity >= 1.0 && !affected_indices.is_empty() {
            Self::apply_gi_pass(
                &next.surfaces,
                &sub_ctxs,
                &sub_portals,
                textures,
                settings.gi_intensity,
                q,
                &mut next.direct_rgba,
                &mut next.sky_rgba,
                Some(&affected_indices),
            );
            for s_i in 0..10 {
                if let Some(ref ctx) = sub_ctxs[s_i] {
                    let sub_affected: Vec<usize> = affected_indices
                        .iter()
                        .copied()
                        .filter(|&idx| next.surfaces[idx].subspace == s_i as u8)
                        .collect();
                    if !sub_affected.is_empty() {
                        Self::post_gi_barrier_clamp(
                            &next.surfaces,
                            &ctx.static_grid,
                            &ctx.dense_grid,
                            &ctx.occ_props,
                            &ctx.poly_occs,
                            &mut next.direct_rgba,
                            &mut next.sky_rgba,
                            Some(&sub_affected),
                        );
                    }
                }
            }
        }

        Self::stitch_floor_seams_and_borders(&next.surfaces, &next.layout.floor_rects_by_subspace, &mut next.direct_rgba, &mut next.sky_rgba);

        let mut done_subs = [false; 10];
        for (r_sub, ..) in &focus_regions {
            let rs = (*r_sub as usize).min(9);
            if done_subs[rs] {
                continue;
            }
            done_subs[rs] = true;
            if sub_ctxs[rs].is_some() {
                let sub_boxes: Vec<(Vec3, Vec3)> = focus_regions
                    .iter()
                    .filter(|&&(s, ..)| s == *r_sub)
                    .map(|&(_, mn, mx, _)| (mn, mx))
                    .collect();
                let probes = Self::bake_probes_region(
                    *r_sub,
                    &sub_ctxs,
                    &sub_portals,
                    &sub_portal_lights[rs],
                    textures,
                    &hemi_dirs,
                    Some(&prev.sub_probes[rs]),
                    &sub_boxes,
                    focus_radius,
                );
                next.sub_probes[rs] = probes.clone();
                if rs == 0 {
                    next.probe_dims = probes.0;
                    next.probe_min = probes.1;
                    next.probe_max = probes.2;
                    next.probe_rgba = probes.3;
                }
            }
        }
        next
    }
}

#[inline]
fn ray_aabb_t(ray: &Ray, min_p: Vec3, max_p: Vec3) -> Option<(f32, f32)> {
    let mut tmin = f32::NEG_INFINITY;
    let mut tmax = f32::INFINITY;
    for i in 0..3 {
        let d = ray.dir[i];
        let inv = if d.abs() > 1e-9 { 1.0 / d } else { 1e30 * d.signum() };
        let t1 = (min_p[i] - ray.origin[i]) * inv;
        let t2 = (max_p[i] - ray.origin[i]) * inv;
        let ta = t1.min(t2);
        let tb = t1.max(t2);
        if ta > tmin { tmin = ta; }
        if tb < tmax { tmax = tb; }
        if tmax < tmin {
            return None;
        }
    }
    if tmax < 0.0 {
        return None;
    }
    Some((tmin.max(0.0), tmax))
}

#[inline]
fn ray_aabb_t_normal(ray: &Ray, min_p: Vec3, max_p: Vec3) -> Option<(f32, f32, Vec3)> {
    let mut tmin = f32::NEG_INFINITY;
    let mut tmax = f32::INFINITY;
    let mut hit_normal = Vec3::ZERO;
    let mut exit_normal = Vec3::ZERO;
    for i in 0..3 {
        let d = ray.dir[i];
        let inv = if d.abs() > 1e-9 { 1.0 / d } else { 1e30 * d.signum() };
        let mut t1 = (min_p[i] - ray.origin[i]) * inv;
        let mut t2 = (max_p[i] - ray.origin[i]) * inv;
        let (enter_sign, exit_sign) = if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
            (1.0, -1.0)
        } else {
            (-1.0, 1.0)
        };
        if t1 > tmin {
            tmin = t1;
            hit_normal = Vec3::ZERO;
            hit_normal[i] = enter_sign;
        }
        if t2 < tmax {
            tmax = t2;
            exit_normal = Vec3::ZERO;
            exit_normal[i] = exit_sign;
        }
        if tmax < tmin {
            return None;
        }
    }
    if tmax < 0.0 {
        return None;
    }
    if tmin <= 0.0001 {
        Some((0.0, tmax, exit_normal))
    } else {
        Some((tmin, tmax, hit_normal))
    }
}

struct BakeJob {
    version: u64,
    entities: Vec<Entity>,
    textures: HashMap<String, Arc<BakedTextureSample>>,
    settings: BakeSettings,
    focus_points: Vec<(u8, Vec3)>,
    incremental: Option<(BakedAtlasPayload, u8, Vec<(Vec3, Vec3)>, f32)>,
}

pub struct PendingGpuUpload {
    pub payload: BakedAtlasPayload,
    pub is_inc: bool,
    pub next_layer: u32,
    pub next_strip_y: u32,
    pub next_probe_sub: usize,
    pub staging_allocated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightmapPollStatus {
    Idle,
    CommittedImmediate { needs_recompile: bool },
    NewUploadStarted { version: u64, needs_recompile: bool },
    UploadingInProgress,
    ReadyToCommit { needs_recompile: bool },
}

pub struct LightmapManager {
    pub direct_tex: u32,
    pub sky_tex: u32,
    pub probe_tex: u32,
    pub allocated_layers: u32,
    pub allocated_probe_dims: [u32; 3],
    pub probe_bounds_min: Vec3,
    pub probe_bounds_max: Vec3,
    pub has_probes: bool,
    pub probe_texs: [u32; 10],
    pub allocated_sub_probe_dims: [[u32; 3]; 10],
    pub sub_probe_bounds: [(Vec3, Vec3); 10],
    pub sub_has_probes: [bool; 10],
    staging_direct_tex: u32,
    staging_sky_tex: u32,
    staging_probe_texs: [u32; 10],
    staging_allocated_layers: u32,
    staging_allocated_sub_probe_dims: [[u32; 3]; 10],
    pending_upload: Option<PendingGpuUpload>,
    pub layout: LightmapLayout,
    pub baked_version: u64,
    pub target_version: Arc<AtomicU64>,
    last_payload: Option<BakedAtlasPayload>,
    worker_last_payload: Arc<Mutex<Option<BakedAtlasPayload>>>,
    full_bake_in_flight: bool,
    pending_job: Arc<(Mutex<Option<BakeJob>>, Condvar)>,
    ready_payload: Arc<Mutex<Option<(BakedAtlasPayload, bool, bool)>>>,
    running: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    gl_initialized: bool,
}

impl LightmapManager {
    pub fn new() -> Self {
        let pending_job = Arc::new((Mutex::new(None::<BakeJob>), Condvar::new()));
        let ready_payload = Arc::new(Mutex::new(None::<(BakedAtlasPayload, bool, bool)>));
        let worker_last_payload = Arc::new(Mutex::new(None::<BakedAtlasPayload>));
        let running = Arc::new(AtomicBool::new(true));
        let target_version = Arc::new(AtomicU64::new(0));

        let p_clone = Arc::clone(&pending_job);
        let r_clone = Arc::clone(&ready_payload);
        let wlp_clone = Arc::clone(&worker_last_payload);
        let run_clone = Arc::clone(&running);
        let tv_clone = Arc::clone(&target_version);

        let handle = thread::spawn(move || {
            while run_clone.load(Ordering::Relaxed) {
                let job_opt = {
                    let (lock, cvar) = &*p_clone;
                    let mut guard = lock.lock().unwrap();
                    while guard.is_none() && run_clone.load(Ordering::Relaxed) {
                        guard = cvar.wait(guard).unwrap();
                    }
                    guard.take()
                };
                if let Some(job) = job_opt {
                    if job.version < tv_clone.load(Ordering::Relaxed) {
                        continue;
                    }
                    let is_inc = job.incremental.is_some();
                    if let Some((mut prev, sub, boxes, radius)) = job.incremental {
                        if let Some(ref w_prev) = *wlp_clone.lock().unwrap() {
                            if w_prev.version >= prev.version && w_prev.bake_settings == job.settings {
                                prev = w_prev.clone();
                            }
                        }
                        let payload = LightmapBaker::rebake_regions_in_subspace(
                            &prev,
                            &job.entities,
                            sub,
                            &boxes,
                            radius,
                            job.version,
                            &job.textures,
                        );
                        if payload.version >= tv_clone.load(Ordering::Relaxed) {
                            *wlp_clone.lock().unwrap() = Some(payload.clone());
                            *r_clone.lock().unwrap() = Some((payload, is_inc, false));
                        }
                    } else {
                        let prev_snap = wlp_clone.lock().unwrap().clone();
                        let job_ver = job.version;
                        let r_inner = Arc::clone(&r_clone);
                        let wlp_inner = Arc::clone(&wlp_clone);
                        let tv_inner = Arc::clone(&tv_clone);
                        let payload_opt = LightmapBaker::bake_scene_prioritized_steps(
                            &job.entities,
                            job_ver,
                            &job.textures,
                            &job.settings,
                            &job.focus_points,
                            Some(&tv_clone),
                            prev_snap.as_ref(),
                            |prelim| {
                                if prelim.version >= tv_inner.load(Ordering::Relaxed) {
                                    *wlp_inner.lock().unwrap() = Some(prelim.clone());
                                    *r_inner.lock().unwrap() = Some((prelim, false, true));
                                }
                            },
                        );
                        if let Some(payload) = payload_opt {
                            if payload.version >= tv_clone.load(Ordering::Relaxed) {
                                *wlp_clone.lock().unwrap() = Some(payload.clone());
                                *r_clone.lock().unwrap() = Some((payload, false, false));
                            }
                        }
                    }
                }
            }
        });

        let mut mgr = Self {
            direct_tex: 0,
            sky_tex: 0,
            probe_tex: 0,
            allocated_layers: 0,
            allocated_probe_dims: [0, 0, 0],
            probe_bounds_min: Vec3::ZERO,
            probe_bounds_max: Vec3::ONE,
            has_probes: false,
            probe_texs: [0; 10],
            allocated_sub_probe_dims: [[0, 0, 0]; 10],
            sub_probe_bounds: [(Vec3::ZERO, Vec3::ONE); 10],
            sub_has_probes: [false; 10],
            staging_direct_tex: 0,
            staging_sky_tex: 0,
            staging_probe_texs: [0; 10],
            staging_allocated_layers: 0,
            staging_allocated_sub_probe_dims: [[0, 0, 0]; 10],
            pending_upload: None,
            layout: LightmapLayout::empty(),
            baked_version: 0,
            target_version,
            last_payload: None,
            worker_last_payload,
            full_bake_in_flight: false,
            pending_job,
            ready_payload,
            running,
            handle: Some(handle),
            gl_initialized: false,
        };
        mgr.ensure_gl_textures();
        mgr
    }

    fn ensure_gl_textures(&mut self) {
        if self.gl_initialized || !gl::GenTextures::is_loaded() {
            return;
        }
        unsafe {
            gl::GenTextures(1, &mut self.direct_tex);
            gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.direct_tex);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);

            gl::GenTextures(1, &mut self.sky_tex);
            gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.sky_tex);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::BindTexture(gl::TEXTURE_2D_ARRAY, 0);

            gl::GenTextures(1, &mut self.staging_direct_tex);
            gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.staging_direct_tex);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);

            gl::GenTextures(1, &mut self.staging_sky_tex);
            gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.staging_sky_tex);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::BindTexture(gl::TEXTURE_2D_ARRAY, 0);

            gl::GenTextures(10, self.probe_texs.as_mut_ptr());
            for &pt in &self.probe_texs {
                gl::BindTexture(gl::TEXTURE_3D, pt);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_WRAP_R, gl::CLAMP_TO_EDGE as i32);
            }
            gl::GenTextures(10, self.staging_probe_texs.as_mut_ptr());
            for &pt in &self.staging_probe_texs {
                gl::BindTexture(gl::TEXTURE_3D, pt);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
                gl::TexParameteri(gl::TEXTURE_3D, gl::TEXTURE_WRAP_R, gl::CLAMP_TO_EDGE as i32);
            }
            gl::BindTexture(gl::TEXTURE_3D, 0);
            self.probe_tex = self.probe_texs[0];
        }
        self.gl_initialized = true;
    }

    pub fn probe_for_subspace(&self, subspace: u8) -> (bool, u32, Vec3, Vec3) {
        let s = (subspace as usize).min(9);
        let (mn, mx) = self.sub_probe_bounds[s];
        (self.sub_has_probes[s], self.probe_texs[s], mn, mx)
    }

    pub fn request_bake(
        &mut self,
        entities: &[Entity],
        version: u64,
        textures: HashMap<String, Arc<BakedTextureSample>>,
        settings: BakeSettings,
    ) {
        self.request_bake_prioritized(entities, version, textures, settings, Vec::new());
    }

    pub fn request_bake_prioritized(
        &mut self,
        entities: &[Entity],
        version: u64,
        textures: HashMap<String, Arc<BakedTextureSample>>,
        settings: BakeSettings,
        focus_points: Vec<(u8, Vec3)>,
    ) {
        self.full_bake_in_flight = true;
        self.target_version.store(version, Ordering::Relaxed);
        let (lock, cvar) = &*self.pending_job;
        let mut guard = lock.lock().unwrap();
        *guard = Some(BakeJob {
            version,
            entities: entities.to_vec(),
            textures,
            settings,
            focus_points,
            incremental: None,
        });
        cvar.notify_one();
    }

    pub fn request_entities_update_if_compatible(
        &mut self,
        entities: &[Entity],
        changed_subspace: u8,
        changed_boxes: &[(Vec3, Vec3)],
        changed_ents: &[Entity],
        version: u64,
        textures: HashMap<String, Arc<BakedTextureSample>>,
        settings: BakeSettings,
    ) -> bool {
        if self.full_bake_in_flight || changed_boxes.is_empty() || changed_ents.is_empty() {
            return false;
        }
        let newest_prev = {
            let ready_opt = self
                .ready_payload
                .lock()
                .unwrap()
                .as_ref()
                .map(|(p, _, _)| p.clone());
            let pend_opt = self.pending_upload.as_ref().map(|u| u.payload.clone());
            let last_opt = self.last_payload.clone();
            let mut best: Option<BakedAtlasPayload> = None;
            for cand in [ready_opt, pend_opt, last_opt].into_iter().flatten() {
                if best.as_ref().map_or(true, |b| cand.version > b.version) {
                    best = Some(cand);
                }
            }
            best
        };
        let Some(mut prev) = newest_prev else {
            return false;
        };
        if prev.bake_settings != settings {
            return false;
        }
        let mut changed_map: HashMap<String, &Entity> = HashMap::with_capacity(changed_ents.len());
        for e in changed_ents {
            if e.is_hole || e.is_portal || e.is_poly() || e.subspace != changed_subspace {
                return false;
            }
            for f_idx in 0..6 {
                if !prev.layout.face_rects.contains_key(&(e.uid.clone(), f_idx)) {
                    return false;
                }
            }
            changed_map.insert(e.uid.clone(), e);
        }

        for surf in &mut prev.surfaces {
            if let Some((ref uid, f_idx)) = surf.key_ent {
                if let Some(&ent) = changed_map.get(uid) {
                    let is_id_rot = ent.is_identity_rot();
                    let q = ent.rot_quat();
                    let xp = |lp: Vec3| if is_id_rot { ent.pos + lp } else { ent.pos + q * lp };
                    let xn = |ln: Vec3| if is_id_rot { ln } else { (q * ln).normalize_or_zero() };
                    let dx = ent.scale.x * 0.5;
                    let dy = ent.scale.y * 0.5;
                    let dz = ent.scale.z * 0.5;
                    let pb1 = xp(Vec3::new(-dx, -dy, dz));
                    let pb2 = xp(Vec3::new(dx, -dy, dz));
                    let pb3 = xp(Vec3::new(dx, -dy, -dz));
                    let pb4 = xp(Vec3::new(-dx, -dy, -dz));
                    let pt1 = xp(Vec3::new(-dx, dy, dz));
                    let pt2 = xp(Vec3::new(dx, dy, dz));
                    let pt3 = xp(Vec3::new(dx, dy, -dz));
                    let pt4 = xp(Vec3::new(-dx, dy, -dz));
                    let (c1, c2, c3, c4, norm) = match f_idx {
                        0 => (pb2, pb3, pt3, pt2, xn(Vec3::X)),
                        1 => (pb4, pb1, pt1, pt4, xn(Vec3::NEG_X)),
                        2 => (pt1, pt2, pt3, pt4, xn(Vec3::Y)),
                        3 => (pb4, pb3, pb2, pb1, xn(Vec3::NEG_Y)),
                        4 => (pb1, pb2, pt2, pt1, xn(Vec3::Z)),
                        _ => (pb3, pb4, pt4, pt3, xn(Vec3::NEG_Z)),
                    };
                    surf.c1 = c1;
                    surf.c2 = c2;
                    surf.c4 = c4;
                    surf.normal = norm;
                    surf.aabb_min = c1.min(c2).min(c3).min(c4);
                    surf.aabb_max = c1.max(c2).max(c3).max(c4);
                }
            }
        }

        let sub_idx = (changed_subspace as usize).min(9);
        let floor_rects = &prev.layout.floor_rects_by_subspace[sub_idx];
        for &(mn, mx) in changed_boxes {
            if mn.y < 30.0 && mx.y > -2.0 {
                let c0x = (mn.x / CHUNK_SIZE).floor() as i32;
                let c1x = (mx.x / CHUNK_SIZE).floor() as i32;
                let c0z = (mn.z / CHUNK_SIZE).floor() as i32;
                let c1z = (mx.z / CHUNK_SIZE).floor() as i32;
                for cx in c0x..=c1x {
                    for cz in c0z..=c1z {
                        if !floor_rects.contains_key(&(cx, cz)) {
                            return false;
                        }
                    }
                }
            }
        }

        self.target_version.store(version, Ordering::Relaxed);
        let (lock, cvar) = &*self.pending_job;
        let mut guard = lock.lock().unwrap();
        *guard = Some(BakeJob {
            version,
            entities: entities.to_vec(),
            textures,
            settings,
            focus_points: Vec::new(),
            incremental: Some((prev, changed_subspace, changed_boxes.to_vec(), 24.0)),
        });
        cvar.notify_one();
        true
    }

    pub fn request_door_rebake_boxes(
        &mut self,
        entities: &[Entity],
        door_subspace: u8,
        door_boxes: &[(Vec3, Vec3)],
        version: u64,
        textures: HashMap<String, Arc<BakedTextureSample>>,
        settings: BakeSettings,
    ) {
        if self.full_bake_in_flight {
            self.request_bake(entities, version, textures, settings);
            return;
        }
        let newest_prev = {
            let ready_opt = self
                .ready_payload
                .lock()
                .unwrap()
                .as_ref()
                .map(|(p, _, _)| p.clone());
            let pend_opt = self.pending_upload.as_ref().map(|u| u.payload.clone());
            let last_opt = self.last_payload.clone();
            let mut best: Option<BakedAtlasPayload> = None;
            for cand in [ready_opt, pend_opt, last_opt].into_iter().flatten() {
                if best.as_ref().map_or(true, |b| cand.version > b.version) {
                    best = Some(cand);
                }
            }
            best
        };

        let Some(mut prev) = newest_prev else {
            self.request_bake(entities, version, textures, settings);
            return;
        };
        if prev.bake_settings != settings {
            self.request_bake(entities, version, textures, settings);
            return;
        }

        let sub_idx = (door_subspace as usize).min(9);
        let floor_rects = &prev.layout.floor_rects_by_subspace[sub_idx];
        let mut missing_floor_chunk = false;
        for &(mn, mx) in door_boxes {
            if mn.y < 30.0 && mx.y > -2.0 {
                let c0x = (mn.x / CHUNK_SIZE).floor() as i32;
                let c1x = (mx.x / CHUNK_SIZE).floor() as i32;
                let c0z = (mn.z / CHUNK_SIZE).floor() as i32;
                let c1z = (mx.z / CHUNK_SIZE).floor() as i32;
                for cx in c0x..=c1x {
                    for cz in c0z..=c1z {
                        if !floor_rects.contains_key(&(cx, cz)) {
                            missing_floor_chunk = true;
                            break;
                        }
                    }
                    if missing_floor_chunk {
                        break;
                    }
                }
                if missing_floor_chunk {
                    break;
                }
            }
        }
        if missing_floor_chunk {
            self.request_bake(entities, version, textures, settings);
            return;
        }

        prev.bake_settings = settings;
        let mut combined_boxes = door_boxes.to_vec();
        self.target_version.store(version, Ordering::Relaxed);
        let (lock, cvar) = &*self.pending_job;
        let mut guard = lock.lock().unwrap();
        if let Some(ref existing) = *guard {
            if let Some((_, ex_sub, ref ex_boxes, _)) = existing.incremental {
                if ex_sub == door_subspace {
                    combined_boxes.extend_from_slice(ex_boxes);
                }
            } else {
                *guard = Some(BakeJob {
                    version,
                    entities: entities.to_vec(),
                    textures,
                    settings,
                    focus_points: Vec::new(),
                    incremental: None,
                });
                self.full_bake_in_flight = true;
                cvar.notify_one();
                return;
            }
        }
        let max_door_span = combined_boxes
            .iter()
            .map(|&(mn, mx)| (mx - mn).max_element())
            .fold(0.0f32, f32::max);
        let smart_radius = (max_door_span * 1.35).clamp(7.0, 18.0);
        *guard = Some(BakeJob {
            version,
            entities: entities.to_vec(),
            textures,
            settings,
            focus_points: Vec::new(),
            incremental: Some((prev, door_subspace, combined_boxes, smart_radius)),
        });
        cvar.notify_one();
    }

    pub fn bake_sync_now(
        &mut self,
        entities: &[Entity],
        version: u64,
        textures: &HashMap<String, Arc<BakedTextureSample>>,
        settings: &BakeSettings,
    ) {
        self.full_bake_in_flight = false;
        self.target_version.store(version, Ordering::Relaxed);
        *self.pending_job.0.lock().unwrap() = None;
        *self.ready_payload.lock().unwrap() = None;
        self.pending_upload = None;
        let payload = LightmapBaker::bake_scene_with_settings(entities, version, textures, settings);
        *self.worker_last_payload.lock().unwrap() = Some(payload.clone());
        self.upload_payload(payload);
    }

    fn upload_payload(&mut self, payload: BakedAtlasPayload) {
        self.ensure_gl_textures();
        if self.gl_initialized && payload.layers > 0 {
            unsafe {
                gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.direct_tex);
                if self.allocated_layers != payload.layers {
                    gl::TexImage3D(
                        gl::TEXTURE_2D_ARRAY,
                        0,
                        gl::RGBA16F as i32,
                        LIGHTMAP_ATLAS_SIZE as i32,
                        LIGHTMAP_ATLAS_SIZE as i32,
                        payload.layers as i32,
                        0,
                        gl::RGBA,
                        gl::FLOAT,
                        payload.direct_rgba.as_ptr() as *const c_void,
                    );
                } else {
                    gl::TexSubImage3D(
                        gl::TEXTURE_2D_ARRAY,
                        0,
                        0,
                        0,
                        0,
                        LIGHTMAP_ATLAS_SIZE as i32,
                        LIGHTMAP_ATLAS_SIZE as i32,
                        payload.layers as i32,
                        gl::RGBA,
                        gl::FLOAT,
                        payload.direct_rgba.as_ptr() as *const c_void,
                    );
                }

                gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.sky_tex);
                if self.allocated_layers != payload.layers {
                    gl::TexImage3D(
                        gl::TEXTURE_2D_ARRAY,
                        0,
                        gl::RGBA8 as i32,
                        LIGHTMAP_ATLAS_SIZE as i32,
                        LIGHTMAP_ATLAS_SIZE as i32,
                        payload.layers as i32,
                        0,
                        gl::RGBA,
                        gl::UNSIGNED_BYTE,
                        payload.sky_rgba.as_ptr() as *const c_void,
                    );
                    self.allocated_layers = payload.layers;
                } else {
                    gl::TexSubImage3D(
                        gl::TEXTURE_2D_ARRAY,
                        0,
                        0,
                        0,
                        0,
                        LIGHTMAP_ATLAS_SIZE as i32,
                        LIGHTMAP_ATLAS_SIZE as i32,
                        payload.layers as i32,
                        gl::RGBA,
                        gl::UNSIGNED_BYTE,
                        payload.sky_rgba.as_ptr() as *const c_void,
                    );
                }
                gl::BindTexture(gl::TEXTURE_2D_ARRAY, 0);

                for sub_idx in 0..10 {
                    let (dims, _, _, ref data) = payload.sub_probes[sub_idx];
                    let [px, py, pz] = dims;
                    if px > 0 && py > 0 && pz > 0 && !data.is_empty() {
                        gl::BindTexture(gl::TEXTURE_3D, self.probe_texs[sub_idx]);
                        if self.allocated_sub_probe_dims[sub_idx] != dims {
                            gl::TexImage3D(
                                gl::TEXTURE_3D,
                                0,
                                gl::RGBA16F as i32,
                                px as i32,
                                py as i32,
                                pz as i32,
                                0,
                                gl::RGBA,
                                gl::FLOAT,
                                data.as_ptr() as *const c_void,
                            );
                            self.allocated_sub_probe_dims[sub_idx] = dims;
                        } else {
                            gl::TexSubImage3D(
                                gl::TEXTURE_3D,
                                0,
                                0,
                                0,
                                0,
                                px as i32,
                                py as i32,
                                pz as i32,
                                gl::RGBA,
                                gl::FLOAT,
                                data.as_ptr() as *const c_void,
                            );
                        }
                    }
                }
                gl::BindTexture(gl::TEXTURE_3D, 0);
            }
        }
        for sub_idx in 0..10 {
            let (dims, bmin, bmax, _) = payload.sub_probes[sub_idx];
            self.sub_probe_bounds[sub_idx] = (bmin, bmax);
            self.sub_has_probes[sub_idx] = dims[0] > 0;
        }
        self.probe_tex = self.probe_texs[0];
        self.allocated_probe_dims = self.allocated_sub_probe_dims[0];
        self.probe_bounds_min = payload.probe_min;
        self.probe_bounds_max = payload.probe_max;
        self.has_probes = payload.probe_dims[0] > 0;
        self.baked_version = payload.version;
        self.layout = payload.layout.clone();
        self.last_payload = Some(payload);
    }

    pub fn begin_staged_upload(&mut self, payload: BakedAtlasPayload, is_inc: bool) {
        self.ensure_gl_textures();
        self.pending_upload = Some(PendingGpuUpload {
            payload,
            is_inc,
            next_layer: 0,
            next_strip_y: 0,
            next_probe_sub: 0,
            staging_allocated: false,
        });
    }

    #[inline]
    pub fn has_pending_upload(&self) -> bool {
        self.pending_upload.is_some()
    }

    #[inline]
    pub fn pending_layout_info(&self) -> Option<(&LightmapLayout, bool)> {
        self.pending_upload
            .as_ref()
            .map(|u| (&u.payload.layout, !u.is_inc))
    }

    pub fn step_staged_upload(&mut self) -> bool {
        let Some(ref mut job) = self.pending_upload else {
            return false;
        };
        let aw = LIGHTMAP_ATLAS_SIZE;
        let layers = job.payload.layers;
        if job.is_inc {
            if self.gl_initialized && layers > 0 {
                unsafe {
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.staging_direct_tex);
                    if self.staging_allocated_layers != layers {
                        gl::TexImage3D(
                            gl::TEXTURE_2D_ARRAY,
                            0,
                            gl::RGBA16F as i32,
                            aw as i32,
                            aw as i32,
                            layers as i32,
                            0,
                            gl::RGBA,
                            gl::FLOAT,
                            job.payload.direct_rgba.as_ptr() as *const c_void,
                        );
                    } else {
                        gl::TexSubImage3D(
                            gl::TEXTURE_2D_ARRAY,
                            0,
                            0,
                            0,
                            0,
                            aw as i32,
                            aw as i32,
                            layers as i32,
                            gl::RGBA,
                            gl::FLOAT,
                            job.payload.direct_rgba.as_ptr() as *const c_void,
                        );
                    }
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.staging_sky_tex);
                    if self.staging_allocated_layers != layers {
                        gl::TexImage3D(
                            gl::TEXTURE_2D_ARRAY,
                            0,
                            gl::RGBA8 as i32,
                            aw as i32,
                            aw as i32,
                            layers as i32,
                            0,
                            gl::RGBA,
                            gl::UNSIGNED_BYTE,
                            job.payload.sky_rgba.as_ptr() as *const c_void,
                        );
                        self.staging_allocated_layers = layers;
                    } else {
                        gl::TexSubImage3D(
                            gl::TEXTURE_2D_ARRAY,
                            0,
                            0,
                            0,
                            0,
                            aw as i32,
                            aw as i32,
                            layers as i32,
                            gl::RGBA,
                            gl::UNSIGNED_BYTE,
                            job.payload.sky_rgba.as_ptr() as *const c_void,
                        );
                    }
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, 0);

                    for sub_idx in 0..10 {
                        let (dims, _, _, ref data) = job.payload.sub_probes[sub_idx];
                        let [px, py, pz] = dims;
                        if px > 0 && py > 0 && pz > 0 && !data.is_empty() {
                            gl::BindTexture(gl::TEXTURE_3D, self.staging_probe_texs[sub_idx]);
                            if self.staging_allocated_sub_probe_dims[sub_idx] != dims {
                                gl::TexImage3D(
                                    gl::TEXTURE_3D,
                                    0,
                                    gl::RGBA16F as i32,
                                    px as i32,
                                    py as i32,
                                    pz as i32,
                                    0,
                                    gl::RGBA,
                                    gl::FLOAT,
                                    data.as_ptr() as *const c_void,
                                );
                                self.staging_allocated_sub_probe_dims[sub_idx] = dims;
                            } else {
                                gl::TexSubImage3D(
                                    gl::TEXTURE_3D,
                                    0,
                                    0,
                                    0,
                                    0,
                                    px as i32,
                                    py as i32,
                                    pz as i32,
                                    gl::RGBA,
                                    gl::FLOAT,
                                    data.as_ptr() as *const c_void,
                                );
                            }
                        }
                    }
                    gl::BindTexture(gl::TEXTURE_3D, 0);
                }
            }
            job.staging_allocated = true;
            job.next_layer = layers.max(1);
            job.next_strip_y = 0;
            job.next_probe_sub = 10;
            return true;
        }
        if self.gl_initialized && layers > 0 {
            if !job.staging_allocated {
                unsafe {
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.staging_direct_tex);
                    if self.staging_allocated_layers != layers {
                        gl::TexImage3D(
                            gl::TEXTURE_2D_ARRAY,
                            0,
                            gl::RGBA16F as i32,
                            aw as i32,
                            aw as i32,
                            layers as i32,
                            0,
                            gl::RGBA,
                            gl::FLOAT,
                            std::ptr::null(),
                        );
                    }
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.staging_sky_tex);
                    if self.staging_allocated_layers != layers {
                        gl::TexImage3D(
                            gl::TEXTURE_2D_ARRAY,
                            0,
                            gl::RGBA8 as i32,
                            aw as i32,
                            aw as i32,
                            layers as i32,
                            0,
                            gl::RGBA,
                            gl::UNSIGNED_BYTE,
                            std::ptr::null(),
                        );
                        self.staging_allocated_layers = layers;
                    }
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, 0);
                }
                job.staging_allocated = true;
                return false;
            }

            if job.next_layer < layers {
                let strip_h = LIGHTMAP_UPLOAD_STRIP_ROWS.min(aw - job.next_strip_y);
                let row_floats = aw as usize * 4;
                let layer_floats = aw as usize * row_floats;
                let offset =
                    job.next_layer as usize * layer_floats + job.next_strip_y as usize * row_floats;
                unsafe {
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.staging_direct_tex);
                    gl::TexSubImage3D(
                        gl::TEXTURE_2D_ARRAY,
                        0,
                        0,
                        job.next_strip_y as i32,
                        job.next_layer as i32,
                        aw as i32,
                        strip_h as i32,
                        1,
                        gl::RGBA,
                        gl::FLOAT,
                        job.payload.direct_rgba[offset..].as_ptr() as *const c_void,
                    );
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.staging_sky_tex);
                    gl::TexSubImage3D(
                        gl::TEXTURE_2D_ARRAY,
                        0,
                        0,
                        job.next_strip_y as i32,
                        job.next_layer as i32,
                        aw as i32,
                        strip_h as i32,
                        1,
                        gl::RGBA,
                        gl::UNSIGNED_BYTE,
                        job.payload.sky_rgba[offset..].as_ptr() as *const c_void,
                    );
                    gl::BindTexture(gl::TEXTURE_2D_ARRAY, 0);
                }
                job.next_strip_y += strip_h;
                if job.next_strip_y >= aw {
                    job.next_strip_y = 0;
                    job.next_layer += 1;
                }
                return false;
            }

            if job.next_probe_sub < 10 {
                let mut uploaded_now = 0usize;
                while job.next_probe_sub < 10 && uploaded_now < 3 {
                    let sub_idx = job.next_probe_sub;
                    let (dims, _, _, ref data) = job.payload.sub_probes[sub_idx];
                    let [px, py, pz] = dims;
                    if px > 0 && py > 0 && pz > 0 && !data.is_empty() {
                        unsafe {
                            gl::BindTexture(gl::TEXTURE_3D, self.staging_probe_texs[sub_idx]);
                            if self.staging_allocated_sub_probe_dims[sub_idx] != dims {
                                gl::TexImage3D(
                                    gl::TEXTURE_3D,
                                    0,
                                    gl::RGBA16F as i32,
                                    px as i32,
                                    py as i32,
                                    pz as i32,
                                    0,
                                    gl::RGBA,
                                    gl::FLOAT,
                                    data.as_ptr() as *const c_void,
                                );
                                self.staging_allocated_sub_probe_dims[sub_idx] = dims;
                            } else {
                                gl::TexSubImage3D(
                                    gl::TEXTURE_3D,
                                    0,
                                    0,
                                    0,
                                    0,
                                    px as i32,
                                    py as i32,
                                    pz as i32,
                                    gl::RGBA,
                                    gl::FLOAT,
                                    data.as_ptr() as *const c_void,
                                );
                            }
                            gl::BindTexture(gl::TEXTURE_3D, 0);
                        }
                        uploaded_now += 1;
                    }
                    job.next_probe_sub += 1;
                }
                return job.next_probe_sub >= 10;
            }
            return true;
        }

        if !job.staging_allocated {
            job.staging_allocated = true;
            return false;
        }
        if job.next_layer < layers.max(1) {
            job.next_strip_y += LIGHTMAP_UPLOAD_STRIP_ROWS;
            if job.next_strip_y >= aw {
                job.next_strip_y = 0;
                job.next_layer += 1;
            }
            return false;
        }
        job.next_probe_sub = 10;
        true
    }

    pub fn commit_staged_upload(&mut self) -> Option<bool> {
        let job = self.pending_upload.take()?;
        let payload = job.payload;
        if self.gl_initialized {
            std::mem::swap(&mut self.direct_tex, &mut self.staging_direct_tex);
            std::mem::swap(&mut self.sky_tex, &mut self.staging_sky_tex);
            std::mem::swap(&mut self.probe_texs, &mut self.staging_probe_texs);
            std::mem::swap(&mut self.allocated_layers, &mut self.staging_allocated_layers);
            std::mem::swap(
                &mut self.allocated_sub_probe_dims,
                &mut self.staging_allocated_sub_probe_dims,
            );
        }
        for sub_idx in 0..10 {
            let (dims, bmin, bmax, _) = payload.sub_probes[sub_idx];
            self.sub_probe_bounds[sub_idx] = (bmin, bmax);
            self.sub_has_probes[sub_idx] = dims[0] > 0;
        }
        self.probe_tex = self.probe_texs[0];
        self.allocated_probe_dims = self.allocated_sub_probe_dims[0];
        self.probe_bounds_min = payload.probe_min;
        self.probe_bounds_max = payload.probe_max;
        self.has_probes = payload.probe_dims[0] > 0;
        self.baked_version = payload.version;
        self.layout = payload.layout.clone();
        self.last_payload = Some(payload);
        Some(!job.is_inc)
    }

    pub fn poll_staged(&mut self) -> LightmapPollStatus {
        let payload_opt = self.ready_payload.lock().unwrap().take();
        let mut started_new = None;
        if let Some((payload, is_inc, is_prelim)) = payload_opt {
            if payload.version >= self.target_version.load(Ordering::Relaxed) {
                if !is_inc && !is_prelim {
                    self.full_bake_in_flight = false;
                }
                let effective_is_inc = is_inc || (self.baked_version == payload.version);
                if !self.gl_initialized || self.baked_version == 0 {
                    self.pending_upload = None;
                    let ver = payload.version;
                    self.upload_payload(payload);
                    return LightmapPollStatus::CommittedImmediate {
                        needs_recompile: !effective_is_inc && ver > 0,
                    };
                }
                let ver = payload.version;
                self.begin_staged_upload(payload, effective_is_inc);
                started_new = Some((ver, !effective_is_inc));
            }
        }

        if self.pending_upload.is_some() {
            let ready = self.step_staged_upload();
            if let Some((ver, needs_recompile)) = started_new {
                if !ready {
                    return LightmapPollStatus::NewUploadStarted {
                        version: ver,
                        needs_recompile,
                    };
                }
            }
            if ready {
                let needs_recompile = self
                    .pending_upload
                    .as_ref()
                    .map_or(false, |u| !u.is_inc);
                return LightmapPollStatus::ReadyToCommit { needs_recompile };
            }
            return LightmapPollStatus::UploadingInProgress;
        }

        LightmapPollStatus::Idle
    }

    pub fn clear(&mut self) {
        self.baked_version = 0;
        self.full_bake_in_flight = false;
        self.has_probes = false;
        self.sub_has_probes = [false; 10];
        self.layout = LightmapLayout::empty();
        self.last_payload = None;
        self.pending_upload = None;
        *self.worker_last_payload.lock().unwrap() = None;
        *self.pending_job.0.lock().unwrap() = None;
        *self.ready_payload.lock().unwrap() = None;
    }
}

impl Drop for LightmapManager {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.pending_job.1.notify_all();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        if self.gl_initialized && gl::DeleteTextures::is_loaded() {
            unsafe {
                gl::DeleteTextures(1, &self.direct_tex);
                gl::DeleteTextures(1, &self.sky_tex);
                gl::DeleteTextures(10, self.probe_texs.as_ptr());
                gl::DeleteTextures(1, &self.staging_direct_tex);
                gl::DeleteTextures(1, &self.staging_sky_tex);
                gl::DeleteTextures(10, self.staging_probe_texs.as_ptr());
            }
            self.gl_initialized = false;
        }
    }
}
