use glam::{Quat, Vec2, Vec3};
use std::collections::{HashMap, HashSet};

use super::entity::{default_face_uv_axes, Entity};
use crate::math::quat_is_axis_aligned;
use crate::render::{LightmapLayout, TextureManager, Vertex};

pub type BatchKey = (u32, i32, bool); // (tex_id, mode, is_transparent)

const PLANE_BIN_SIZE: f32 = 0.005;

// (plane_ax, sign, opp_idx, u_ax, v_ax)
const FACE_AXES_META: [(usize, f32, usize, usize, usize); 6] = [
    (0, 1.0, 1, 2, 1),  // 0: +X
    (0, -1.0, 0, 2, 1), // 1: -X
    (1, 1.0, 3, 0, 2),  // 2: +Y
    (1, -1.0, 2, 0, 2), // 3: -Y
    (2, 1.0, 5, 0, 1),  // 4: +Z
    (2, -1.0, 4, 0, 1), // 5: -Z
];

#[derive(Clone, Copy, Debug)]
pub struct FaceClipRect {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
    pub recessed: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct MirrorSkyRectSpec {
    pub rect: FaceClipRect,
    pub max_inset_u0: f32,
    pub max_inset_u1: f32,
    pub max_inset_v0: f32,
    pub max_inset_v1: f32,
}

#[derive(Clone, Copy)]
pub struct FacePlaneMeta {
    pub is_opaque: bool,
    pub is_visible_trans: bool,
    pub area: f32,
    pub density: f32,
    pub has_texture: bool,
    pub is_tiling: bool,
    pub mat_hash: u64,
}

#[inline]
fn hash_face_material(
    color: &[f32; 6],
    density: f32,
    reflectivity: f32,
    tex_path: Option<&str>,
    is_tiling: bool,
) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mix_u32 = |h: &mut u64, v: u32| {
        for b in v.to_le_bytes() {
            *h ^= b as u64;
            *h = h.wrapping_mul(0x100000001b3);
        }
    };
    for &c in color {
        mix_u32(&mut h, (c * 1000.0).round() as i32 as u32);
    }
    mix_u32(&mut h, (density * 1000.0).round() as i32 as u32);
    mix_u32(&mut h, (reflectivity * 1000.0).round() as i32 as u32);
    mix_u32(&mut h, if is_tiling { 1 } else { 0 });
    if let Some(tp) = tex_path {
        for &b in tp.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

#[derive(Clone)]
pub struct EntityPlaneMeta {
    pub uid: String,
    pub subspace: u8,
    pub min: Vec3,
    pub max: Vec3,
    pub max_dim: f32,
    pub is_door_member: bool,
    pub faces: [FacePlaneMeta; 6],
}

pub struct PlaneIndex {
    pub metas: Vec<EntityPlaneMeta>,
    bins: HashMap<(usize, i32), Vec<usize>>,
}

impl PlaneIndex {
    #[inline]
    fn bin_of(val: f32) -> i32 {
        (val / PLANE_BIN_SIZE).round() as i32
    }

    pub fn collect_door_groups(entities: &[Entity]) -> HashSet<String> {
        let mut set = HashSet::new();
        for e in entities {
            if e.is_door {
                if let Some(gid) = &e.group_id {
                    set.insert(gid.clone());
                }
            }
        }
        set
    }

    pub fn build_entity_meta(
        ent: &Entity,
        door_groups: &HashSet<String>,
        texture_manager: &TextureManager,
    ) -> EntityPlaneMeta {
        let (mn, mx) = ent.get_aabb();
        let s = ent.scale;
        let is_door_member = ent.is_door
            || ent
                .group_id
                .as_ref()
                .map_or(false, |gid| door_groups.contains(gid));

        let mut faces = [FacePlaneMeta {
            is_opaque: true,
            is_visible_trans: false,
            area: 0.0,
            density: 1.0,
            has_texture: false,
            is_tiling: false,
            mat_hash: 0,
        }; 6];

        for c_idx in 0..6 {
            let alpha = ent.faces_colors[c_idx][3];
            let tex_opt = ent.faces_textures[c_idx]
                .as_deref()
                .filter(|tp| !texture_manager.is_audio_texture(tp));
            let has_alpha_tex = tex_opt.map_or(false, |tp| {
                texture_manager
                    .get_texture_info(tp)
                    .map_or(true, |info| info.has_alpha)
            });
            let is_opaque = ent.density >= 0.99 && alpha >= 0.99 && !has_alpha_tex;
            let is_visible_trans = !is_opaque && alpha >= 0.01;
            let (_, _, _, u_ax, v_ax) = FACE_AXES_META[c_idx];
            let is_tiling = ent.faces_tiling[c_idx];
            faces[c_idx] = FacePlaneMeta {
                is_opaque,
                is_visible_trans,
                area: (s[u_ax] * s[v_ax]).max(0.0),
                density: ent.density,
                has_texture: tex_opt.is_some(),
                is_tiling,
                mat_hash: hash_face_material(
                    &ent.faces_colors[c_idx],
                    ent.density,
                    ent.faces_reflectivity[c_idx],
                    tex_opt,
                    is_tiling,
                ),
            };
        }

        EntityPlaneMeta {
            uid: ent.uid.clone(),
            subspace: ent.subspace,
            min: mn,
            max: mx,
            max_dim: s.max_element(),
            is_door_member,
            faces,
        }
    }

    pub fn build_from_entities(
        entities: &[Entity],
        door_groups: &HashSet<String>,
        texture_manager: &TextureManager,
    ) -> Self {
        let mut metas = Vec::with_capacity(entities.len());
        let mut bins: HashMap<(usize, i32), Vec<usize>> = HashMap::with_capacity(entities.len() * 4);

        for ent in entities {
            if ent.is_hole
                || ent.is_portal
                || ent.is_animating
                || ent.is_poly()
                || !ent.is_identity_rot()
            {
                continue;
            }
            let meta = Self::build_entity_meta(ent, door_groups, texture_manager);
            let idx = metas.len();
            for ax in 0..3 {
                let b0 = Self::bin_of(meta.min[ax]);
                let b1 = Self::bin_of(meta.max[ax]);
                bins.entry((ax, b0)).or_default().push(idx);
                if b1 != b0 {
                    bins.entry((ax, b1)).or_default().push(idx);
                }
            }
            metas.push(meta);
        }

        Self { metas, bins }
    }
}

#[inline]
fn subtract_rect_list(
    rects: &mut Vec<FaceClipRect>,
    cut_u0: f32,
    cut_v0: f32,
    cut_u1: f32,
    cut_v1: f32,
    eps_u: f32,
    eps_v: f32,
) {
    let mut i = 0;
    let mut new_parts: Vec<FaceClipRect> = Vec::new();
    while i < rects.len() {
        let r = rects[i];
        if cut_u1 <= r.u0 + eps_u
            || cut_u0 >= r.u1 - eps_u
            || cut_v1 <= r.v0 + eps_v
            || cut_v0 >= r.v1 - eps_v
        {
            i += 1;
            continue;
        }
        let ix0 = cut_u0.max(r.u0);
        let ix1 = cut_u1.min(r.u1);
        let iy0 = cut_v0.max(r.v0);
        let iy1 = cut_v1.min(r.v1);
        if ix1 - ix0 <= eps_u || iy1 - iy0 <= eps_v {
            i += 1;
            continue;
        }

        rects.swap_remove(i);
        if ix0 - r.u0 > eps_u {
            new_parts.push(FaceClipRect { u0: r.u0, v0: r.v0, u1: ix0, v1: r.v1, recessed: r.recessed });
        }
        if r.u1 - ix1 > eps_u {
            new_parts.push(FaceClipRect { u0: ix1, v0: r.v0, u1: r.u1, v1: r.v1, recessed: r.recessed });
        }
        if iy0 - r.v0 > eps_v {
            new_parts.push(FaceClipRect { u0: ix0, v0: r.v0, u1: ix1, v1: iy0, recessed: r.recessed });
        }
        if r.v1 - iy1 > eps_v {
            new_parts.push(FaceClipRect { u0: ix0, v0: iy1, u1: ix1, v1: r.v1, recessed: r.recessed });
        }
    }
    if !new_parts.is_empty() {
        rects.extend(new_parts);
    }
}

#[inline]
fn mark_recess_rect_list(
    rects: &mut Vec<FaceClipRect>,
    rec_u0: f32,
    rec_v0: f32,
    rec_u1: f32,
    rec_v1: f32,
    eps_u: f32,
    eps_v: f32,
) {
    let mut i = 0;
    let mut new_parts: Vec<FaceClipRect> = Vec::new();
    let orig_len = rects.len();
    while i < orig_len {
        let r = rects[i];
        if r.recessed
            || rec_u1 <= r.u0 + eps_u
            || rec_u0 >= r.u1 - eps_u
            || rec_v1 <= r.v0 + eps_v
            || rec_v0 >= r.v1 - eps_v
        {
            i += 1;
            continue;
        }
        let ix0 = rec_u0.max(r.u0);
        let ix1 = rec_u1.min(r.u1);
        let iy0 = rec_v0.max(r.v0);
        let iy1 = rec_v1.min(r.v1);
        if ix1 - ix0 <= eps_u || iy1 - iy0 <= eps_v {
            i += 1;
            continue;
        }

        rects[i] = FaceClipRect { u0: ix0, v0: iy0, u1: ix1, v1: iy1, recessed: true };
        if ix0 - r.u0 > eps_u {
            new_parts.push(FaceClipRect { u0: r.u0, v0: r.v0, u1: ix0, v1: r.v1, recessed: false });
        }
        if r.u1 - ix1 > eps_u {
            new_parts.push(FaceClipRect { u0: ix1, v0: r.v0, u1: r.u1, v1: r.v1, recessed: false });
        }
        if iy0 - r.v0 > eps_v {
            new_parts.push(FaceClipRect { u0: ix0, v0: r.v0, u1: ix1, v1: iy0, recessed: false });
        }
        if r.v1 - iy1 > eps_v {
            new_parts.push(FaceClipRect { u0: ix0, v0: iy1, u1: ix1, v1: r.v1, recessed: false });
        }
        i += 1;
    }
    if !new_parts.is_empty() {
        rects.extend(new_parts);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn clip_axis_aligned_face_against_meta<'a, I>(
    our_meta: &EntityPlaneMeta,
    c_idx: usize,
    c1: Vec3,
    u_vec: Vec3,
    v_vec: Vec3,
    candidates: I,
) -> Vec<FaceClipRect>
where
    I: Iterator<Item = &'a EntityPlaneMeta>,
{
    let (plane_ax, sign, opp_idx, u_ax, v_ax) = FACE_AXES_META[c_idx];
    let (u_len_signed, v_len_signed, swapped_uv) =
        if u_vec[u_ax].abs() >= 1e-6 && v_vec[v_ax].abs() >= 1e-6 {
            (u_vec[u_ax], v_vec[v_ax], false)
        } else if v_vec[u_ax].abs() >= 1e-6 && u_vec[v_ax].abs() >= 1e-6 {
            (v_vec[u_ax], u_vec[v_ax], true)
        } else {
            return Vec::new();
        };

    let eps_u = (0.0004 / u_len_signed.abs()).clamp(1e-5, 0.05);
    let eps_v = (0.0004 / v_len_signed.abs()).clamp(1e-5, 0.05);

    let our_face = our_meta.faces[c_idx];
    let our_plane = if sign > 0.0 { our_meta.max[plane_ax] } else { our_meta.min[plane_ax] };
    let our_u0 = our_meta.min[u_ax];
    let our_u1 = our_meta.max[u_ax];
    let our_v0 = our_meta.min[v_ax];
    let our_v1 = our_meta.max[v_ax];

    let mut rects = vec![FaceClipRect {
        u0: 0.0,
        v0: 0.0,
        u1: 1.0,
        v1: 1.0,
        recessed: false,
    }];
    let mut recess_clips: Vec<(f32, f32, f32, f32)> = Vec::new();

    for other in candidates {
        if other.uid == our_meta.uid || other.subspace != our_meta.subspace {
            continue;
        }
        let ou0 = other.min[u_ax];
        let ou1 = other.max[u_ax];
        let ov0 = other.min[v_ax];
        let ov1 = other.max[v_ax];
        if ou1 <= our_u0 + 0.0003
            || ou0 >= our_u1 - 0.0003
            || ov1 <= our_v0 + 0.0003
            || ov0 >= our_v1 - 0.0003
        {
            continue;
        }

        let tu0 = (ou0 - c1[u_ax]) / u_len_signed;
        let tu1 = (ou1 - c1[u_ax]) / u_len_signed;
        let cu0 = tu0.min(tu1).max(0.0);
        let cu1 = tu0.max(tu1).min(1.0);
        if cu1 - cu0 <= eps_u {
            continue;
        }
        let tv0 = (ov0 - c1[v_ax]) / v_len_signed;
        let tv1 = (ov1 - c1[v_ax]) / v_len_signed;
        let cv0 = tv0.min(tv1).max(0.0);
        let cv1 = tv0.max(tv1).min(1.0);
        if cv1 - cv0 <= eps_v {
            continue;
        }

        // 1. Противоположное примыкание (скрытая грань встык)
        let other_opp_plane = if sign > 0.0 { other.min[plane_ax] } else { other.max[plane_ax] };
        if (other_opp_plane - our_plane).abs() <= 0.004
            && (!other.is_door_member || our_meta.is_door_member)
        {
            let other_opp = other.faces[opp_idx];
            if our_face.is_opaque && other_opp.is_opaque {
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return rects;
                }
            } else if our_face.is_visible_trans
                && other_opp.is_visible_trans
                && !our_meta.is_door_member
                && !other.is_door_member
                && our_face.mat_hash == other_opp.mat_hash
                && (!our_face.has_texture || our_face.is_tiling)
            {
                // Смежные блоки воды/полупрозрачной среды с одинаковым материалом сливаются без внутреннего шва
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return rects;
                }
            } else if our_face.is_visible_trans
                && (!our_meta.is_door_member || other.is_door_member)
                && (other_opp.is_opaque
                    || (other_opp.is_visible_trans
                        && (our_face.density < other_opp.density - 0.01
                            || ((our_face.density - other_opp.density).abs() <= 0.01
                                && (our_face.area < other_opp.area - 1e-4
                                    || ((our_face.area - other_opp.area).abs() <= 1e-4
                                        && our_meta.uid < other.uid))))))
            {
                // Утапливаем полупрозрачную грань на границе с непрозрачной стеной или другим стеклом для исключения Z-fighting
                recess_clips.push((cu0, cv0, cu1, cv1));
            }
        }

        // 2. Компланарное перекрытие (одна и та же плоскость и нормаль)
        let other_same = other.faces[c_idx];
        if !other_same.is_opaque && !other_same.is_visible_trans {
            continue;
        }
        let other_same_plane = if sign > 0.0 { other.max[plane_ax] } else { other.min[plane_ax] };
        let diff_along_norm = (other_same_plane - our_plane) * sign;
        if diff_along_norm < -0.003 || diff_along_norm > 0.004 {
            continue;
        }

        if our_meta.is_door_member && !other.is_door_member {
            // Дверь заехала в стену: стена всегда имеет приоритет
            if other_same.is_opaque {
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return rects;
                }
            } else if !our_face.is_opaque {
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return rects;
                }
            } else if diff_along_norm >= -0.002 {
                recess_clips.push((cu0, cv0, cu1, cv1));
            }
            continue;
        }

