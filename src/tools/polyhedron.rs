use glam::{DVec2, DVec3, Vec3};

use crate::config::MAX_OBJECT_SPHERE_DIAMETER;
use crate::math::{box_fits_in_sphere, points_fit_in_sphere, prism_2d_fits_in_sphere};
use crate::scene::{default_face_uv_axes, Entity, PolyFace, PolyhedronData, Scene, UvData};

#[inline]
pub fn polyhedron_data_fits_max_sphere(poly: &PolyhedronData) -> bool {
    let verts: Vec<Vec3> = poly.verts.iter().map(|&v| Vec3::from_array(v)).collect();
    points_fit_in_sphere(&verts, MAX_OBJECT_SPHERE_DIAMETER)
}

#[inline]
pub fn ground_hole_poly_fits_max_sphere(world_poly: &[Vec3]) -> bool {
    prism_2d_fits_in_sphere(world_poly, 0.05, Vec3::Y, MAX_OBJECT_SPHERE_DIAMETER)
}

#[inline]
pub fn compute_convex_hull_2d_d(pts: &[DVec2]) -> Vec<usize> {
    if pts.len() < 3 {
        return (0..pts.len()).collect();
    }
    let mut order: Vec<usize> = (0..pts.len()).collect();
    order.sort_by(|&a, &b| {
        pts[a]
            .x
            .total_cmp(&pts[b].x)
            .then_with(|| pts[a].y.total_cmp(&pts[b].y))
    });

    let cross = |o: DVec2, a: DVec2, b: DVec2| -> f64 {
        (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
    };

    let mut lower: Vec<usize> = Vec::with_capacity(order.len());
    for &idx in &order {
        while lower.len() >= 2 {
            let l = lower.len();
            if cross(pts[lower[l - 2]], pts[lower[l - 1]], pts[idx]) <= 1e-9 {
                lower.pop();
            } else {
                break;
            }
        }
        lower.push(idx);
    }

    let mut upper: Vec<usize> = Vec::with_capacity(order.len());
    for &idx in order.iter().rev() {
        while upper.len() >= 2 {
            let l = upper.len();
            if cross(pts[upper[l - 2]], pts[upper[l - 1]], pts[idx]) <= 1e-9 {
                upper.pop();
            } else {
                break;
            }
        }
        upper.push(idx);
    }

    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

pub fn compute_convex_hull_2d_f32(pts: &[glam::Vec2]) -> Vec<glam::Vec2> {
    let d_pts: Vec<DVec2> = pts.iter().map(|p| DVec2::new(p.x as f64, p.y as f64)).collect();
    let mut dedup: Vec<DVec2> = Vec::with_capacity(d_pts.len());
    for p in d_pts {
        if !dedup.iter().any(|&e| (e - p).length_squared() < 1e-10) {
            dedup.push(p);
        }
    }
    let hull_idx = compute_convex_hull_2d_d(&dedup);
    hull_idx
        .into_iter()
        .map(|i| glam::Vec2::new(dedup[i].x as f32, dedup[i].y as f32))
        .collect()
}

#[inline]
fn ortho_basis_d(n: DVec3) -> (DVec3, DVec3) {
    let up_ref = if n.y.abs() < 0.9 {
        DVec3::Y
    } else {
        DVec3::NEG_Z
    };
    let u = up_ref.cross(n).normalize();
    let v = n.cross(u).normalize();
    (u, v)
}

#[inline]
fn polygon_area_d(verts: &[DVec3], indices: &[usize], n: DVec3) -> f64 {
    if indices.len() < 3 {
        return 0.0;
    }
    let v0 = verts[indices[0]];
    let mut sum = DVec3::ZERO;
    for i in 1..(indices.len() - 1) {
        let a = verts[indices[i]] - v0;
        let b = verts[indices[i + 1]] - v0;
        sum += a.cross(b);
    }
    0.5 * sum.dot(n)
}

fn finalize_world_poly_data(
    world_verts: Vec<DVec3>,
    world_faces: Vec<(Vec<usize>, DVec3, [f32; 6], Option<String>, UvData, bool, f32, Option<(DVec3, DVec3, DVec3)>)>,
) -> Option<(Vec3, Vec3, PolyhedronData)> {
    if world_verts.len() < 4 || world_faces.len() < 4 {
        return None;
    }

    let mut used = vec![false; world_verts.len()];
    for (idxs, ..) in &world_faces {
        for &i in idxs {
            if i < used.len() {
                used[i] = true;
            }
        }
    }

    let mut remap = vec![u16::MAX; world_verts.len()];
    let mut compact_verts_d: Vec<DVec3> = Vec::with_capacity(world_verts.len());
    for (i, &u) in used.iter().enumerate() {
        if u {
            remap[i] = compact_verts_d.len() as u16;
            compact_verts_d.push(world_verts[i]);
        }
    }
    if compact_verts_d.len() < 4 {
        return None;
    }

    let mut w_min = DVec3::splat(f64::INFINITY);
    let mut w_max = DVec3::splat(f64::NEG_INFINITY);
    for &v in &compact_verts_d {
        w_min = w_min.min(v);
        w_max = w_max.max(v);
    }
    let w_center = (w_min + w_max) * 0.5;
    let w_scale = (w_max - w_min).max(DVec3::splat(0.005));

    let local_verts_f32: Vec<Vec3> = compact_verts_d
        .iter()
        .map(|&v| {
            let lv = v - w_center;
            Vec3::new(lv.x as f32, lv.y as f32, lv.z as f32)
        })
        .collect();

    let mut faces: Vec<PolyFace> = Vec::with_capacity(world_faces.len());
    for (idxs, norm, color, texture, uv_data, tiling, reflectivity, custom_uv) in world_faces {
        let mut f_idxs: Vec<u16> = Vec::with_capacity(idxs.len());
        for i in idxs {
            let r = remap[i];
            if r != u16::MAX {
                f_idxs.push(r);
            }
        }
        if f_idxs.len() < 3 {
            continue;
        }
        let n_f32 = Vec3::new(norm.x as f32, norm.y as f32, norm.z as f32).normalize_or_zero();
        let (uv_origin, uv_u, uv_v) = if let Some((wo, wu, wv)) = custom_uv {
            let lo = wo - w_center;
            (
                Vec3::new(lo.x as f32, lo.y as f32, lo.z as f32),
                Vec3::new(wu.x as f32, wu.y as f32, wu.z as f32),
                Vec3::new(wv.x as f32, wv.y as f32, wv.z as f32),
            )
        } else {
            default_face_uv_axes(&local_verts_f32, &f_idxs, n_f32)
        };
        faces.push(PolyFace {
            indices: f_idxs,
            normal: n_f32.to_array(),
            color,
            texture,
            uv_data,
            tiling,
            reflectivity,
            uv_origin: uv_origin.to_array(),
            uv_u: uv_u.to_array(),
            uv_v: uv_v.to_array(),
        });
    }

    if faces.len() < 4 {
        return None;
    }

    Some((
        Vec3::new(w_center.x as f32, w_center.y as f32, w_center.z as f32),
        Vec3::new(w_scale.x as f32, w_scale.y as f32, w_scale.z as f32),
        PolyhedronData {
            verts: local_verts_f32.into_iter().map(|v| v.to_array()).collect(),
            faces,
        },
    ))
}

/// Строит выпуклую призму (K+2 граней) из плоского набора точек `world_poly`,
/// автоматически вычисляя 2D выпуклую оболочку без самопересечений и выдавливая на `thickness` вдоль `plane_normal`.
pub fn build_prism_from_2d_polygon(
    world_poly: &[Vec3],
    plane_normal: Vec3,
    thickness: f32,
    symmetric: bool,
    color: [f32; 6],
    texture: Option<String>,
    is_tiling: bool,
    reflectivity: f32,
) -> Option<(Vec3, Vec3, PolyhedronData)> {
    let mut pts_d: Vec<DVec3> = Vec::with_capacity(world_poly.len());
    for &p in world_poly {
        let dp = DVec3::new(p.x as f64, p.y as f64, p.z as f64);
        if !pts_d.iter().any(|&e| (e - dp).length_squared() < 1e-8) {
            pts_d.push(dp);
        }
    }
    if pts_d.len() < 3 {
        return None;
    }
    let mut n_d = DVec3::new(
        plane_normal.x as f64,
        plane_normal.y as f64,
        plane_normal.z as f64,
    )
    .normalize_or_zero();
    if n_d.length_squared() < 0.5 {
        n_d = DVec3::Y;
    }
    let (u_dir, v_dir) = ortho_basis_d(n_d);
    let p0 = pts_d[0];
    let avg_n = pts_d.iter().map(|p| p.dot(n_d)).sum::<f64>() / pts_d.len() as f64;
    let pts_2d: Vec<DVec2> = pts_d
        .iter()
        .map(|&p| {
            let rel = p - p0;
            DVec2::new(rel.dot(u_dir), rel.dot(v_dir))
        })
        .collect();
    let hull_idx = compute_convex_hull_2d_d(&pts_2d);
    if hull_idx.len() < 3 {
        return None;
    }

    let k = hull_idx.len();
    let thick = (thickness.abs() as f64).max(0.01);
    let sign = if thickness < 0.0 { -1.0 } else { 1.0 };
    let ext_dir = n_d * sign;
    let (off_bot, off_top) = if symmetric {
        (-ext_dir * (thick * 0.5), ext_dir * (thick * 0.5))
    } else {
        (DVec3::ZERO, ext_dir * thick)
    };

    let mut verts: Vec<DVec3> = Vec::with_capacity(k * 2);
    for &hi in &hull_idx {
        let base_p = p0 + u_dir * pts_2d[hi].x + v_dir * pts_2d[hi].y;
        let flat_p = base_p + n_d * (avg_n - base_p.dot(n_d));
        verts.push(flat_p + off_bot);
    }
    for i in 0..k {
        let flat_p = verts[i] - off_bot;
        verts.push(flat_p + off_top);
    }

    let mut faces = Vec::with_capacity(k + 2);
    let bot_idxs: Vec<usize> = if sign > 0.0 {
        (0..k).rev().collect()
    } else {
        (0..k).collect()
    };
    if polygon_area_d(&verts, &bot_idxs, -ext_dir).abs() < 1e-6 {
        return None;
    }
    faces.push((
        bot_idxs,
        -ext_dir,
        color,
        texture.clone(),
        UvData::default(),
        is_tiling,
        reflectivity,
        None,
    ));

    let top_idxs: Vec<usize> = if sign > 0.0 {
        (k..2 * k).collect()
    } else {
        (k..2 * k).rev().collect()
    };
    faces.push((
        top_idxs,
        ext_dir,
        color,
        texture.clone(),
        UvData::default(),
        is_tiling,
        reflectivity,
        None,
    ));

    for i in 0..k {
        let j = (i + 1) % k;
        let side_idxs = if sign > 0.0 {
            vec![i, j, k + j, k + i]
        } else {
            vec![j, i, k + i, k + j]
        };
        let e_dir = (verts[j] - verts[i]).normalize_or_zero();
        let side_n = e_dir.cross(n_d).normalize_or_zero();
        if side_n.length_squared() > 0.5 {
            faces.push((
                side_idxs,
                side_n,
                color,
                texture.clone(),
                UvData::default(),
                is_tiling,
                reflectivity,
                None,
            ));
        }
    }

    finalize_world_poly_data(verts, faces)
}

/// Строит замкнутый выпуклый многогранник без самопересечений по произвольному набору точек в 3D.
/// Если точки лежат в одной плоскости, строит 2D выпуклую призму толщиной `default_thickness`.
/// Если точки образуют 3D объём, строит 3D выпуклую оболочку с объединением копланарных граней.
pub fn build_convex_polyhedron_from_points(
    world_points: &[Vec3],
    default_thickness: f32,
    fallback_normal: Vec3,
    color: [f32; 6],
    texture: Option<String>,
    is_tiling: bool,
    reflectivity: f32,
) -> Option<(Vec3, Vec3, PolyhedronData)> {
    let mut pts: Vec<DVec3> = Vec::with_capacity(world_points.len());
    for &p in world_points {
        let dp = DVec3::new(p.x as f64, p.y as f64, p.z as f64);
        if !pts.iter().any(|&e| (e - dp).length_squared() < 1e-8) {
            pts.push(dp);
        }
    }
    if pts.len() < 3 {
        return None;
    }

    let mut i0 = 0usize;
    let mut i1 = 1usize;
    let mut best_d2 = -1.0f64;
    for a in 0..pts.len() {
        for b in (a + 1)..pts.len() {
            let d2 = (pts[b] - pts[a]).length_squared();
            if d2 > best_d2 {
                best_d2 = d2;
                i0 = a;
                i1 = b;
            }
        }
    }
    if best_d2 < 1e-8 {
        return None;
    }

    let line_dir = (pts[i1] - pts[i0]).normalize();
    let mut i2 = 0usize;
    let mut best_area2 = -1.0f64;
    for c in 0..pts.len() {
        if c == i0 || c == i1 {
            continue;
        }
        let cross_v = (pts[c] - pts[i0]).cross(line_dir);
        let a2 = cross_v.length_squared();
        if a2 > best_area2 {
            best_area2 = a2;
            i2 = c;
        }
    }
    if best_area2 < 1e-10 {
        return None;
    }

    let mut base_n = (pts[i1] - pts[i0]).cross(pts[i2] - pts[i0]).normalize();
    let fb_d = DVec3::new(
        fallback_normal.x as f64,
        fallback_normal.y as f64,
        fallback_normal.z as f64,
    )
    .normalize_or_zero();
    if fb_d.length_squared() > 0.5 && base_n.dot(fb_d) < 0.0 {
        base_n = -base_n;
    }

    let mut i3 = 0usize;
    let mut max_plane_dist = -1.0f64;
    for d in 0..pts.len() {
        if d == i0 || d == i1 || d == i2 {
            continue;
        }
        let dist = (pts[d] - pts[i0]).dot(base_n).abs();
        if dist > max_plane_dist {
            max_plane_dist = dist;
            i3 = d;
        }
    }

    if max_plane_dist < 0.004 {
        let base_n_f32 = Vec3::new(base_n.x as f32, base_n.y as f32, base_n.z as f32);
        return build_prism_from_2d_polygon(
            world_points,
            base_n_f32,
            default_thickness.max(0.01),
            false,
            color,
            texture,
            is_tiling,
            reflectivity,
        );
    }

    #[derive(Clone, Copy)]
    struct Tri {
        v: [usize; 3],
        n: DVec3,
    }

    let interior = (pts[i0] + pts[i1] + pts[i2] + pts[i3]) * 0.25;
    let make_tri = |a: usize, b: usize, c: usize| -> Tri {
        let mut n = (pts[b] - pts[a]).cross(pts[c] - pts[a]).normalize_or_zero();
        let mut tri = [a, b, c];
        if (interior - pts[a]).dot(n) > 0.0 {
            tri.swap(1, 2);
            n = -n;
        }
        Tri { v: tri, n }
    };

    let mut tris = vec![
        make_tri(i0, i1, i2),
        make_tri(i0, i1, i3),
        make_tri(i0, i2, i3),
        make_tri(i1, i2, i3),
    ];

    for (pi, &p) in pts.iter().enumerate() {
        if pi == i0 || pi == i1 || pi == i2 || pi == i3 {
            continue;
        }
        let mut visible: Vec<bool> = tris
            .iter()
            .map(|t| (p - pts[t.v[0]]).dot(t.n) > 1e-8)
            .collect();
        if !visible.iter().any(|&v| v) {
            continue;
        }

        loop {
            let mut expanded = false;
            for ti in 0..tris.len() {
                if !visible[ti] {
                    continue;
                }
                let tv = tris[ti].v;
                for ei in 0..3 {
                    let u = tv[ei];
                    let v = tv[(ei + 1) % 3];
                    if (pts[v] - pts[u]).cross(p - pts[u]).length_squared() < 1e-11 {
                        for tj in 0..tris.len() {
                            if !visible[tj] {
                                let ov = tris[tj].v;
                                let has_rev = (0..3).any(|ej| {
                                    ov[ej] == v && ov[(ej + 1) % 3] == u
                                });
                                if has_rev && (p - pts[ov[0]]).dot(tris[tj].n).abs() <= 1e-6 {
                                    visible[tj] = true;
                                    expanded = true;
                                }
                            }
                        }
                    }
                }
            }
            if !expanded {
                break;
            }
        }

        let mut horizon: Vec<(usize, usize)> = Vec::new();
        for (ti, t) in tris.iter().enumerate() {
            if !visible[ti] {
                continue;
            }
            for ei in 0..3 {
                let u = t.v[ei];
                let v = t.v[(ei + 1) % 3];
                let opp_visible = tris.iter().enumerate().any(|(tj, ot)| {
                    visible[tj]
                        && tj != ti
                        && (0..3).any(|ej| ot.v[ej] == v && ot.v[(ej + 1) % 3] == u)
                });
                if !opp_visible {
                    horizon.push((u, v));
                }
            }
        }

        let mut idx = 0usize;
        tris.retain(|_| {
            let keep = !visible[idx];
            idx += 1;
            keep
        });

        for (u, v) in horizon {
            if (pts[v] - pts[u]).cross(p - pts[u]).length_squared() > 1e-12 {
                tris.push(make_tri(u, v, pi));
            }
        }
    }

    struct CoplanarGroup {
        n: DVec3,
        d: f64,
        vert_set: Vec<usize>,
    }
    let mut groups: Vec<CoplanarGroup> = Vec::new();
    for t in &tris {
        let d = t.n.dot(pts[t.v[0]]);
        if let Some(g) = groups
            .iter_mut()
            .find(|g| g.n.dot(t.n) > 0.9999 && (g.d - d).abs() < 1e-4)
        {
            for &vi in &t.v {
                if !g.vert_set.contains(&vi) {
                    g.vert_set.push(vi);
                }
            }
        } else {
            groups.push(CoplanarGroup {
                n: t.n,
                d,
                vert_set: t.v.to_vec(),
            });
        }
    }

    let mut faces = Vec::with_capacity(groups.len());
    for g in groups {
        if g.vert_set.len() < 3 {
            continue;
        }
        let (u_dir, v_dir) = ortho_basis_d(g.n);
        let p_ref = pts[g.vert_set[0]];
        let proj_2d: Vec<DVec2> = g
            .vert_set
            .iter()
            .map(|&vi| {
                let rel = pts[vi] - p_ref;
                DVec2::new(rel.dot(u_dir), rel.dot(v_dir))
            })
            .collect();
        let hull_local = compute_convex_hull_2d_d(&proj_2d);
        if hull_local.len() < 3 {
            continue;
        }
        let poly_indices: Vec<usize> = hull_local.into_iter().map(|hi| g.vert_set[hi]).collect();
        if polygon_area_d(&pts, &poly_indices, g.n).abs() < 1e-6 {
            continue;
        }
        faces.push((
            poly_indices,
            g.n,
            color,
            texture.clone(),
            UvData::default(),
            is_tiling,
            reflectivity,
            None,
        ));
    }

    finalize_world_poly_data(pts, faces)
}

/// Разрезает локальный `PolyhedronData` плоскостью `(plane_pt, plane_norm)`
/// на отрицательную сторону (`(p - plane_pt).dot(plane_norm) <= 0`) и положительную (`>= 0`),
/// сохраняя материалы и точные UV-проекции на всех существующих гранях.
pub fn clip_polyhedron_by_plane(
    poly: &PolyhedronData,
    plane_pt: Vec3,
    plane_norm: Vec3,
) -> (Option<PolyhedronData>, Option<PolyhedronData>) {
    let pn = DVec3::new(
        plane_norm.x as f64,
        plane_norm.y as f64,
        plane_norm.z as f64,
    )
    .normalize_or_zero();
    if pn.length_squared() < 0.5 {
        return (Some(poly.clone()), None);
    }
    let pp = DVec3::new(plane_pt.x as f64, plane_pt.y as f64, plane_pt.z as f64);

    let verts_d: Vec<DVec3> = poly
        .verts
        .iter()
        .map(|&v| DVec3::new(v[0] as f64, v[1] as f64, v[2] as f64))
        .collect();

    const EPS: f64 = 1e-6;

    struct RawSide {
        verts: Vec<DVec3>,
        faces: Vec<(Vec<usize>, DVec3, [f32; 6], Option<String>, UvData, bool, f32, DVec3, DVec3, DVec3)>,
        cap_pts: Vec<DVec3>,
    }

    impl RawSide {
        fn add_vert(&mut self, p: DVec3) -> usize {
            for (i, &ex) in self.verts.iter().enumerate() {
                if (ex - p).length_squared() < 1e-10 {
                    return i;
                }
            }
            let idx = self.verts.len();
            self.verts.push(p);
            idx
        }
        fn add_cap(&mut self, p: DVec3) {
            if !self.cap_pts.iter().any(|&ex| (ex - p).length_squared() < 1e-10) {
                self.cap_pts.push(p);
            }
        }
    }

    let mut neg = RawSide {
        verts: Vec::new(),
        faces: Vec::new(),
        cap_pts: Vec::new(),
    };
    let mut pos = RawSide {
        verts: Vec::new(),
        faces: Vec::new(),
        cap_pts: Vec::new(),
    };

    for f in &poly.faces {
        if f.indices.len() < 3 {
            continue;
        }
        let fn_d = DVec3::new(f.normal[0] as f64, f.normal[1] as f64, f.normal[2] as f64)
            .normalize_or_zero();
        let uv_o = DVec3::new(f.uv_origin[0] as f64, f.uv_origin[1] as f64, f.uv_origin[2] as f64);
        let uv_u = DVec3::new(f.uv_u[0] as f64, f.uv_u[1] as f64, f.uv_u[2] as f64);
        let uv_v = DVec3::new(f.uv_v[0] as f64, f.uv_v[1] as f64, f.uv_v[2] as f64);

        let mut neg_poly: Vec<DVec3> = Vec::with_capacity(f.indices.len() + 2);
        let mut pos_poly: Vec<DVec3> = Vec::with_capacity(f.indices.len() + 2);

        let n_idx = f.indices.len();
        for i in 0..n_idx {
            let va = verts_d[f.indices[i] as usize];
            let vb = verts_d[f.indices[(i + 1) % n_idx] as usize];
            let da = (va - pp).dot(pn);
            let db = (vb - pp).dot(pn);

            if da <= EPS {
                neg_poly.push(va);
                if da >= -EPS {
                    neg.add_cap(va);
                }
            }
            if da >= -EPS {
                pos_poly.push(va);
                if da <= EPS {
                    pos.add_cap(va);
                }
            }
            if (da > EPS && db < -EPS) || (da < -EPS && db > EPS) {
                let t = (da / (da - db)).clamp(0.0, 1.0);
                let inter = va + (vb - va) * t;
                neg_poly.push(inter);
                pos_poly.push(inter);
                neg.add_cap(inter);
                pos.add_cap(inter);
            }
        }

        let push_face = |side: &mut RawSide, poly_pts: Vec<DVec3>| {
            let mut clean_pts: Vec<DVec3> = Vec::with_capacity(poly_pts.len());
            for p in poly_pts {
                if clean_pts.last().map_or(true, |&prev| (prev - p).length_squared() > 1e-10) {
                    clean_pts.push(p);
                }
            }
            if clean_pts.len() >= 2 && (clean_pts[0] - *clean_pts.last().unwrap()).length_squared() <= 1e-10 {
                clean_pts.pop();
            }
            if clean_pts.len() < 3 {
                return;
            }
            let idxs: Vec<usize> = clean_pts.into_iter().map(|p| side.add_vert(p)).collect();
            if idxs.len() >= 3 && polygon_area_d(&side.verts, &idxs, fn_d).abs() > 1e-7 {
                side.faces.push((
                    idxs,
                    fn_d,
                    f.color,
                    f.texture.clone(),
                    f.uv_data.clone(),
                    f.tiling,
                    f.reflectivity,
                    uv_o,
                    uv_u,
                    uv_v,
                ));
            }
        };

        push_face(&mut neg, neg_poly);
        push_face(&mut pos, pos_poly);
    }

    let build_side_poly = |mut side: RawSide, cap_norm: DVec3| -> Option<PolyhedronData> {
        if side.faces.len() < 3 || side.cap_pts.len() < 3 {
            if side.faces.len() >= 4 && side.verts.len() >= 4 {
                return finalize_local_poly_raw(side.verts, side.faces);
            }
            return None;
        }
        let (u_dir, v_dir) = ortho_basis_d(cap_norm);
        let c_ref = side.cap_pts[0];
        let proj_2d: Vec<DVec2> = side
            .cap_pts
            .iter()
            .map(|&p| {
                let rel = p - c_ref;
                DVec2::new(rel.dot(u_dir), rel.dot(v_dir))
            })
            .collect();
        let hull = compute_convex_hull_2d_d(&proj_2d);
        if hull.len() >= 3 {
            let cap_idxs: Vec<usize> = hull
                .into_iter()
                .map(|hi| side.add_vert(side.cap_pts[hi]))
                .collect();
            if polygon_area_d(&side.verts, &cap_idxs, cap_norm).abs() > 1e-7 {
                let best_mat_face = poly
                    .faces
                    .iter()
                    .max_by(|a, b| {
                        let da = DVec3::new(a.normal[0] as f64, a.normal[1] as f64, a.normal[2] as f64).dot(cap_norm);
                        let db = DVec3::new(b.normal[0] as f64, b.normal[1] as f64, b.normal[2] as f64).dot(cap_norm);
                        da.total_cmp(&db)
                    })
                    .unwrap_or(&poly.faces[0]);

                let mut min_u = f64::INFINITY;
                let mut max_u = f64::NEG_INFINITY;
                let mut min_v = f64::INFINITY;
                let mut max_v = f64::NEG_INFINITY;
                let mut sum_n = 0.0f64;
                for &vi in &cap_idxs {
                    let p = side.verts[vi];
                    min_u = min_u.min(p.dot(u_dir));
                    max_u = max_u.max(p.dot(u_dir));
                    min_v = min_v.min(p.dot(v_dir));
                    max_v = max_v.max(p.dot(v_dir));
                    sum_n += p.dot(cap_norm);
                }
                let avg_n = sum_n / cap_idxs.len() as f64;
                let span_u = (max_u - min_u).max(0.01);
                let span_v = (max_v - min_v).max(0.01);
                let uv_o = u_dir * min_u + v_dir * min_v + cap_norm * avg_n;
                let uv_u = u_dir * span_u;
                let uv_v = v_dir * span_v;

                side.faces.push((
                    cap_idxs,
                    cap_norm,
                    best_mat_face.color,
                    best_mat_face.texture.clone(),
                    best_mat_face.uv_data.clone(),
                    best_mat_face.tiling,
                    best_mat_face.reflectivity,
                    uv_o,
                    uv_u,
                    uv_v,
                ));
            }
        }
        finalize_local_poly_raw(side.verts, side.faces)
    };

    (build_side_poly(neg, pn), build_side_poly(pos, -pn))
}

fn finalize_local_poly_raw(
    verts: Vec<DVec3>,
    faces: Vec<(Vec<usize>, DVec3, [f32; 6], Option<String>, UvData, bool, f32, DVec3, DVec3, DVec3)>,
) -> Option<PolyhedronData> {
    if verts.len() < 4 || faces.len() < 4 {
        return None;
    }
    let mut bmin = DVec3::splat(f64::INFINITY);
    let mut bmax = DVec3::splat(f64::NEG_INFINITY);
    for &v in &verts {
        bmin = bmin.min(v);
        bmax = bmax.max(v);
    }
    let span = bmax - bmin;
    if span.x < 0.0008 || span.y < 0.0008 || span.z < 0.0008 {
        return None;
    }

    let mut used = vec![false; verts.len()];
    for (idxs, ..) in &faces {
        for &i in idxs {
            if i < used.len() {
                used[i] = true;
            }
        }
    }
    let mut remap = vec![u16::MAX; verts.len()];
    let mut out_verts: Vec<[f32; 3]> = Vec::with_capacity(verts.len());
    for (i, &u) in used.iter().enumerate() {
        if u {
            remap[i] = out_verts.len() as u16;
            let v = verts[i];
            out_verts.push([v.x as f32, v.y as f32, v.z as f32]);
        }
    }
    if out_verts.len() < 4 {
        return None;
    }

    let mut out_faces: Vec<PolyFace> = Vec::with_capacity(faces.len());
    for (idxs, n, col, tex, uv, til, refl, uvo, uvu, uvv) in faces {
        let mut f_idxs = Vec::with_capacity(idxs.len());
        for i in idxs {
            let r = remap[i];
            if r != u16::MAX {
                f_idxs.push(r);
            }
        }
        if f_idxs.len() < 3 {
            continue;
        }
        out_faces.push(PolyFace {
            indices: f_idxs,
            normal: [n.x as f32, n.y as f32, n.z as f32],
            color: col,
            texture: tex,
            uv_data: uv,
            tiling: til,
            reflectivity: refl,
            uv_origin: [uvo.x as f32, uvo.y as f32, uvo.z as f32],
            uv_u: [uvu.x as f32, uvu.y as f32, uvu.z as f32],
            uv_v: [uvv.x as f32, uvv.y as f32, uvv.z as f32],
        });
    }
    if out_faces.len() < 4 {
        return None;
    }
    Some(PolyhedronData {
        verts: out_verts,
        faces: out_faces,
    })
}

pub fn re_center_poly_entity(base_ent: &Entity, mut local_poly: PolyhedronData) -> Option<Entity> {
    if local_poly.verts.len() < 4 || local_poly.faces.len() < 4 {
        return None;
    }
    let mut l_min = Vec3::splat(f32::INFINITY);
    let mut l_max = Vec3::splat(f32::NEG_INFINITY);
    for &v in &local_poly.verts {
        let pv = Vec3::from_array(v);
        l_min = l_min.min(pv);
        l_max = l_max.max(pv);
    }
    let l_center = (l_min + l_max) * 0.5;
    let l_size = l_max - l_min;
    if l_size.min_element() < 0.001 {
        return None;
    }
    for v in &mut local_poly.verts {
        let nv = Vec3::from_array(*v) - l_center;
        *v = nv.to_array();
    }
    for f in &mut local_poly.faces {
        let no = Vec3::from_array(f.uv_origin) - l_center;
        f.uv_origin = no.to_array();
    }

    let mut frag = Entity::new(Vec3::ZERO, l_size.max(Vec3::splat(0.01)));
    let q = base_ent.rot_quat();
    frag.pos = if base_ent.is_identity_rot() {
        base_ent.pos + l_center
    } else {
        base_ent.pos + q * l_center
    };
    frag.scale = l_size.max(Vec3::splat(0.001));
    frag.rot = base_ent.rot;
    frag.subspace = base_ent.subspace;
    frag.group_id = base_ent.group_id.clone();
    frag.group_history = base_ent.group_history.clone();
    frag.density = base_ent.density;
    frag.is_hole = base_ent.is_hole;
    frag.faces_colors = base_ent.faces_colors;
    frag.faces_textures = base_ent.faces_textures.clone();
    frag.faces_uv_data = base_ent.faces_uv_data.clone();
    frag.faces_tiling = base_ent.faces_tiling;
    frag.faces_reflectivity = base_ent.faces_reflectivity;
    frag.poly = Some(local_poly);
    frag.try_simplify_to_obb();
    Some(frag)
}

#[inline]
fn approx_poly_volume(p: &PolyhedronData) -> f64 {
    let mut vol = 0.0f64;
    for f in &p.faces {
        if f.indices.len() < 3 {
            continue;
        }
        let v0 = DVec3::new(
            p.verts[f.indices[0] as usize][0] as f64,
            p.verts[f.indices[0] as usize][1] as f64,
            p.verts[f.indices[0] as usize][2] as f64,
        );
        for i in 1..(f.indices.len() - 1) {
            let v1 = DVec3::new(
                p.verts[f.indices[i] as usize][0] as f64,
                p.verts[f.indices[i] as usize][1] as f64,
                p.verts[f.indices[i] as usize][2] as f64,
            );
            let v2 = DVec3::new(
                p.verts[f.indices[i + 1] as usize][0] as f64,
                p.verts[f.indices[i + 1] as usize][1] as f64,
                p.verts[f.indices[i + 1] as usize][2] as f64,
            );
            vol += v0.dot(v1.cross(v2)) / 6.0;
        }
    }
    vol.abs()
}

/// Вырезает из `ent` пересечение с выпуклой призмой/объёмом, заданным набором
/// внешних полупространств `prism_planes_world` `(point_on_plane, outward_normal)`
/// (внутренность выреза удовлетворяет `dot(p - point, outward_normal) <= 0`).
/// Возвращает `None`, если вырез не пересекается с `ent`, либо `Some(fragments)`.
pub fn cut_entity_by_convex_prism(
    ent: &Entity,
    prism_planes_world: &[(Vec3, Vec3)],
) -> Option<Vec<Entity>> {
    if prism_planes_world.is_empty() || ent.is_portal {
        return None;
    }

    let q = ent.rot_quat();
    let inv_q = q.inverse();
    let is_id = ent.is_identity_rot();

    let mut inside_piece = Some(ent.to_polyhedron());
    let mut outside_pieces: Vec<PolyhedronData> = Vec::new();

    for &(w_pt, w_out_n) in prism_planes_world {
        let Some(cur) = inside_piece.take() else {
            return None;
        };
        let l_pt = if is_id {
            w_pt - ent.pos
        } else {
            inv_q * (w_pt - ent.pos)
        };
        let l_n = (if is_id { w_out_n } else { inv_q * w_out_n }).normalize_or_zero();
        let (neg_in, pos_out) = clip_polyhedron_by_plane(&cur, l_pt, l_n);
        if let Some(out_p) = pos_out {
            outside_pieces.push(out_p);
        }
        inside_piece = neg_in;
    }

    let cut_core = inside_piece?;
    if approx_poly_volume(&cut_core) < 1e-7 {
        return None;
    }

    let mut fragments = Vec::with_capacity(outside_pieces.len());
    for op in outside_pieces {
        if approx_poly_volume(&op) < 1e-7 {
            continue;
        }
        if let Some(frag) = re_center_poly_entity(ent, op) {
            fragments.push(frag);
        }
    }

    Some(fragments)
}

#[allow(clippy::too_many_arguments)]
pub fn create_polyhedron(
    scene: &mut Scene,
    points: &[Vec3],
    fallback_normal: Vec3,
    thickness: f32,
    color: [f32; 6],
    texture_path: Option<String>,
    is_tiling: bool,
    density: f32,
    reflectivity: f32,
) -> Option<Entity> {
    let (center, scale, poly_data) = build_convex_polyhedron_from_points(
        points,
        thickness,
        fallback_normal,
        color,
        texture_path.clone(),
        is_tiling,
        reflectivity,
    )?;

    if !polyhedron_data_fits_max_sphere(&poly_data) {
        return None;
    }

    let mut ent = Entity::new(Vec3::ZERO, scale.max(Vec3::splat(0.01)));
    ent.pos = center;
    ent.scale = scale;
    ent.rot = [0.0, 0.0, 0.0, 1.0];
    ent.subspace = scene.active_subspace;
    ent.faces_colors = [color; 6];
    ent.faces_tiling = [is_tiling; 6];
    ent.density = density;
    ent.faces_reflectivity = [reflectivity; 6];
    ent.faces_textures = [
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path.clone(),
        texture_path,
    ];
    ent.poly = Some(poly_data);
    ent.try_simplify_to_obb();

    scene.add_entity(ent.clone(), true);
    Some(ent)
}

pub fn create_polyhedron_hole(scene: &mut Scene, world_poly: &[Vec3]) -> Option<Entity> {
    let (center, scale, poly_data) = build_prism_from_2d_polygon(
        world_poly,
        Vec3::Y,
        0.05,
        true,
        [0.0, 0.0, 0.0, 0.5, 0.0, 0.0],
        None,
        false,
        0.0,
    )?;

    let mut hole = Entity::new(Vec3::ZERO, scale.max(Vec3::splat(0.01)));
    hole.pos = Vec3::new(center.x, 0.0, center.z);
    hole.scale = Vec3::new(scale.x, 0.05, scale.z);
    hole.subspace = scene.active_subspace;
    hole.is_hole = true;
    hole.faces_colors = [[0.0, 0.0, 0.0, 0.5, 0.0, 0.0]; 6];
    hole.poly = Some(poly_data);
    hole.try_simplify_to_obb();

    if !hole.fits_in_max_sphere() || !box_fits_in_sphere(hole.scale, MAX_OBJECT_SPHERE_DIAMETER) {
        return None;
    }

    scene.add_entity(hole.clone(), true);
    Some(hole)
}