        if !our_meta.is_door_member && other.is_door_member {
            // Стена никогда не вырезается дверью
            continue;
        }

        // Оба стены или оба двери: побеждает выступающая вперёд (или бОльшая по площади) поверхность
        let other_wins = if diff_along_norm > 0.0005 {
            other_same.is_opaque || !our_face.is_opaque
        } else if diff_along_norm < -0.0005 {
            false
        } else {
            let area_diff = other_same.area - our_face.area;
            if area_diff > 1e-4 {
                true
            } else if area_diff < -1e-4 {
                false
            } else if (other.max_dim - our_meta.max_dim).abs() > 1e-4 {
                other.max_dim > our_meta.max_dim
            } else {
                other.uid > our_meta.uid
            }
        };

        if other_wins {
            if other_same.is_opaque || !our_face.is_opaque {
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return rects;
                }
            } else {
                recess_clips.push((cu0, cv0, cu1, cv1));
            }
        }

        if rects.len() > 48 {
            break;
        }
    }

    for (ru0, rv0, ru1, rv1) in recess_clips {
        if rects.len() > 64 {
            break;
        }
        mark_recess_rect_list(&mut rects, ru0, rv0, ru1, rv1, eps_u, eps_v);
    }

    if swapped_uv {
        for r in &mut rects {
            std::mem::swap(&mut r.u0, &mut r.v0);
            std::mem::swap(&mut r.u1, &mut r.v1);
        }
    }

    rects
}

/// Расширенная обрезка грани для `ChunkMeshBuilder`: возвращает `(FaceClipRect, seal_pads)`,
/// где `seal_pads = [du0, dv0, du1, dv1]` задаёт безопасный нахлёст (до 4 мм) внутрь примыкающих
/// перпендикулярных непрозрачных стен, устраняющий субпиксельные щели и T-стыки на углах.
#[allow(clippy::too_many_arguments)]
pub fn clip_axis_aligned_face_against_meta_sealed<'a, I>(
    our_meta: &EntityPlaneMeta,
    c_idx: usize,
    c1: Vec3,
    u_vec: Vec3,
    v_vec: Vec3,
    candidates: I,
) -> Vec<(FaceClipRect, [f32; 4])>
where
    I: Iterator<Item = &'a EntityPlaneMeta> + Clone,
{
    clip_axis_aligned_face_against_meta_sealed_ex(
        our_meta,
        c_idx,
        c1,
        u_vec,
        v_vec,
        candidates.clone(),
        candidates,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn clip_axis_aligned_face_against_meta_sealed_ex<'a, I, B>(
    our_meta: &EntityPlaneMeta,
    c_idx: usize,
    c1: Vec3,
    u_vec: Vec3,
    v_vec: Vec3,
    candidates: I,
    butt_candidates: B,
) -> Vec<(FaceClipRect, [f32; 4])>
where
    I: Iterator<Item = &'a EntityPlaneMeta>,
    B: Iterator<Item = &'a EntityPlaneMeta>,
{
    let (plane_ax, sign, opp_idx, u_ax, v_ax) = FACE_AXES_META[c_idx];
    let (u_len_signed, v_len_signed, swapped_uv) =
        if u_vec[u_ax].abs() >= 1e-6 && v_vec[v_ax].abs() >= 1e-6 {
            (u_vec[u_ax], v_vec[v_ax], false)
        } else if v_vec[u_ax].abs() >= 1e-6 && u_vec[v_ax].abs() >= 1e-6 {
            (v_vec[u_ax], u_vec[v_ax], true)
        } else {
            return Vec::new();
        };

    let u_len_abs = u_len_signed.abs();
    let v_len_abs = v_len_signed.abs();
    let eps_u = (0.0004 / u_len_abs).clamp(1e-5, 0.05);
    let eps_v = (0.0004 / v_len_abs).clamp(1e-5, 0.05);

    let our_face = our_meta.faces[c_idx];
    let our_plane = if sign > 0.0 { our_meta.max[plane_ax] } else { our_meta.min[plane_ax] };
    let our_u0 = our_meta.min[u_ax];
    let our_u1 = our_meta.max[u_ax];
    let our_v0 = our_meta.min[v_ax];
    let our_v1 = our_meta.max[v_ax];

    let mut rects = vec![FaceClipRect {
        u0: 0.0,
        v0: 0.0,
        u1: 1.0,
        v1: 1.0,
        recessed: false,
    }];
    let mut recess_clips: Vec<(f32, f32, f32, f32)> = Vec::new();
    let mut opp_cuts: Vec<(f32, f32, f32, f32)> = Vec::new();
    let max_pad_u = 0.004 / u_len_abs;
    let max_pad_v = 0.004 / v_len_abs;

    for other in candidates {
        if other.uid == our_meta.uid || other.subspace != our_meta.subspace {
            continue;
        }
        let ou0 = other.min[u_ax];
        let ou1 = other.max[u_ax];
        let ov0 = other.min[v_ax];
        let ov1 = other.max[v_ax];
        if ou1 <= our_u0 + 0.0003
            || ou0 >= our_u1 - 0.0003
            || ov1 <= our_v0 + 0.0003
            || ov0 >= our_v1 - 0.0003
        {
            continue;
        }

        let tu0 = (ou0 - c1[u_ax]) / u_len_signed;
        let tu1 = (ou1 - c1[u_ax]) / u_len_signed;
        let cu0 = tu0.min(tu1).max(0.0);
        let cu1 = tu0.max(tu1).min(1.0);
        if cu1 - cu0 <= eps_u {
            continue;
        }
        let tv0 = (ov0 - c1[v_ax]) / v_len_signed;
        let tv1 = (ov1 - c1[v_ax]) / v_len_signed;
        let cv0 = tv0.min(tv1).max(0.0);
        let cv1 = tv0.max(tv1).min(1.0);
        if cv1 - cv0 <= eps_v {
            continue;
        }

        let other_opp_plane = if sign > 0.0 { other.min[plane_ax] } else { other.max[plane_ax] };
        if (other_opp_plane - our_plane).abs() <= 0.004
            && (!other.is_door_member || our_meta.is_door_member)
        {
            let other_opp = other.faces[opp_idx];
            if our_face.is_opaque && other_opp.is_opaque {
                if !our_meta.is_door_member && !other.is_door_member {
                    opp_cuts.push((cu0, cv0, cu1, cv1));
                }
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return Vec::new();
                }
            } else if our_face.is_visible_trans
                && other_opp.is_visible_trans
                && !our_meta.is_door_member
                && !other.is_door_member
                && our_face.mat_hash == other_opp.mat_hash
                && (!our_face.has_texture || our_face.is_tiling)
            {
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return Vec::new();
                }
            } else if our_face.is_visible_trans
                && (!our_meta.is_door_member || other.is_door_member)
                && (other_opp.is_opaque
                    || (other_opp.is_visible_trans
                        && (our_face.density < other_opp.density - 0.01
                            || ((our_face.density - other_opp.density).abs() <= 0.01
                                && (our_face.area < other_opp.area - 1e-4
                                    || ((our_face.area - other_opp.area).abs() <= 1e-4
                                        && our_meta.uid < other.uid))))))
            {
                recess_clips.push((cu0, cv0, cu1, cv1));
            }
        }

        let other_same = other.faces[c_idx];
        if !other_same.is_opaque && !other_same.is_visible_trans {
            continue;
        }
        let other_same_plane = if sign > 0.0 { other.max[plane_ax] } else { other.min[plane_ax] };
        let diff_along_norm = (other_same_plane - our_plane) * sign;
        if diff_along_norm < -0.003 || diff_along_norm > 0.004 {
            continue;
        }

        if our_meta.is_door_member && !other.is_door_member {
            if other_same.is_opaque {
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return Vec::new();
                }
            } else if !our_face.is_opaque {
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return Vec::new();
                }
            } else if diff_along_norm >= -0.002 {
                recess_clips.push((cu0, cv0, cu1, cv1));
            }
            continue;
        }

        if !our_meta.is_door_member && other.is_door_member {
            continue;
        }

        let other_wins = if diff_along_norm > 0.0005 {
            other_same.is_opaque || !our_face.is_opaque
        } else if diff_along_norm < -0.0005 {
            false
        } else {
            let area_diff = other_same.area - our_face.area;
            if area_diff > 1e-4 {
                true
            } else if area_diff < -1e-4 {
                false
            } else if (other.max_dim - our_meta.max_dim).abs() > 1e-4 {
                other.max_dim > our_meta.max_dim
            } else {
                other.uid > our_meta.uid
            }
        };

        if other_wins {
            if other_same.is_opaque || !our_face.is_opaque {
                subtract_rect_list(&mut rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
                if rects.is_empty() {
                    return Vec::new();
                }
            } else {
                recess_clips.push((cu0, cv0, cu1, cv1));
            }
        }

        if rects.len() > 48 {
            break;
        }
    }

    for (ru0, rv0, ru1, rv1) in recess_clips {
        if rects.len() > 64 {
            break;
        }
        mark_recess_rect_list(&mut rects, ru0, rv0, ru1, rv1, eps_u, eps_v);
    }

    let (flip_u_dir, flip_v_dir) = (u_len_signed < 0.0, v_len_signed < 0.0);
    let mut butt_u0 = 0.0f32;
    let mut butt_u1 = 0.0f32;
    let mut butt_v0 = 0.0f32;
    let mut butt_v1 = 0.0f32;
    if our_face.is_opaque && !our_meta.is_door_member && !rects.is_empty() {
        let mut need_raw_u0 = false;
        let mut need_raw_u1 = false;
        let mut need_raw_v0 = false;
        let mut need_raw_v1 = false;
        for r in &rects {
            if r.recessed {
                continue;
            }
            if r.u0 <= eps_u {
                if flip_u_dir { need_raw_u1 = true; } else { need_raw_u0 = true; }
            }
            if r.u1 >= 1.0 - eps_u {
                if flip_u_dir { need_raw_u0 = true; } else { need_raw_u1 = true; }
            }
            if r.v0 <= eps_v {
                if flip_v_dir { need_raw_v1 = true; } else { need_raw_v0 = true; }
            }
            if r.v1 >= 1.0 - eps_v {
                if flip_v_dir { need_raw_v0 = true; } else { need_raw_v1 = true; }
            }
        }
        if need_raw_u0 || need_raw_u1 || need_raw_v0 || need_raw_v1 {
            for other in butt_candidates {
                if other.uid == our_meta.uid
                    || other.subspace != our_meta.subspace
                    || other.is_door_member
                {
                    continue;
                }
                let ext_front = if sign > 0.0 {
                    other.max[plane_ax] - our_plane
                } else {
                    our_plane - other.min[plane_ax]
                };
                if ext_front <= 0.004 {
                    continue;
                }
                let covers_plane = if sign > 0.0 {
                    other.min[plane_ax] <= our_plane + 0.002
                } else {
                    other.max[plane_ax] >= our_plane - 0.002
                };
                if !covers_plane || !other.faces.iter().all(|f| f.is_opaque) {
                    continue;
                }
                let ou0 = other.min[u_ax];
                let ou1 = other.max[u_ax];
                let ov0 = other.min[v_ax];
                let ov1 = other.max[v_ax];
                if (need_raw_u0 || need_raw_u1) && ov1 > our_v0 + 0.002 && ov0 < our_v1 - 0.002 {
                    let other_u_thick = ou1 - ou0;
                    if other_u_thick >= 0.004 {
                        if need_raw_u0 && (ou1 - our_u0).abs() <= 0.002 {
                            butt_u0 = butt_u0.max((other_u_thick * 0.25).min(0.004) / u_len_abs);
                        }
                        if need_raw_u1 && (ou0 - our_u1).abs() <= 0.002 {
                            butt_u1 = butt_u1.max((other_u_thick * 0.25).min(0.004) / u_len_abs);
                        }
                    }
                }
                if (need_raw_v0 || need_raw_v1) && ou1 > our_u0 + 0.002 && ou0 < our_u1 - 0.002 {
                    let other_v_thick = ov1 - ov0;
                    if other_v_thick >= 0.004 {
                        if need_raw_v0 && (ov1 - our_v0).abs() <= 0.002 {
                            butt_v0 = butt_v0.max((other_v_thick * 0.25).min(0.004) / v_len_abs);
                        }
                        if need_raw_v1 && (ov0 - our_v1).abs() <= 0.002 {
                            butt_v1 = butt_v1.max((other_v_thick * 0.25).min(0.004) / v_len_abs);
                        }
                    }
                }
                if (!need_raw_u0 || butt_u0 >= max_pad_u)
                    && (!need_raw_u1 || butt_u1 >= max_pad_u)
                    && (!need_raw_v0 || butt_v0 >= max_pad_v)
                    && (!need_raw_v1 || butt_v1 >= max_pad_v)
                {
                    break;
                }
            }
        }
    }

    let mut out = Vec::with_capacity(rects.len());
    for mut r in rects {
        let mut pads = [0.0f32; 4];
        if !r.recessed && our_face.is_opaque && !our_meta.is_door_member {
            if !opp_cuts.is_empty() {
                for &(cu0, cv0, cu1, cv1) in &opp_cuts {
                    if cv1 > r.v0 + eps_v && cv0 < r.v1 - eps_v {
                        if r.u0 > 0.0 && (cu1 - r.u0).abs() <= eps_u * 4.0 && cu1 > cu0 + eps_u {
                            let avail = (r.u0 - cu0).max(0.0);
                            pads[0] = pads[0].max((avail * 0.25).min(max_pad_u));
                        }
                        if r.u1 < 1.0 && (cu0 - r.u1).abs() <= eps_u * 4.0 && cu1 > cu0 + eps_u {
                            let avail = (cu1 - r.u1).max(0.0);
                            pads[2] = pads[2].max((avail * 0.25).min(max_pad_u));
                        }
                    }
                    if cu1 > r.u0 + eps_u && cu0 < r.u1 - eps_u {
                        if r.v0 > 0.0 && (cv1 - r.v0).abs() <= eps_v * 4.0 && cv1 > cv0 + eps_v {
                            let avail = (r.v0 - cv0).max(0.0);
                            pads[1] = pads[1].max((avail * 0.25).min(max_pad_v));
                        }
                        if r.v1 < 1.0 && (cv0 - r.v1).abs() <= eps_v * 4.0 && cv1 > cv0 + eps_v {
                            let avail = (cv1 - r.v1).max(0.0);
                            pads[3] = pads[3].max((avail * 0.25).min(max_pad_v));
                        }
                    }
                }
            }
            let (b_u0, b_u1) = if flip_u_dir { (butt_u1, butt_u0) } else { (butt_u0, butt_u1) };
            let (b_v0, b_v1) = if flip_v_dir { (butt_v1, butt_v0) } else { (butt_v0, butt_v1) };
            if r.u0 <= eps_u && b_u0 > 0.0 {
                pads[0] = pads[0].max(b_u0);
            }
            if r.u1 >= 1.0 - eps_u && b_u1 > 0.0 {
                pads[2] = pads[2].max(b_u1);
            }
            if r.v0 <= eps_v && b_v0 > 0.0 {
                pads[1] = pads[1].max(b_v0);
            }
            if r.v1 >= 1.0 - eps_v && b_v1 > 0.0 {
                pads[3] = pads[3].max(b_v1);
            }
        }
        if swapped_uv {
            std::mem::swap(&mut r.u0, &mut r.v0);
            std::mem::swap(&mut r.u1, &mut r.v1);
            pads.swap(0, 1);
            pads.swap(2, 3);
        }
        out.push((r, pads));
    }

    out
}

pub fn clip_face_with_plane_index_sealed(
    our_meta: &EntityPlaneMeta,
    c_idx: usize,
    c1: Vec3,
    u_vec: Vec3,
    v_vec: Vec3,
    plane_index: &PlaneIndex,
    extra_candidates: &[EntityPlaneMeta],
) -> Vec<(FaceClipRect, [f32; 4])> {
    let (plane_ax, sign, _, u_ax, v_ax) = FACE_AXES_META[c_idx];
    let our_plane = if sign > 0.0 { our_meta.max[plane_ax] } else { our_meta.min[plane_ax] };
    let base_bin = PlaneIndex::bin_of(our_plane);

    let mut matched_indices: Vec<usize> = Vec::with_capacity(16);
    for b in (base_bin - 1)..=(base_bin + 1) {
        if let Some(list) = plane_index.bins.get(&(plane_ax, b)) {
            for &m_idx in list {
                if !matched_indices.contains(&m_idx) {
                    matched_indices.push(m_idx);
                }
            }
        }
    }

    let iter = matched_indices
        .iter()
        .map(|&idx| &plane_index.metas[idx])
        .chain(extra_candidates.iter());
    let mut out = clip_axis_aligned_face_against_meta_sealed_ex(
        our_meta,
        c_idx,
        c1,
        u_vec,
        v_vec,
        iter,
        std::iter::empty(),
    );
    if out.is_empty() || !our_meta.faces[c_idx].is_opaque || our_meta.is_door_member {
        return out;
    }

    let (u_len_signed, v_len_signed, swapped_uv) =
        if u_vec[u_ax].abs() >= 1e-6 && v_vec[v_ax].abs() >= 1e-6 {
            (u_vec[u_ax], v_vec[v_ax], false)
        } else if v_vec[u_ax].abs() >= 1e-6 && u_vec[v_ax].abs() >= 1e-6 {
            (v_vec[u_ax], u_vec[v_ax], true)
        } else {
            return out;
        };

    let u_len_abs = u_len_signed.abs();
    let v_len_abs = v_len_signed.abs();
    let eps_u = (0.0004 / u_len_abs).clamp(1e-5, 0.05);
    let eps_v = (0.0004 / v_len_abs).clamp(1e-5, 0.05);
    let (flip_u_dir, flip_v_dir) = (u_len_signed < 0.0, v_len_signed < 0.0);

    let mut need_raw_u0 = false;
    let mut need_raw_u1 = false;
    let mut need_raw_v0 = false;
    let mut need_raw_v1 = false;
    for (r, _) in &out {
        if r.recessed {
            continue;
        }
        let (ru0, rv0, ru1, rv1) = if swapped_uv {
            (r.v0, r.u0, r.v1, r.u1)
        } else {
            (r.u0, r.v0, r.u1, r.v1)
        };
        if ru0 <= eps_u {
            if flip_u_dir { need_raw_u1 = true; } else { need_raw_u0 = true; }
        }
        if ru1 >= 1.0 - eps_u {
            if flip_u_dir { need_raw_u0 = true; } else { need_raw_u1 = true; }
        }
        if rv0 <= eps_v {
            if flip_v_dir { need_raw_v1 = true; } else { need_raw_v0 = true; }
        }
        if rv1 >= 1.0 - eps_v {
            if flip_v_dir { need_raw_v0 = true; } else { need_raw_v1 = true; }
        }
    }
    if !need_raw_u0 && !need_raw_u1 && !need_raw_v0 && !need_raw_v1 {
        return out;
    }

    let our_u0 = our_meta.min[u_ax];
    let our_u1 = our_meta.max[u_ax];
    let our_v0 = our_meta.min[v_ax];
    let our_v1 = our_meta.max[v_ax];
    let max_pad_u = 0.004 / u_len_abs;
    let max_pad_v = 0.004 / v_len_abs;
    let mut butts = [0.0f32; 4];

    let check_butt_other = |other: &EntityPlaneMeta,
                            butts: &mut [f32; 4],
                            check_u0: bool,
                            check_u1: bool,
                            check_v0: bool,
                            check_v1: bool| {
        if other.uid == our_meta.uid || other.subspace != our_meta.subspace || other.is_door_member {
            return;
        }
        let ext_front = if sign > 0.0 {
            other.max[plane_ax] - our_plane
        } else {
            our_plane - other.min[plane_ax]
        };
        if ext_front <= 0.004 {
            return;
        }
        let covers_plane = if sign > 0.0 {
            other.min[plane_ax] <= our_plane + 0.002
        } else {
            other.max[plane_ax] >= our_plane - 0.002
        };
        if !covers_plane || !other.faces.iter().all(|f| f.is_opaque) {
            return;
        }
        let ou0 = other.min[u_ax];
        let ou1 = other.max[u_ax];
        let ov0 = other.min[v_ax];
        let ov1 = other.max[v_ax];
        if (check_u0 || check_u1) && ov1 > our_v0 + 0.002 && ov0 < our_v1 - 0.002 {
            let other_u_thick = ou1 - ou0;
            if other_u_thick >= 0.004 {
                if check_u0 && (ou1 - our_u0).abs() <= 0.002 {
                    butts[0] = butts[0].max((other_u_thick * 0.25).min(0.004) / u_len_abs);
                }
                if check_u1 && (ou0 - our_u1).abs() <= 0.002 {
                    butts[1] = butts[1].max((other_u_thick * 0.25).min(0.004) / u_len_abs);
                }
            }
        }
        if (check_v0 || check_v1) && ou1 > our_u0 + 0.002 && ou0 < our_u1 - 0.002 {
            let other_v_thick = ov1 - ov0;
            if other_v_thick >= 0.004 {
                if check_v0 && (ov1 - our_v0).abs() <= 0.002 {
                    butts[2] = butts[2].max((other_v_thick * 0.25).min(0.004) / v_len_abs);
                }
                if check_v1 && (ov0 - our_v1).abs() <= 0.002 {
                    butts[3] = butts[3].max((other_v_thick * 0.25).min(0.004) / v_len_abs);
                }
            }
        }
    };

    if need_raw_u0 {
        let eb = PlaneIndex::bin_of(our_u0);
        'u0_loop: for b in (eb - 1)..=(eb + 1) {
            if let Some(list) = plane_index.bins.get(&(u_ax, b)) {
                for &m_idx in list {
                    check_butt_other(&plane_index.metas[m_idx], &mut butts, true, false, false, false);
                    if butts[0] >= max_pad_u {
                        break 'u0_loop;
                    }
                }
            }
        }
    }
    if need_raw_u1 {
        let eb = PlaneIndex::bin_of(our_u1);
        'u1_loop: for b in (eb - 1)..=(eb + 1) {
            if let Some(list) = plane_index.bins.get(&(u_ax, b)) {
                for &m_idx in list {
                    check_butt_other(&plane_index.metas[m_idx], &mut butts, false, true, false, false);
                    if butts[1] >= max_pad_u {
                        break 'u1_loop;
                    }
                }
            }
        }
    }
    if need_raw_v0 {
        let eb = PlaneIndex::bin_of(our_v0);
        'v0_loop: for b in (eb - 1)..=(eb + 1) {
            if let Some(list) = plane_index.bins.get(&(v_ax, b)) {
                for &m_idx in list {
                    check_butt_other(&plane_index.metas[m_idx], &mut butts, false, false, true, false);
                    if butts[2] >= max_pad_v {
                        break 'v0_loop;
                    }
                }
            }
        }
    }
    if need_raw_v1 {
        let eb = PlaneIndex::bin_of(our_v1);
        'v1_loop: for b in (eb - 1)..=(eb + 1) {
            if let Some(list) = plane_index.bins.get(&(v_ax, b)) {
                for &m_idx in list {
                    check_butt_other(&plane_index.metas[m_idx], &mut butts, false, false, false, true);
                    if butts[3] >= max_pad_v {
                        break 'v1_loop;
                    }
                }
            }
        }
    }
    for extra in extra_candidates {
        check_butt_other(extra, &mut butts, need_raw_u0, need_raw_u1, need_raw_v0, need_raw_v1);
    }

    if butts[0] > 0.0 || butts[1] > 0.0 || butts[2] > 0.0 || butts[3] > 0.0 {
        let (b_u0, b_u1) = if flip_u_dir { (butts[1], butts[0]) } else { (butts[0], butts[1]) };
        let (b_v0, b_v1) = if flip_v_dir { (butts[3], butts[2]) } else { (butts[2], butts[3]) };
        for (r, pads) in &mut out {
            if r.recessed {
                continue;
            }
            let (ru0, rv0, ru1, rv1) = if swapped_uv {
                (r.v0, r.u0, r.v1, r.u1)
            } else {
                (r.u0, r.v0, r.u1, r.v1)
            };
            let mut p0 = if ru0 <= eps_u { b_u0 } else { 0.0 };
            let mut p1 = if rv0 <= eps_v { b_v0 } else { 0.0 };
            let mut p2 = if ru1 >= 1.0 - eps_u { b_u1 } else { 0.0 };
            let mut p3 = if rv1 >= 1.0 - eps_v { b_v1 } else { 0.0 };
            if swapped_uv {
                std::mem::swap(&mut p0, &mut p1);
                std::mem::swap(&mut p2, &mut p3);
            }
            pads[0] = pads[0].max(p0);
            pads[1] = pads[1].max(p1);
            pads[2] = pads[2].max(p2);
            pads[3] = pads[3].max(p3);
        }
    }

    out
}

#[allow(clippy::too_many_arguments)]
pub fn clip_mirror_face_against_meta_specs<'a, I1, I2>(
    our_meta: &EntityPlaneMeta,
    c_idx: usize,
    c1: Vec3,
    u_vec: Vec3,
    v_vec: Vec3,
    plane_candidates: I1,
    volume_candidates: I2,
) -> (Vec<FaceClipRect>, Vec<MirrorSkyRectSpec>)
where
    I1: Iterator<Item = &'a EntityPlaneMeta>,
    I2: Iterator<Item = &'a EntityPlaneMeta>,
{
    let mut query_rects = clip_axis_aligned_face_against_meta(
        our_meta,
        c_idx,
        c1,
        u_vec,
        v_vec,
        plane_candidates,
    );
    if query_rects.is_empty() || !our_meta.faces[c_idx].is_opaque {
        let specs = query_rects
            .iter()
            .map(|&rect| MirrorSkyRectSpec {
                rect,
                max_inset_u0: 0.0,
                max_inset_u1: 0.0,
                max_inset_v0: 0.0,
                max_inset_v1: 0.0,
            })
            .collect();
        return (query_rects, specs);
    }

    let (plane_ax, sign, _, u_ax, v_ax) = FACE_AXES_META[c_idx];
    let (u_len_signed, v_len_signed, swapped_uv) =
        if u_vec[u_ax].abs() >= 1e-6 && v_vec[v_ax].abs() >= 1e-6 {
            (u_vec[u_ax], v_vec[v_ax], false)
        } else if v_vec[u_ax].abs() >= 1e-6 && u_vec[v_ax].abs() >= 1e-6 {
            (v_vec[u_ax], u_vec[v_ax], true)
        } else {
            let specs = query_rects
                .iter()
                .map(|&rect| MirrorSkyRectSpec {
                    rect,
                    max_inset_u0: 0.0,
                    max_inset_u1: 0.0,
                    max_inset_v0: 0.0,
                    max_inset_v1: 0.0,
                })
                .collect();
            return (query_rects, specs);
        };

    if swapped_uv {
        for r in &mut query_rects {
            std::mem::swap(&mut r.u0, &mut r.v0);
            std::mem::swap(&mut r.u1, &mut r.v1);
        }
    }

    let u_len_abs = u_len_signed.abs();
    let v_len_abs = v_len_signed.abs();
    let eps_u = (0.0004 / u_len_abs).clamp(1e-5, 0.05);
    let eps_v = (0.0004 / v_len_abs).clamp(1e-5, 0.05);
    let our_plane = if sign > 0.0 {
        our_meta.max[plane_ax]
    } else {
        our_meta.min[plane_ax]
    };

    let mut solid_vols: Vec<&EntityPlaneMeta> = Vec::new();
    for other in volume_candidates {
        if other.uid == our_meta.uid
            || other.subspace != our_meta.subspace
            || other.is_door_member
            || !other.faces.iter().all(|f| f.is_opaque)
        {
            continue;
        }
        solid_vols.push(other);
        if other.min[plane_ax] <= our_plane - 0.0005 && other.max[plane_ax] >= our_plane + 0.0005 {
            let tu0 = (other.min[u_ax] - c1[u_ax]) / u_len_signed;
            let tu1 = (other.max[u_ax] - c1[u_ax]) / u_len_signed;
            let cu0 = tu0.min(tu1).max(0.0);
            let cu1 = tu0.max(tu1).min(1.0);
            if cu1 - cu0 <= eps_u {
                continue;
            }
            let tv0 = (other.min[v_ax] - c1[v_ax]) / v_len_signed;
            let tv1 = (other.max[v_ax] - c1[v_ax]) / v_len_signed;
            let cv0 = tv0.min(tv1).max(0.0);
            let cv1 = tv0.max(tv1).min(1.0);
            if cv1 - cv0 <= eps_v {
                continue;
            }
            subtract_rect_list(&mut query_rects, cu0, cv0, cu1, cv1, eps_u, eps_v);
            if query_rects.is_empty() {
                return (Vec::new(), Vec::new());
            }
        }
    }

    let mut sky_specs = Vec::with_capacity(query_rects.len());
    for &r in &query_rects {
        let ru0_w = c1[u_ax] + r.u0 * u_len_signed;
        let ru1_w = c1[u_ax] + r.u1 * u_len_signed;
        let r_umin = ru0_w.min(ru1_w);
        let r_umax = ru0_w.max(ru1_w);

        let rv0_w = c1[v_ax] + r.v0 * v_len_signed;
        let rv1_w = c1[v_ax] + r.v1 * v_len_signed;
        let r_vmin = rv0_w.min(rv1_w);
        let r_vmax = rv0_w.max(rv1_w);

        let mut ext_umin = 0.0f32;
        let mut ext_umax = 0.0f32;
        let mut ext_vmin = 0.0f32;
        let mut ext_vmax = 0.0f32;

        for &other in &solid_vols {
            let touches_plane = if sign > 0.0 {
                other.min[plane_ax] <= our_plane + 0.006
            } else {
                other.max[plane_ax] >= our_plane - 0.006
            };
            let front_extent = if sign > 0.0 {
                other.max[plane_ax] - our_plane
            } else {
                our_plane - other.min[plane_ax]
            };
            if !touches_plane || front_extent < 0.004 {
                continue;
            }
            let safe_ext = (front_extent * 0.45).clamp(0.012, 0.25);

            if other.max[v_ax] > r_vmin + 0.001 && other.min[v_ax] < r_vmax - 0.001 {
                if other.max[u_ax] >= r_umin - 0.008 && other.min[u_ax] <= r_umin + 0.008 {
                    ext_umin = ext_umin.max(safe_ext);
                }
                if other.min[u_ax] <= r_umax + 0.008 && other.max[u_ax] >= r_umax - 0.008 {
                    ext_umax = ext_umax.max(safe_ext);
                }
            }
            if other.max[u_ax] > r_umin + 0.001 && other.min[u_ax] < r_umax - 0.001 {
                if other.max[v_ax] >= r_vmin - 0.008 && other.min[v_ax] <= r_vmin + 0.008 {
                    ext_vmin = ext_vmin.max(safe_ext);
                }
                if other.min[v_ax] <= r_vmax + 0.008 && other.max[v_ax] >= r_vmax - 0.008 {
                    ext_vmax = ext_vmax.max(safe_ext);
                }
            }
        }

        let (m_u0, m_u1) = if u_len_signed >= 0.0 {
            (ext_umin / u_len_abs, ext_umax / u_len_abs)
        } else {
            (ext_umax / u_len_abs, ext_umin / u_len_abs)
        };
        let (m_v0, m_v1) = if v_len_signed >= 0.0 {
            (ext_vmin / v_len_abs, ext_vmax / v_len_abs)
        } else {
            (ext_vmax / v_len_abs, ext_vmin / v_len_abs)
        };

        sky_specs.push(MirrorSkyRectSpec {
            rect: r,
            max_inset_u0: m_u0,
            max_inset_u1: m_u1,
            max_inset_v0: m_v0,
            max_inset_v1: m_v1,
        });
    }

    if swapped_uv {
        for r in &mut query_rects {
            std::mem::swap(&mut r.u0, &mut r.v0);
            std::mem::swap(&mut r.u1, &mut r.v1);
        }
        for sp in &mut sky_specs {
            std::mem::swap(&mut sp.rect.u0, &mut sp.rect.v0);
            std::mem::swap(&mut sp.rect.u1, &mut sp.rect.v1);
            std::mem::swap(&mut sp.max_inset_u0, &mut sp.max_inset_v0);
            std::mem::swap(&mut sp.max_inset_u1, &mut sp.max_inset_v1);
        }
    }

    (query_rects, sky_specs)
}

#[allow(clippy::too_many_arguments)]
pub fn clip_mirror_face_with_plane_index_specs(
    our_meta: &EntityPlaneMeta,
    c_idx: usize,
    c1: Vec3,
    u_vec: Vec3,
    v_vec: Vec3,
    plane_index: &PlaneIndex,
    nearby_volume_metas: &[EntityPlaneMeta],
) -> (Vec<FaceClipRect>, Vec<MirrorSkyRectSpec>) {
    let (plane_ax, sign, _, _, _) = FACE_AXES_META[c_idx];
    let our_plane = if sign > 0.0 {
        our_meta.max[plane_ax]
    } else {
        our_meta.min[plane_ax]
    };
    let base_bin = PlaneIndex::bin_of(our_plane);

    let mut matched_indices: Vec<usize> = Vec::with_capacity(16);
    for b in (base_bin - 1)..=(base_bin + 1) {
        if let Some(list) = plane_index.bins.get(&(plane_ax, b)) {
            for &m_idx in list {
                if !matched_indices.contains(&m_idx) {
                    matched_indices.push(m_idx);
                }
            }
        }
    }

    let plane_iter = matched_indices.iter().map(|&idx| &plane_index.metas[idx]);
    if !nearby_volume_metas.is_empty() {
        clip_mirror_face_against_meta_specs(
            our_meta,
            c_idx,
            c1,
            u_vec,
            v_vec,
            plane_iter,
            nearby_volume_metas.iter(),
        )
    } else {
        let mut fallback_vols: Vec<&EntityPlaneMeta> = Vec::new();
        for m in &plane_index.metas {
            if m.uid != our_meta.uid
                && m.subspace == our_meta.subspace
                && m.max.x >= our_meta.min.x - 0.02
                && m.min.x <= our_meta.max.x + 0.02
                && m.max.y >= our_meta.min.y - 0.02
                && m.min.y <= our_meta.max.y + 0.02
                && m.max.z >= our_meta.min.z - 0.02
                && m.min.z <= our_meta.max.z + 0.02
            {
                fallback_vols.push(m);
            }
        }
        clip_mirror_face_against_meta_specs(
            our_meta,
            c_idx,
            c1,
            u_vec,
            v_vec,
            plane_iter,
            fallback_vols.into_iter(),
        )
    }
}

#[inline]
fn ortho_face_uv_axes(wn: Vec3) -> (Vec3, Vec3) {
    let up_ref = if wn.y.abs() < 0.9 { Vec3::Y } else { Vec3::NEG_Z };
    let u = up_ref.cross(wn).normalize_or_zero();
    let v = wn.cross(u).normalize_or_zero();
    (u, v)
}

fn convex_polys_2d_overlap(a: &[Vec2], b: &[Vec2]) -> bool {
    if a.len() < 3 || b.len() < 3 {
        return false;
    }
    let test_edges = |poly: &[Vec2]| -> bool {
        for i in 0..poly.len() {
            let p0 = poly[i];
            let p1 = poly[(i + 1) % poly.len()];
            let e = p1 - p0;
            let len_sq = e.length_squared();
            if len_sq < 1e-10 {
                continue;
            }
            let axis = Vec2::new(-e.y, e.x) / len_sq.sqrt();
            let mut min_a = f32::INFINITY;
            let mut max_a = f32::NEG_INFINITY;
            for &va in a {
                let d = va.dot(axis);
                min_a = min_a.min(d);
                max_a = max_a.max(d);
            }
            let mut min_b = f32::INFINITY;
            let mut max_b = f32::NEG_INFINITY;
            for &vb in b {
                let d = vb.dot(axis);
                min_b = min_b.min(d);
                max_b = max_b.max(d);
            }
            if max_a <= min_b + 0.0004 || max_b <= min_a + 0.0004 {
                return false;
            }
        }
        true
    };
    test_edges(a) && test_edges(b)
}

#[derive(Clone, Copy)]
pub struct CoplanarCandidate<'a> {
    pub ent: &'a Entity,
    pub pos: Vec3,
    pub rot_q: Quat,
    pub is_id: bool,
    pub aabb_min: Vec3,
    pub aabb_max: Vec3,
    pub is_door_member: bool,
}

impl<'a> CoplanarCandidate<'a> {
    pub fn from_entity(ent: &'a Entity, door_groups: &HashSet<String>) -> Self {
        let (aabb_min, aabb_max) = ent.get_aabb();
        let is_door_member = ent.is_door
            || ent
                .group_id
                .as_ref()
                .map_or(false, |gid| door_groups.contains(gid));
        Self {
            ent,
            pos: ent.pos,
            rot_q: ent.rot_quat(),
            is_id: ent.is_identity_rot(),
            aabb_min,
            aabb_max,
            is_door_member,
        }
    }
}

pub fn build_local_meta_for_pose(
    raw_meta: &EntityPlaneMeta,
    other_pos: Vec3,
    other_scale: Vec3,
    other_q: Quat,
    basis_pos: Vec3,
    basis_inv_q: Quat,
) -> EntityPlaneMeta {
    let rel_q = basis_inv_q * other_q;
    let rel_pos = basis_inv_q * (other_pos - basis_pos);

    let local_axes = [Vec3::X, Vec3::Y, Vec3::Z];
    let mut half = Vec3::ZERO;
    for k in 0..3 {
        let dir = (rel_q * local_axes[k]).abs();
        half += dir * (other_scale[k] * 0.5);
    }

    let face_local_norms = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ];
    let mut mapped_faces = raw_meta.faces;
    for (target_idx, &target_n) in face_local_norms.iter().enumerate() {
        for (src_idx, &src_n) in face_local_norms.iter().enumerate() {
            if (rel_q * src_n).dot(target_n) > 0.99 {
                mapped_faces[target_idx] = raw_meta.faces[src_idx];
                break;
            }
        }
    }

    EntityPlaneMeta {
        uid: raw_meta.uid.clone(),
        subspace: raw_meta.subspace,
        min: rel_pos - half,
        max: rel_pos + half,
        max_dim: raw_meta.max_dim,
        is_door_member: raw_meta.is_door_member,
        faces: mapped_faces,
    }
}

fn build_local_meta_in_basis(
    ent: &Entity,
    basis_pos: Vec3,
    basis_inv_q: Quat,
    door_groups: &HashSet<String>,
    texture_manager: &TextureManager,
) -> EntityPlaneMeta {
    let raw_meta = PlaneIndex::build_entity_meta(ent, door_groups, texture_manager);
    build_local_meta_for_pose(
        &raw_meta,
        ent.pos,
        ent.scale,
        ent.rot_quat(),
        basis_pos,
        basis_inv_q,
    )
}

pub fn collect_basis_aligned_neighbors(
    ent: &Entity,
    occluder_entities: &[Entity],
    door_groups: &HashSet<String>,
    texture_manager: &TextureManager,
) -> (EntityPlaneMeta, Vec<EntityPlaneMeta>) {
    let inv_q = ent.rot_quat().inverse();
    let mut our_meta = PlaneIndex::build_entity_meta(ent, door_groups, texture_manager);
    let our_half = ent.scale * 0.5;
    our_meta.min = -our_half;
    our_meta.max = our_half;

    let (our_mn, our_mx) = ent.get_aabb();
    let mut aligned = Vec::new();
    for other in occluder_entities {
        if other.uid == ent.uid
            || other.subspace != ent.subspace
            || other.is_hole
            || other.is_portal
            || other.is_animating
            || other.is_poly()
        {
            continue;
        }
        let (omn, omx) = other.get_aabb();
        if omx.x < our_mn.x - 0.02
            || omn.x > our_mx.x + 0.02
            || omx.y < our_mn.y - 0.02
            || omn.y > our_mx.y + 0.02
            || omx.z < our_mn.z - 0.02
            || omn.z > our_mx.z + 0.02
        {
            continue;
        }
        let rel_q = inv_q * other.rot_quat();
        if !quat_is_axis_aligned(rel_q) {
            continue;
        }
        aligned.push(build_local_meta_in_basis(
            other,
            ent.pos,
            inv_q,
            door_groups,
            texture_manager,
        ));
    }
    (our_meta, aligned)
}

#[allow(clippy::too_many_arguments)]
pub fn check_coplanar_recess_against_unaligned(
    our_ent: &Entity,
    our_cur_q: Quat,
    our_is_door_member: bool,
    our_pts_w: &[Vec3],
    our_wn: Vec3,
    our_face_area: f32,
    our_is_opaque: bool,
    our_is_visible_trans: bool,
    our_density: f32,
    skip_aligned_with_our_rot: bool,
    unaligned_or_poly_candidates: &[CoplanarCandidate<'_>],
    texture_manager: &TextureManager,
) -> bool {
    if our_pts_w.len() < 3 || (!our_is_opaque && !our_is_visible_trans) {
        return false;
    }
    let our_inv_q = our_cur_q.inverse();
    let our_max_dim = our_ent.scale.max_element();
    let (u_ax, v_ax) = ortho_face_uv_axes(our_wn);
    let our_d = our_wn.dot(our_pts_w[0]);
    let our_2d: Vec<Vec2> = our_pts_w
        .iter()
        .map(|&p| Vec2::new(p.dot(u_ax), p.dot(v_ax)))
        .collect();

    let mut f_mn = Vec3::splat(f32::INFINITY);
    let mut f_mx = Vec3::splat(f32::NEG_INFINITY);
    for &p in our_pts_w {
        f_mn = f_mn.min(p);
        f_mx = f_mx.max(p);
    }

    for cand in unaligned_or_poly_candidates {
        let other = cand.ent;
        if other.uid == our_ent.uid || other.subspace != our_ent.subspace {
            continue;
        }
        if skip_aligned_with_our_rot && !other.is_poly() {
            let rel_q = our_inv_q * cand.rot_q;
            if quat_is_axis_aligned(rel_q) {
                continue;
            }
        }
        if cand.aabb_max.x < f_mn.x - 0.01
            || cand.aabb_min.x > f_mx.x + 0.01
            || cand.aabb_max.y < f_mn.y - 0.01
            || cand.aabb_min.y > f_mx.y + 0.01
            || cand.aabb_max.z < f_mn.z - 0.01
            || cand.aabb_min.z > f_mx.z + 0.01
        {
            continue;
        }

        let other_is_door = cand.is_door_member;
        let other_pos = cand.pos;
        let other_q = cand.rot_q;
        let other_is_id = cand.is_id;
        let other_max_dim = other.scale.max_element();

        let test_other_face = |other_pts_w: &[Vec3],
                               other_wn: Vec3,
                               other_area: f32,
                               other_opaque: bool,
                               other_vis_trans: bool|
         -> bool {
            if !other_opaque && !other_vis_trans {
                return false;
            }
            let n_dot = other_wn.dot(our_wn);
            if n_dot.abs() <= 0.999 {
                return false;
            }
            let other_d = our_wn.dot(other_pts_w[0]);
            let diff_along_norm = other_d - our_d;

            if n_dot > 0.999 {
                if diff_along_norm < -0.003 || diff_along_norm > 0.004 {
                    return false;
                }
                let other_2d: Vec<Vec2> = other_pts_w
                    .iter()
                    .map(|&p| Vec2::new(p.dot(u_ax), p.dot(v_ax)))
                    .collect();
                if !convex_polys_2d_overlap(&our_2d, &other_2d) {
                    return false;
                }

                if our_is_door_member && !other_is_door {
                    if diff_along_norm >= -0.002 {
                        return true;
                    }
                    return false;
                }
                if !our_is_door_member && other_is_door {
                    return false;
                }

                let other_wins = if diff_along_norm > 0.0005 {
                    other_opaque || !our_is_opaque
                } else if diff_along_norm < -0.0005 {
                    false
                } else {
                    let area_diff = other_area - our_face_area;
                    if area_diff > 1e-4 {
                        true
                    } else if area_diff < -1e-4 {
                        false
                    } else if (other_max_dim - our_max_dim).abs() > 1e-4 {
                        other_max_dim > our_max_dim
                    } else {
                        other.uid > our_ent.uid
                    }
                };
                return other_wins;
            } else if our_is_visible_trans && (!our_is_door_member || other_is_door) {
                // Прозрачная грань встык к противоположной грани под произвольным углом
                if diff_along_norm.abs() > 0.004 {
                    return false;
                }
                let other_2d: Vec<Vec2> = other_pts_w
                    .iter()
                    .map(|&p| Vec2::new(p.dot(u_ax), p.dot(v_ax)))
                    .collect();
                if !convex_polys_2d_overlap(&our_2d, &other_2d) {
                    return false;
                }
                if other_opaque
                    || (other_vis_trans
                        && (our_density < other.density - 0.01
                            || ((our_density - other.density).abs() <= 0.01
                                && (our_face_area < other_area - 1e-4
                                    || ((our_face_area - other_area).abs() <= 1e-4
                                        && our_ent.uid < other.uid)))))
                {
                    return true;
                }
            }
            false
        };

        if let Some(ref opoly) = other.poly {
            for pf in &opoly.faces {
                if pf.indices.len() < 3 {
                    continue;
                }
                let ln = Vec3::from_array(pf.normal).normalize_or_zero();
                let wn = if other_is_id {
                    ln
                } else {
                    (other_q * ln).normalize_or_zero()
                };
                if wn.dot(our_wn).abs() <= 0.999 {
                    continue;
                }
                let mut pts = Vec::with_capacity(pf.indices.len());
                for &vi in &pf.indices {
                    let lv = Vec3::from_array(opoly.verts[vi as usize]);
                    pts.push(if other_is_id { other_pos + lv } else { other_pos + other_q * lv });
                }
                let p0 = pts[0];
                let mut area = 0.0f32;
                for i in 1..(pts.len() - 1) {
                    area += 0.5 * (pts[i] - p0).cross(pts[i + 1] - p0).length();
                }
                let alpha = pf.color[3];
                let has_alpha_tex = pf
                    .texture
                    .as_deref()
                    .filter(|tp| !texture_manager.is_audio_texture(tp))
                    .map_or(false, |tp| {
                        texture_manager
                            .get_texture_info(tp)
                            .map_or(true, |info| info.has_alpha)
                    });
                let is_opq = other.density >= 0.99 && alpha >= 0.99 && !has_alpha_tex;
                let is_vt = !is_opq && alpha >= 0.01;
                if test_other_face(&pts, wn, area, is_opq, is_vt) {
                    return true;
                }
            }
        } else {
            let h = other.scale * 0.5;
            let o_corners = [
                Vec3::new(-h.x, -h.y, h.z),
                Vec3::new(h.x, -h.y, h.z),
                Vec3::new(h.x, -h.y, -h.z),
                Vec3::new(-h.x, -h.y, -h.z),
                Vec3::new(-h.x, h.y, h.z),
                Vec3::new(h.x, h.y, h.z),
                Vec3::new(h.x, h.y, -h.z),
                Vec3::new(-h.x, h.y, -h.z),
            ];
            let face_specs: [(usize, [usize; 4], Vec3, usize, usize); 6] = [
                (0, [1, 2, 6, 5], Vec3::X, 2, 1),
                (1, [3, 0, 4, 7], Vec3::NEG_X, 2, 1),
                (2, [4, 5, 6, 7], Vec3::Y, 0, 2),
                (3, [3, 2, 1, 0], Vec3::NEG_Y, 0, 2),
                (4, [0, 1, 5, 4], Vec3::Z, 0, 1),
                (5, [2, 3, 7, 6], Vec3::NEG_Z, 0, 1),
            ];
            for &(fi, idx4, ln, ua, va) in &face_specs {
                let wn = if other_is_id {
                    ln
                } else {
                    (other_q * ln).normalize_or_zero()
                };
                if wn.dot(our_wn).abs() <= 0.999 {
                    continue;
                }
                let pts: [Vec3; 4] = idx4.map(|vi| {
                    let lv = o_corners[vi];
                    if other_is_id { other_pos + lv } else { other_pos + other_q * lv }
                });
                let area = other.scale[ua] * other.scale[va];
                let alpha = other.faces_colors[fi][3];
                let has_alpha_tex = other.faces_textures[fi]
                    .as_deref()
                    .filter(|tp| !texture_manager.is_audio_texture(tp))
                    .map_or(false, |tp| {
                        texture_manager
                            .get_texture_info(tp)
                            .map_or(true, |info| info.has_alpha)
                    });
                let is_opq = other.density >= 0.99 && alpha >= 0.99 && !has_alpha_tex;
                let is_vt = !is_opq && alpha >= 0.01;
                if test_other_face(&pts, wn, area, is_opq, is_vt) {
                    return true;
                }
            }
        }
    }
    false
}

pub struct ChunkMeshBuilder;

impl ChunkMeshBuilder {
    pub fn build_chunk_data_with_neighbors_and_lm(
        draw_entities: &[Entity],
        occluder_entities: &[Entity],
        texture_manager: &mut TextureManager,
        lm_layout: &LightmapLayout,
    ) -> HashMap<BatchKey, (Vec<Vertex>, Vec<[f32; 3]>)> {
        let mut batches: HashMap<BatchKey, (Vec<Vertex>, Vec<[f32; 3]>)> = HashMap::new();
        let white_tex_id = texture_manager.get_white_texture();

        // Предзагружаем текстуры для точного знания о прозрачных PNG/GIF как у рисуемых, так и у соседей
        for ent in occluder_entities.iter().chain(draw_entities.iter()) {
            if ent.is_hole || ent.is_portal || ent.is_animating {
                continue;
            }
            if let Some(ref poly) = ent.poly {
                for f in &poly.faces {
                    if let Some(tex_path) = &f.texture {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }
            } else {
                for tex_opt in &ent.faces_textures {
                    if let Some(tex_path) = tex_opt {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }
            }
        }

        let mut door_groups = PlaneIndex::collect_door_groups(occluder_entities);
        for e in draw_entities {
            if e.is_door {
                if let Some(gid) = &e.group_id {
                    door_groups.insert(gid.clone());
                }
            }
        }

        let plane_index = PlaneIndex::build_from_entities(occluder_entities, &door_groups, texture_manager);
        let unaligned_or_poly: Vec<CoplanarCandidate<'_>> = occluder_entities
            .iter()
            .filter(|e| {
                !e.is_hole
                    && !e.is_portal
                    && !e.is_animating
                    && (e.is_poly() || !e.is_identity_rot())
            })
            .map(|e| CoplanarCandidate::from_entity(e, &door_groups))
            .collect();
        let all_occluder_refs: Vec<CoplanarCandidate<'_>> = occluder_entities
            .iter()
            .filter(|e| !e.is_hole && !e.is_portal && !e.is_animating)
            .map(|e| CoplanarCandidate::from_entity(e, &door_groups))
            .collect();

        for ent in draw_entities {
            if ent.is_hole || ent.is_portal || ent.is_animating {
                continue;
            }

            let is_id_rot = ent.is_identity_rot();
            let q = if is_id_rot { Quat::IDENTITY } else { ent.rot_quat() };
            let ao_factor = ent.brightness;

            if let Some(ref poly) = ent.poly {
                let local_verts: Vec<Vec3> = poly.verts.iter().map(|&v| Vec3::from_array(v)).collect();
                let world_verts: Vec<Vec3> = local_verts
                    .iter()
                    .map(|&lv| if is_id_rot { ent.pos + lv } else { ent.pos + q * lv })
                    .collect();

                for (f_idx, f) in poly.faces.iter().enumerate() {
                    if f.indices.len() < 3 {
                        continue;
                    }
                    let mut target_tex_id = white_tex_id;
                    let mut target_mode = 0;
                    let mut has_texture = false;
                    if let Some(tex_path) = &f.texture {
                        if !texture_manager.is_audio_texture(tex_path) {
                            if let Some(found_id) = texture_manager.load_from_file(tex_path) {
                                target_tex_id = found_id;
                                target_mode = if f.tiling { 2 } else { 1 };
                                has_texture = true;
                            }
                        } else {
                            let _ = texture_manager.load_from_file(tex_path);
                        }
                    }

                    let col = f.color;
                    let base_alpha = col[3];
                    let is_transparent = base_alpha < 0.99;
                    let batch_key = (target_tex_id, target_mode, is_transparent);
                    let (target_list, lm_list) = batches.entry(batch_key).or_default();

                    let color_rgba = [col[0] * ao_factor, col[1] * ao_factor, col[2] * ao_factor, base_alpha];
                    let emission = col[4];
                    let gloss = col[5];
                    let tex_has_alpha = has_texture
                        && f.texture
                            .as_deref()
                            .and_then(|tp| texture_manager.get_texture_info(tp))
                            .map_or(false, |info| info.has_alpha);
                    let reflect = crate::tools::door::encode_surface_reflect_ex(
                        f.reflectivity,
                        ent.density,
                        is_transparent || tex_has_alpha,
                    );

                    let local_norm = Vec3::from_array(f.normal).normalize_or_zero();
                    let world_norm = if is_id_rot {
                        local_norm
                    } else {
                        (q * local_norm).normalize_or_zero()
                    };
                    let normal = world_norm.to_array();

                    let uv_o = Vec3::from_array(f.uv_origin);
                    let uv_u = Vec3::from_array(f.uv_u);
                    let uv_v = Vec3::from_array(f.uv_v);
                    let u_len = uv_u.length();
                    let v_len = uv_v.length();
                    let face_aspect = if v_len > 0.001 { u_len / v_len } else { 1.0 };
                    let uv_data = &f.uv_data;
                    let u_dir_n = if u_len > 1e-5 { uv_u / u_len } else { Vec3::X };
                    let v_dir_n = if v_len > 1e-5 { uv_v / v_len } else { Vec3::Y };
                    let w_u_dir = if is_id_rot { u_dir_n } else { q * u_dir_n };
                    let w_v_dir = if is_id_rot { v_dir_n } else { q * v_dir_n };

                    let ent_is_door = ent.is_door
                        || ent
                            .group_id
                            .as_ref()
                            .map_or(false, |gid| door_groups.contains(gid));
                    let face_pts_w: Vec<Vec3> = f.indices.iter().map(|&vi| world_verts[vi as usize]).collect();
                    let p0_w = face_pts_w[0];
                    let mut face_area = 0.0f32;
                    for i in 1..(face_pts_w.len() - 1) {
                        face_area += 0.5 * (face_pts_w[i] - p0_w).cross(face_pts_w[i + 1] - p0_w).length();
                    }
                    let has_alpha_tex = f
                        .texture
                        .as_deref()
                        .filter(|tp| !texture_manager.is_audio_texture(tp))
                        .map_or(false, |tp| {
                            texture_manager
                                .get_texture_info(tp)
                                .map_or(true, |info| info.has_alpha)
                        });
                    let face_is_opq = ent.density >= 0.99 && base_alpha >= 0.99 && !has_alpha_tex;
                    let face_is_vt = !face_is_opq && base_alpha >= 0.01;
                    let poly_recessed = !all_occluder_refs.is_empty()
                        && check_coplanar_recess_against_unaligned(
                            ent,
                            q,
                            ent_is_door,
                            &face_pts_w,
                            world_norm,
                            face_area,
                            face_is_opq,
                            face_is_vt,
                            ent.density,
                            false,
                            &all_occluder_refs,
                            texture_manager,
                        );
                    let poly_recess_offset = if poly_recessed {
                        -world_norm * (ent.scale.min_element() * 0.25).clamp(0.0005, 0.002)
                    } else {
                        Vec3::ZERO
                    };

                    let lm_rect_opt = if !ent.is_door {
                        lm_layout.face_rects.get(&(ent.uid.clone(), f_idx)).copied()
                    } else {
                        None
                    };
                    let (lm_o, lm_u, lm_v) = default_face_uv_axes(&local_verts, &f.indices, local_norm);
                    let lm_u_sq = lm_u.length_squared().max(1e-6);
                    let lm_v_sq = lm_v.length_squared().max(1e-6);

                    let make_vert = |vi: u16| -> (Vertex, [f32; 3], Vec3) {
                        let lv = local_verts[vi as usize];
                        let wp = world_verts[vi as usize] + poly_recess_offset;
                        let uv = if has_texture {
                            let raw_u = if u_len > 1e-5 { (lv - uv_o).dot(uv_u) / (u_len * u_len) } else { 0.5 };
                            let raw_v = if v_len > 1e-5 { (lv - uv_o).dot(uv_v) / (v_len * v_len) } else { 0.5 };
                            uv_data
                                .transform_face_uv(Vec2::new(raw_u, raw_v), face_aspect)
                                .to_array()
                        } else {
                            [wp.dot(w_u_dir) * 0.03, wp.dot(w_v_dir) * 0.03]
                        };
                        let lm_uv = if let Some(rect) = lm_rect_opt {
                            let lu = ((lv - lm_o).dot(lm_u) / lm_u_sq).clamp(0.0, 1.0);
                            let lvp = ((lv - lm_o).dot(lm_v) / lm_v_sq).clamp(0.0, 1.0);
                            let du = rect.uv_max[0] - rect.uv_min[0];
                            let dv = rect.uv_max[1] - rect.uv_min[1];
                            [rect.uv_min[0] + du * lu, rect.uv_min[1] + dv * lvp, rect.layer as f32]
                        } else {
                            [-1.0, -1.0, 0.0]
                        };
                        (
                            Vertex::new(wp.to_array(), color_rgba, normal, uv, emission, gloss, reflect),
                            lm_uv,
                            wp,
                        )
                    };

                    let (v0, lm0, wp0) = make_vert(f.indices[0]);
                    for i in 1..(f.indices.len() - 1) {
                        let (v1, lm1, wp1) = make_vert(f.indices[i]);
                        let (v2, lm2, wp2) = make_vert(f.indices[i + 1]);
                        if (wp1 - wp0).cross(wp2 - wp0).dot(world_norm) >= 0.0 {
                            target_list.push(v0);
                            target_list.push(v1);
                            target_list.push(v2);
                            lm_list.push(lm0);
                            lm_list.push(lm1);
                            lm_list.push(lm2);
                        } else {
                            target_list.push(v0);
                            target_list.push(v2);
                            target_list.push(v1);
                            lm_list.push(lm0);
                            lm_list.push(lm2);
                            lm_list.push(lm1);
                        }
                    }
                }
                continue;
            }
            let our_meta = PlaneIndex::build_entity_meta(ent, &door_groups, texture_manager);
            let basis_local_pair = if !is_id_rot {
                Some(collect_basis_aligned_neighbors(
                    ent,
                    occluder_entities,
                    &door_groups,
                    texture_manager,
                ))
            } else {
                None
            };
            let final_scale = ent.scale;

            let dx = final_scale.x * 0.5;
            let dy = final_scale.y * 0.5;
            let dz = final_scale.z * 0.5;

            let xform_pt = |lp: Vec3| -> Vec3 {
                if is_id_rot {
                    ent.pos + lp
                } else {
                    ent.pos + q * lp
                }
            };

            let lpb1 = Vec3::new(-dx, -dy, dz);
            let lpb2 = Vec3::new(dx, -dy, dz);
            let lpb3 = Vec3::new(dx, -dy, -dz);
            let lpb4 = Vec3::new(-dx, -dy, -dz);

            let lpt1 = Vec3::new(-dx, dy, dz);
            let lpt2 = Vec3::new(dx, dy, dz);
            let lpt3 = Vec3::new(dx, dy, -dz);
            let lpt4 = Vec3::new(-dx, dy, -dz);

            let ao_factor = ent.brightness;

            let mut add_face = |lc1: Vec3,
                                lc2: Vec3,
                                _lc3: Vec3,
                                lc4: Vec3,
                                local_normal_vec: Vec3,
                                c_idx: usize| {
                let c1 = xform_pt(lc1);
                let c2 = xform_pt(lc2);
                let c4 = xform_pt(lc4);
                let u_vec = c2 - c1;
                let v_vec = c4 - c1;
                let lu_vec = lc2 - lc1;
                let lv_vec = lc4 - lc1;
                let normal_vec = if is_id_rot {
                    local_normal_vec
                } else {
                    (q * local_normal_vec).normalize_or_zero()
                };

                let mut clip_rects = if is_id_rot {
                    clip_face_with_plane_index_sealed(
                        &our_meta,
                        c_idx,
                        c1,
                        u_vec,
                        v_vec,
                        &plane_index,
                        &[],
                    )
                } else if let Some((ref local_our, ref local_aligned)) = basis_local_pair {
                    clip_axis_aligned_face_against_meta_sealed(
                        local_our,
                        c_idx,
                        lc1,
                        lu_vec,
                        lv_vec,
                        local_aligned.iter(),
                    )
                } else {
                    vec![(
                        FaceClipRect {
                            u0: 0.0,
                            v0: 0.0,
                            u1: 1.0,
                            v1: 1.0,
                            recessed: false,
                        },
                        [0.0; 4],
                    )]
                };
                if clip_rects.is_empty() {
                    return;
                }
                let recess_cands: &[CoplanarCandidate<'_>] = if is_id_rot {
                    &unaligned_or_poly
                } else {
                    &all_occluder_refs
                };
                if !recess_cands.is_empty() {
                    let face_meta = our_meta.faces[c_idx];
                    for (cr, _) in &mut clip_rects {
                        if cr.recessed {
                            continue;
                        }
                        let rc1 = c1 + u_vec * cr.u0 + v_vec * cr.v0;
                        let rc2 = c1 + u_vec * cr.u1 + v_vec * cr.v0;
                        let rc3 = c1 + u_vec * cr.u1 + v_vec * cr.v1;
                        let rc4 = c1 + u_vec * cr.u0 + v_vec * cr.v1;
                        let sub_area = face_meta.area * (cr.u1 - cr.u0) * (cr.v1 - cr.v0);
                        if check_coplanar_recess_against_unaligned(
                            ent,
                            q,
                            our_meta.is_door_member,
                            &[rc1, rc2, rc3, rc4],
                            normal_vec,
                            sub_area,
                            face_meta.is_opaque,
                            face_meta.is_visible_trans,
                            ent.density,
                            true,
                            recess_cands,
                            texture_manager,
                        ) {
                            cr.recessed = true;
                        }
                    }
                }

                let mut target_tex_id = white_tex_id;
                let mut target_mode = 0;
                let mut has_texture = false;

                if let Some(tex_path) = &ent.faces_textures[c_idx] {
                    if !texture_manager.is_audio_texture(tex_path) {
                        if let Some(found_id) = texture_manager.load_from_file(tex_path) {
                            target_tex_id = found_id;
                            target_mode = if ent.faces_tiling[c_idx] { 2 } else { 1 };
                            has_texture = true;
                        }
                    } else {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }

                let col = ent.faces_colors[c_idx];
                let base_alpha = col[3];
                let is_transparent = base_alpha < 0.99;
                let batch_key = (target_tex_id, target_mode, is_transparent);
                let (target_list, lm_list) = batches.entry(batch_key).or_default();

                let r = col[0] * ao_factor;
                let g = col[1] * ao_factor;
                let b = col[2] * ao_factor;
                let a = base_alpha;
                let emission = col[4];
                let gloss = col[5];
                let tex_has_alpha = has_texture
                    && ent.faces_textures[c_idx]
                        .as_deref()
                        .and_then(|tp| texture_manager.get_texture_info(tp))
                        .map_or(false, |info| info.has_alpha);
                let reflect = crate::tools::door::encode_surface_reflect_ex(
                    ent.faces_reflectivity[c_idx],
                    ent.density,
                    is_transparent || tex_has_alpha,
                );

                let mut face_aspect = 1.0f32;
                if c_idx == 0 || c_idx == 1 {
                    if final_scale.y > 0.001 {
                        face_aspect = final_scale.z / final_scale.y;
                    }
                } else if c_idx == 2 || c_idx == 3 {
                    if final_scale.z > 0.001 {
                        face_aspect = final_scale.x / final_scale.z;
                    }
                } else if c_idx == 4 || c_idx == 5 {
                    if final_scale.y > 0.001 {
                        face_aspect = final_scale.x / final_scale.y;
                    }
                }

                let (plane_ax, _, _, _, _) = FACE_AXES_META[c_idx];
                let recess_dist = (final_scale[plane_ax] * 0.25).min(0.002);
                let normal = normal_vec.to_array();
                let color_rgba = [r, g, b, a];
                let lm_rect_opt = if !ent.is_door {
                    lm_layout.face_rects.get(&(ent.uid.clone(), c_idx)).copied()
                } else {
                    None
                };

                for (cr, seal_pads) in clip_rects {
                    let (eu0, ev0, eu1, ev1) = if cr.recessed {
                        (cr.u0, cr.v0, cr.u1, cr.v1)
                    } else {
                        (
                            cr.u0 - seal_pads[0],
                            cr.v0 - seal_pads[1],
                            cr.u1 + seal_pads[2],
                            cr.v1 + seal_pads[3],
                        )
                    };
                    let offset_vec = if cr.recessed {
                        -normal_vec * recess_dist
                    } else {
                        Vec3::ZERO
                    };
                    let sc1 = (c1 + u_vec * eu0 + v_vec * ev0 + offset_vec).to_array();
                    let sc2 = (c1 + u_vec * eu1 + v_vec * ev0 + offset_vec).to_array();
                    let sc3 = (c1 + u_vec * eu1 + v_vec * ev1 + offset_vec).to_array();
                    let sc4 = (c1 + u_vec * eu0 + v_vec * ev1 + offset_vec).to_array();

                    let (uv1, uv2, uv3, uv4) = if has_texture {
                        let uv_data = &ent.faces_uv_data[c_idx];
                        (
                            uv_data.transform_face_uv(Vec2::new(cr.u0, cr.v0), face_aspect).to_array(),
                            uv_data.transform_face_uv(Vec2::new(cr.u1, cr.v0), face_aspect).to_array(),
                            uv_data.transform_face_uv(Vec2::new(cr.u1, cr.v1), face_aspect).to_array(),
                            uv_data.transform_face_uv(Vec2::new(cr.u0, cr.v1), face_aspect).to_array(),
                        )
                    } else {
                        let noise_scale = 0.03f32;
                        let get_local_uv = |lp: Vec3| -> [f32; 2] {
                            let pt = (ent.pos + lp).to_array();
                            if c_idx == 0 || c_idx == 1 {
                                [pt[2] * noise_scale, pt[1] * noise_scale]
                            } else if c_idx == 2 || c_idx == 3 {
                                [pt[0] * noise_scale, pt[2] * noise_scale]
                            } else {
                                [pt[0] * noise_scale, pt[1] * noise_scale]
                            }
                        };
                        let l_off = if cr.recessed { -local_normal_vec * recess_dist } else { Vec3::ZERO };
                        (
                            get_local_uv(lc1 + lu_vec * eu0 + lv_vec * ev0 + l_off),
                            get_local_uv(lc1 + lu_vec * eu1 + lv_vec * ev0 + l_off),
                            get_local_uv(lc1 + lu_vec * eu1 + lv_vec * ev1 + l_off),
                            get_local_uv(lc1 + lu_vec * eu0 + lv_vec * ev1 + l_off),
                        )
                    };

                    target_list.push(Vertex::new(sc1, color_rgba, normal, uv1, emission, gloss, reflect));
                    target_list.push(Vertex::new(sc2, color_rgba, normal, uv2, emission, gloss, reflect));
                    target_list.push(Vertex::new(sc3, color_rgba, normal, uv3, emission, gloss, reflect));

                    target_list.push(Vertex::new(sc1, color_rgba, normal, uv1, emission, gloss, reflect));
                    target_list.push(Vertex::new(sc3, color_rgba, normal, uv3, emission, gloss, reflect));
                    target_list.push(Vertex::new(sc4, color_rgba, normal, uv4, emission, gloss, reflect));

                    let (lu1, lu2, lu3, lu4) = if let Some(rect) = lm_rect_opt {
                        let lyr = rect.layer as f32;
                        let du = rect.uv_max[0] - rect.uv_min[0];
                        let dv = rect.uv_max[1] - rect.uv_min[1];
                        (
                            [rect.uv_min[0] + du * cr.u0, rect.uv_min[1] + dv * cr.v0, lyr],
                            [rect.uv_min[0] + du * cr.u1, rect.uv_min[1] + dv * cr.v0, lyr],
                            [rect.uv_min[0] + du * cr.u1, rect.uv_min[1] + dv * cr.v1, lyr],
                            [rect.uv_min[0] + du * cr.u0, rect.uv_min[1] + dv * cr.v1, lyr],
                        )
                    } else {
                        ([-1.0, -1.0, 0.0], [-1.0, -1.0, 0.0], [-1.0, -1.0, 0.0], [-1.0, -1.0, 0.0])
                    };
                    lm_list.push(lu1);
                    lm_list.push(lu2);
                    lm_list.push(lu3);

                    lm_list.push(lu1);
                    lm_list.push(lu3);
                    lm_list.push(lu4);
                }
            };

            // Face 4: Front (+Z)
            add_face(lpb1, lpb2, lpt2, lpt1, Vec3::Z, 4);
            // Face 5: Back (-Z)
            add_face(lpb3, lpb4, lpt4, lpt3, Vec3::NEG_Z, 5);
            // Face 2: Top (+Y)
            add_face(lpt1, lpt2, lpt3, lpt4, Vec3::Y, 2);
            // Face 3: Bottom (-Y)
            add_face(lpb4, lpb3, lpb2, lpb1, Vec3::NEG_Y, 3);
            // Face 0: Right (+X)
            add_face(lpb2, lpb3, lpt3, lpt2, Vec3::X, 0);
            // Face 1: Left (-X)
            add_face(lpb4, lpb1, lpt1, lpt4, Vec3::NEG_X, 1);
        }

        batches
    }

    pub fn build_single_entity_per_face_with_neighbors_and_lm(
        ent: &Entity,
        occluder_entities: &[Entity],
        texture_manager: &mut TextureManager,
        lm_layout: &LightmapLayout,
    ) -> [(Vec3, HashMap<BatchKey, (Vec<Vertex>, Vec<[f32; 3]>)>); 6] {
        let mut face_batches: [(Vec3, HashMap<BatchKey, (Vec<Vertex>, Vec<[f32; 3]>)>); 6] = [
            (Vec3::ZERO, HashMap::new()),
            (Vec3::ZERO, HashMap::new()),
            (Vec3::ZERO, HashMap::new()),
            (Vec3::ZERO, HashMap::new()),
            (Vec3::ZERO, HashMap::new()),
            (Vec3::ZERO, HashMap::new()),
        ];
        if ent.is_hole || ent.is_portal || ent.is_animating {
            return face_batches;
        }

        let white_tex_id = texture_manager.get_white_texture();
        for other in occluder_entities.iter().chain(std::iter::once(ent)) {
            if other.is_hole || other.is_portal || other.is_animating {
                continue;
            }
            if let Some(ref poly) = other.poly {
                for f in &poly.faces {
                    if let Some(tex_path) = &f.texture {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }
            } else {
                for tex_opt in &other.faces_textures {
                    if let Some(tex_path) = tex_opt {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }
            }
        }

        let mut door_groups = PlaneIndex::collect_door_groups(occluder_entities);
        if ent.is_door {
            if let Some(gid) = &ent.group_id {
                door_groups.insert(gid.clone());
            }
        }

        if let Some(ref poly) = ent.poly {
            let is_id_rot = ent.is_identity_rot();
            let q = if is_id_rot { Quat::IDENTITY } else { ent.rot_quat() };
            let ao_factor = ent.brightness;
            let local_verts: Vec<Vec3> = poly.verts.iter().map(|&v| Vec3::from_array(v)).collect();
            let world_verts: Vec<Vec3> = local_verts
                .iter()
                .map(|&lv| if is_id_rot { ent.pos + lv } else { ent.pos + q * lv })
                .collect();

            for (f_idx, f) in poly.faces.iter().enumerate() {
                if f.indices.len() < 3 {
                    continue;
                }
                if let Some(tex_path) = &f.texture {
                    let _ = texture_manager.load_from_file(tex_path);
                }
                let slot = f_idx % 6;
                let mut f_center = Vec3::ZERO;
                for &vi in &f.indices {
                    f_center += world_verts[vi as usize];
                }
                f_center /= f.indices.len() as f32;
                face_batches[slot].0 = f_center;

                let mut target_tex_id = white_tex_id;
                let mut target_mode = 0;
                let mut has_texture = false;
                if let Some(tex_path) = &f.texture {
                    if !texture_manager.is_audio_texture(tex_path) {
                        if let Some(found_id) = texture_manager.load_from_file(tex_path) {
                            target_tex_id = found_id;
                            target_mode = if f.tiling { 2 } else { 1 };
                            has_texture = true;
                        }
                    } else {
                        let _ = texture_manager.load_from_file(tex_path);
                    }
                }
                let col = f.color;
                let base_alpha = col[3];
                let is_transparent = base_alpha < 0.99;
                let batch_key = (target_tex_id, target_mode, is_transparent);
                let (target_list, lm_list) = face_batches[slot].1.entry(batch_key).or_default();

                let color_rgba = [col[0] * ao_factor, col[1] * ao_factor, col[2] * ao_factor, base_alpha];
                let emission = col[4];
                let gloss = col[5];
                let tex_has_alpha = has_texture
                    && f.texture
                        .as_deref()
                        .and_then(|tp| texture_manager.get_texture_info(tp))
                        .map_or(false, |info| info.has_alpha);
                let reflect = crate::tools::door::encode_surface_reflect_ex(
                    f.reflectivity,
                    ent.density,
                    is_transparent || tex_has_alpha,
                );

                let local_norm = Vec3::from_array(f.normal).normalize_or_zero();
                let world_norm = if is_id_rot { local_norm } else { (q * local_norm).normalize_or_zero() };
                let normal = world_norm.to_array();
                let uv_o = Vec3::from_array(f.uv_origin);
                let uv_u = Vec3::from_array(f.uv_u);
                let uv_v = Vec3::from_array(f.uv_v);
                let u_len = uv_u.length();
                let v_len = uv_v.length();
                let face_aspect = if v_len > 0.001 { u_len / v_len } else { 1.0 };
                let uv_data = &f.uv_data;
                let u_dir_n = if u_len > 1e-5 { uv_u / u_len } else { Vec3::X };
                let v_dir_n = if v_len > 1e-5 { uv_v / v_len } else { Vec3::Y };
                let w_u_dir = if is_id_rot { u_dir_n } else { q * u_dir_n };
                let w_v_dir = if is_id_rot { v_dir_n } else { q * v_dir_n };

                let lm_rect_opt = if !ent.is_door {
                    lm_layout.face_rects.get(&(ent.uid.clone(), f_idx)).copied()
                } else {
                    None
                };
                let (lm_o, lm_u, lm_v) = default_face_uv_axes(&local_verts, &f.indices, local_norm);
                let lm_u_sq = lm_u.length_squared().max(1e-6);
                let lm_v_sq = lm_v.length_squared().max(1e-6);

                let make_vert = |vi: u16| -> (Vertex, [f32; 3], Vec3) {
                    let lv = local_verts[vi as usize];
                    let wp = world_verts[vi as usize];
                    let uv = if has_texture {
                        let raw_u = if u_len > 1e-5 { (lv - uv_o).dot(uv_u) / (u_len * u_len) } else { 0.5 };
                        let raw_v = if v_len > 1e-5 { (lv - uv_o).dot(uv_v) / (v_len * v_len) } else { 0.5 };
                        uv_data
                            .transform_face_uv(Vec2::new(raw_u, raw_v), face_aspect)
                            .to_array()
                    } else {
                        [wp.dot(w_u_dir) * 0.03, wp.dot(w_v_dir) * 0.03]
                    };
                    let lm_uv = if let Some(rect) = lm_rect_opt {
                        let lu = ((lv - lm_o).dot(lm_u) / lm_u_sq).clamp(0.0, 1.0);
                        let lvp = ((lv - lm_o).dot(lm_v) / lm_v_sq).clamp(0.0, 1.0);
                        let du = rect.uv_max[0] - rect.uv_min[0];
                        let dv = rect.uv_max[1] - rect.uv_min[1];
                        [rect.uv_min[0] + du * lu, rect.uv_min[1] + dv * lvp, rect.layer as f32]
                    } else {
                        [-1.0, -1.0, 0.0]
                    };
                    (
                        Vertex::new(wp.to_array(), color_rgba, normal, uv, emission, gloss, reflect),
                        lm_uv,
                        wp,
                    )
                };

                let (v0, lm0, wp0) = make_vert(f.indices[0]);
                for i in 1..(f.indices.len() - 1) {
                    let (v1, lm1, wp1) = make_vert(f.indices[i]);
                    let (v2, lm2, wp2) = make_vert(f.indices[i + 1]);
                    if (wp1 - wp0).cross(wp2 - wp0).dot(world_norm) >= 0.0 {
                        target_list.push(v0);
                        target_list.push(v1);
                        target_list.push(v2);
                        lm_list.push(lm0);
                        lm_list.push(lm1);
                        lm_list.push(lm2);
                    } else {
                        target_list.push(v0);
                        target_list.push(v2);
                        target_list.push(v1);
                        lm_list.push(lm0);
                        lm_list.push(lm2);
                        lm_list.push(lm1);
                    }
                }
            }
            return face_batches;
        }

        let is_id_rot = ent.is_identity_rot();
        let q = if is_id_rot { Quat::IDENTITY } else { ent.rot_quat() };
        let plane_index = PlaneIndex::build_from_entities(occluder_entities, &door_groups, texture_manager);
        let our_meta = PlaneIndex::build_entity_meta(ent, &door_groups, texture_manager);
        let unaligned_or_poly: Vec<CoplanarCandidate<'_>> = occluder_entities
            .iter()
            .filter(|e| {
                !e.is_hole
                    && !e.is_portal
                    && !e.is_animating
                    && (e.is_poly() || !e.is_identity_rot())
            })
            .map(|e| CoplanarCandidate::from_entity(e, &door_groups))
            .collect();
        let all_occluder_refs: Vec<CoplanarCandidate<'_>> = occluder_entities
            .iter()
            .filter(|e| !e.is_hole && !e.is_portal && !e.is_animating)
            .map(|e| CoplanarCandidate::from_entity(e, &door_groups))
            .collect();
        let basis_local_pair = if !is_id_rot {
            Some(collect_basis_aligned_neighbors(
                ent,
                occluder_entities,
                &door_groups,
                texture_manager,
            ))
        } else {
            None
        };

        let final_scale = ent.scale;
        let dx = final_scale.x * 0.5;
        let dy = final_scale.y * 0.5;
        let dz = final_scale.z * 0.5;

        let xform_pt = |lp: Vec3| -> Vec3 {
            if is_id_rot { ent.pos + lp } else { ent.pos + q * lp }
        };

        let lpb1 = Vec3::new(-dx, -dy, dz);
        let lpb2 = Vec3::new(dx, -dy, dz);
        let lpb3 = Vec3::new(dx, -dy, -dz);
        let lpb4 = Vec3::new(-dx, -dy, -dz);
        let lpt1 = Vec3::new(-dx, dy, dz);
        let lpt2 = Vec3::new(dx, dy, dz);
        let lpt3 = Vec3::new(dx, dy, -dz);
        let lpt4 = Vec3::new(-dx, dy, -dz);

        let ao_factor = ent.brightness;
        let face_defs = [
            (0usize, lpb2, lpb3, lpt3, lpt2, Vec3::X, Vec3::new(dx, 0.0, 0.0)),
            (1usize, lpb4, lpb1, lpt1, lpt4, Vec3::NEG_X, Vec3::new(-dx, 0.0, 0.0)),
            (2usize, lpt1, lpt2, lpt3, lpt4, Vec3::Y, Vec3::new(0.0, dy, 0.0)),
            (3usize, lpb4, lpb3, lpb2, lpb1, Vec3::NEG_Y, Vec3::new(0.0, -dy, 0.0)),
            (4usize, lpb1, lpb2, lpt2, lpt1, Vec3::Z, Vec3::new(0.0, 0.0, dz)),
            (5usize, lpb3, lpb4, lpt4, lpt3, Vec3::NEG_Z, Vec3::new(0.0, 0.0, -dz)),
        ];

        for (c_idx, lc1, lc2, _lc3, lc4, local_normal_vec, lf_center) in face_defs {
            let c1 = xform_pt(lc1);
            let c2 = xform_pt(lc2);
            let c4 = xform_pt(lc4);
            let f_center = xform_pt(lf_center);
            let normal_vec = if is_id_rot {
                local_normal_vec
            } else {
                (q * local_normal_vec).normalize_or_zero()
            };
            face_batches[c_idx].0 = f_center;
            let u_vec = c2 - c1;
            let v_vec = c4 - c1;
            let lu_vec = lc2 - lc1;
            let lv_vec = lc4 - lc1;
            let mut clip_rects = if is_id_rot {
                clip_face_with_plane_index_sealed(
                    &our_meta,
                    c_idx,
                    c1,
                    u_vec,
                    v_vec,
                    &plane_index,
                    &[],
                )
            } else if let Some((ref local_our, ref local_aligned)) = basis_local_pair {
                clip_axis_aligned_face_against_meta_sealed(
                    local_our,
                    c_idx,
                    lc1,
                    lu_vec,
                    lv_vec,
                    local_aligned.iter(),
                )
            } else {
                vec![(
                    FaceClipRect {
                        u0: 0.0,
                        v0: 0.0,
                        u1: 1.0,
                        v1: 1.0,
                        recessed: false,
                    },
                    [0.0; 4],
                )]
            };
            if clip_rects.is_empty() {
                continue;
            }
            let recess_cands: &[CoplanarCandidate<'_>] = if is_id_rot {
                &unaligned_or_poly
            } else {
                &all_occluder_refs
            };
            if !recess_cands.is_empty() {
                let face_meta = our_meta.faces[c_idx];
                for (cr, _) in &mut clip_rects {
                    if cr.recessed {
                        continue;
                    }
                    let rc1 = c1 + u_vec * cr.u0 + v_vec * cr.v0;
                    let rc2 = c1 + u_vec * cr.u1 + v_vec * cr.v0;
                    let rc3 = c1 + u_vec * cr.u1 + v_vec * cr.v1;
                    let rc4 = c1 + u_vec * cr.u0 + v_vec * cr.v1;
                    let sub_area = face_meta.area * (cr.u1 - cr.u0) * (cr.v1 - cr.v0);
                    if check_coplanar_recess_against_unaligned(
                        ent,
                        q,
                        our_meta.is_door_member,
                        &[rc1, rc2, rc3, rc4],
                        normal_vec,
                        sub_area,
                        face_meta.is_opaque,
                        face_meta.is_visible_trans,
                        ent.density,
                        true,
                        recess_cands,
                        texture_manager,
                    ) {
                        cr.recessed = true;
                    }
                }
            }

            let mut target_tex_id = white_tex_id;
            let mut target_mode = 0;
            let mut has_texture = false;

            if let Some(tex_path) = &ent.faces_textures[c_idx] {
                if !texture_manager.is_audio_texture(tex_path) {
                    if let Some(found_id) = texture_manager.load_from_file(tex_path) {
                        target_tex_id = found_id;
                        target_mode = if ent.faces_tiling[c_idx] { 2 } else { 1 };
                        has_texture = true;
                    }
                } else {
                    let _ = texture_manager.load_from_file(tex_path);
                }
            }

            let col = ent.faces_colors[c_idx];
            let base_alpha = col[3];
            let is_transparent = base_alpha < 0.99;
            let batch_key = (target_tex_id, target_mode, is_transparent);
            let (target_list, lm_list) = face_batches[c_idx].1.entry(batch_key).or_default();

            let r = col[0] * ao_factor;
            let g = col[1] * ao_factor;
            let b = col[2] * ao_factor;
            let a = base_alpha;
            let emission = col[4];
            let gloss = col[5];
            let tex_has_alpha = has_texture
                && ent.faces_textures[c_idx]
                    .as_deref()
                    .and_then(|tp| texture_manager.get_texture_info(tp))
                    .map_or(false, |info| info.has_alpha);
            let reflect = crate::tools::door::encode_surface_reflect_ex(
                ent.faces_reflectivity[c_idx],
                ent.density,
                is_transparent || tex_has_alpha,
            );

            let mut face_aspect = 1.0f32;
            if c_idx == 0 || c_idx == 1 {
                if final_scale.y > 0.001 {
                    face_aspect = final_scale.z / final_scale.y;
                }
            } else if c_idx == 2 || c_idx == 3 {
                if final_scale.z > 0.001 {
                    face_aspect = final_scale.x / final_scale.z;
                }
            } else if c_idx == 4 || c_idx == 5 {
                if final_scale.y > 0.001 {
                    face_aspect = final_scale.x / final_scale.y;
                }
            }

            let (plane_ax, _, _, _, _) = FACE_AXES_META[c_idx];
            let recess_dist = (final_scale[plane_ax] * 0.25).min(0.002);
            let normal = normal_vec.to_array();
            let color_rgba = [r, g, b, a];
            let lm_rect_opt = if !ent.is_door {
                lm_layout.face_rects.get(&(ent.uid.clone(), c_idx)).copied()
            } else {
                None
            };

            for (cr, seal_pads) in clip_rects {
                let (eu0, ev0, eu1, ev1) = if cr.recessed {
                    (cr.u0, cr.v0, cr.u1, cr.v1)
                } else {
                    (
                        cr.u0 - seal_pads[0],
                        cr.v0 - seal_pads[1],
                        cr.u1 + seal_pads[2],
                        cr.v1 + seal_pads[3],
                    )
                };
                let offset_vec = if cr.recessed {
                    -normal_vec * recess_dist
                } else {
                    Vec3::ZERO
                };
                let sc1 = (c1 + u_vec * eu0 + v_vec * ev0 + offset_vec).to_array();
                let sc2 = (c1 + u_vec * eu1 + v_vec * ev0 + offset_vec).to_array();
                let sc3 = (c1 + u_vec * eu1 + v_vec * ev1 + offset_vec).to_array();
                let sc4 = (c1 + u_vec * eu0 + v_vec * ev1 + offset_vec).to_array();

                let (uv1, uv2, uv3, uv4) = if has_texture {
                    let uv_data = &ent.faces_uv_data[c_idx];
                    (
                        uv_data.transform_face_uv(Vec2::new(cr.u0, cr.v0), face_aspect).to_array(),
                        uv_data.transform_face_uv(Vec2::new(cr.u1, cr.v0), face_aspect).to_array(),
                        uv_data.transform_face_uv(Vec2::new(cr.u1, cr.v1), face_aspect).to_array(),
                        uv_data.transform_face_uv(Vec2::new(cr.u0, cr.v1), face_aspect).to_array(),
                    )
                } else {
                    let noise_scale = 0.03f32;
                    let get_local_uv = |lp: Vec3| -> [f32; 2] {
                        let pt = (ent.pos + lp).to_array();
                        if c_idx == 0 || c_idx == 1 {
                            [pt[2] * noise_scale, pt[1] * noise_scale]
                        } else if c_idx == 2 || c_idx == 3 {
                            [pt[0] * noise_scale, pt[2] * noise_scale]
                        } else {
                            [pt[0] * noise_scale, pt[1] * noise_scale]
                        }
                    };
                    let l_off = if cr.recessed { -local_normal_vec * recess_dist } else { Vec3::ZERO };
                    (
                        get_local_uv(lc1 + lu_vec * eu0 + lv_vec * ev0 + l_off),
                        get_local_uv(lc1 + lu_vec * eu1 + lv_vec * ev0 + l_off),
                        get_local_uv(lc1 + lu_vec * eu1 + lv_vec * ev1 + l_off),
                        get_local_uv(lc1 + lu_vec * eu0 + lv_vec * ev1 + l_off),
                    )
                };

                target_list.push(Vertex::new(sc1, color_rgba, normal, uv1, emission, gloss, reflect));
                target_list.push(Vertex::new(sc2, color_rgba, normal, uv2, emission, gloss, reflect));
                target_list.push(Vertex::new(sc3, color_rgba, normal, uv3, emission, gloss, reflect));

                target_list.push(Vertex::new(sc1, color_rgba, normal, uv1, emission, gloss, reflect));
                target_list.push(Vertex::new(sc3, color_rgba, normal, uv3, emission, gloss, reflect));
                target_list.push(Vertex::new(sc4, color_rgba, normal, uv4, emission, gloss, reflect));

                let (lu1, lu2, lu3, lu4) = if let Some(rect) = lm_rect_opt {
                    let lyr = rect.layer as f32;
                    let du = rect.uv_max[0] - rect.uv_min[0];
                    let dv = rect.uv_max[1] - rect.uv_min[1];
                    (
                        [rect.uv_min[0] + du * cr.u0, rect.uv_min[1] + dv * cr.v0, lyr],
                        [rect.uv_min[0] + du * cr.u1, rect.uv_min[1] + dv * cr.v0, lyr],
                        [rect.uv_min[0] + du * cr.u1, rect.uv_min[1] + dv * cr.v1, lyr],
                        [rect.uv_min[0] + du * cr.u0, rect.uv_min[1] + dv * cr.v1, lyr],
                    )
                } else {
                    ([-1.0, -1.0, 0.0], [-1.0, -1.0, 0.0], [-1.0, -1.0, 0.0], [-1.0, -1.0, 0.0])
                };
                lm_list.push(lu1);
                lm_list.push(lu2);
                lm_list.push(lu3);

                lm_list.push(lu1);
                lm_list.push(lu3);
                lm_list.push(lu4);
            }
        }

        face_batches
    }
}