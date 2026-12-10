use glam::{Mat4, Quat, Vec3, Vec4};

use crate::math::{project, quat_is_identity};
use crate::render::{flush_text_batch, BatchRenderer, SpriteRenderer, TextLabel};

pub struct HudRenderer {
    pub label_pool: Vec<TextLabel>,
    pub pool_cursor: usize,
    pub pending_draws: Vec<(usize, f32, f32)>,
}

impl HudRenderer {
    pub fn new(font_size: f32) -> Self {
        let mut pool = Vec::with_capacity(64);
        for _ in 0..64 {
            pool.push(TextLabel::new(font_size, Vec4::ONE));
        }
        Self {
            label_pool: pool,
            pool_cursor: 0,
            pending_draws: Vec::with_capacity(64),
        }
    }

    pub fn begin_frame(&mut self) {
        self.pool_cursor = 0;
        self.pending_draws.clear();
    }

    pub fn flush_labels(
        &self,
        sprite_renderer: &mut SpriteRenderer,
        ui_proj: Mat4,
        fps_avoid_x: f32,
        fps_avoid_y: f32,
    ) {
        if self.pending_draws.is_empty() {
            return;
        }
        sprite_renderer.vertices.clear();
        for &(idx, x, y) in &self.pending_draws {
            if let Some(lbl) = self.label_pool.get(idx) {
                if lbl.tex_id.is_some() {
                    let mut draw_y = y;
                    if x > fps_avoid_x && draw_y < fps_avoid_y {
                        draw_y += 40.0;
                    }
                    lbl.queue_to_sprite_renderer(
                        sprite_renderer,
                        x,
                        draw_y,
                        lbl.width as f32,
                        lbl.height as f32,
                        Vec4::ONE,
                    );
                }
            }
        }
        flush_text_batch(sprite_renderer, ui_proj);
    }

    pub fn draw_world_label(
        &mut self,
        world_pos: Vec3,
        text: &str,
        color: Vec4,
        offset_px: (f32, f32),
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        if self.pool_cursor >= self.label_pool.len() {
            return;
        }
        if let Some((sx, sy, sz)) = project(world_pos, view, proj, viewport) {
            if sz >= 0.0 && sz <= 1.0 {
                let idx = self.pool_cursor;
                let lbl = &mut self.label_pool[idx];
                self.pool_cursor += 1;
                lbl.set_text_and_color(text, color);
                if lbl.tex_id.is_some() {
                    let w = lbl.width as f32;
                    let h = lbl.height as f32;
                    let mut tx = sx + offset_px.0;
                    let mut ty = (viewport.3 - sy) + offset_px.1;
                    if offset_px.0 < 0.0 {
                        tx -= w;
                    }
                    if offset_px.1 < 0.0 {
                        ty -= h;
                    }
                    self.pending_draws.push((idx, tx, ty));
                }
            }
        }
    }

    pub fn draw_crosshair(
        &self,
        solid: &mut BatchRenderer,
        cx: f32,
        cy: f32,
        size: f32,
        color: Vec4,
        proj_mat: Mat4,
    ) {
        let icx = cx.round();
        let icy = cy.round();
        let arm = size.round();
        // Три неперекрывающихся прямоугольника: центр не инвертируется дважды
        solid.add_quad_2d(icx - arm, icy - 1.0, arm * 2.0, 2.0, color);
        solid.add_quad_2d(icx - 1.0, icy - arm, 2.0, arm - 1.0, color);
        solid.add_quad_2d(icx - 1.0, icy + 1.0, 2.0, arm - 1.0, color);
        solid.flush_inverted(Mat4::IDENTITY, proj_mat, 1.0);
    }

    pub fn draw_measurements(
        &mut self,
        line_renderer: &mut BatchRenderer,
        box_min: Vec3,
        box_max: Vec3,
        cursor_point: Vec3,
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        let mut draw_axis = |axis: usize, line_col: Vec4, text_col: Vec4, label: &str| {
            let total_len = (box_max[axis] - box_min[axis]).abs();
            if total_len < 0.001 {
                return;
            }

            let mut p_min = cursor_point;
            p_min[axis] = box_min[axis];
            let mut p_max = cursor_point;
            p_max[axis] = box_max[axis];

            line_renderer.add_line(p_min, p_max, line_col);

            let val_min = box_min[axis];
            let val_max = box_max[axis];
            let val_cursor = cursor_point[axis].clamp(val_min.min(val_max), val_min.max(val_max));
            let mut p_clamped = cursor_point;
            p_clamped[axis] = val_cursor;

            let d1 = (val_cursor - val_min).abs();
            let d2 = total_len - d1;

            let mut final_offset = (0.0f32, -20.0f32);
            if let (Some(s0), Some(s1)) = (
                project(p_min, view, proj, viewport),
                project(p_max, view, proj, viewport),
            ) {
                let dx = (s1.0 - s0.0).abs();
                let dy = (s1.1 - s0.1).abs();
                if dx > dy {
                    final_offset = (0.0, -24.0);
                } else {
                    final_offset = (24.0, 0.0);
                }
            }

            if d1 > 0.01 {
                let mid1 = (p_min + p_clamped) * 0.5;
                let text = if d2 < 0.01 {
                    format!("{}: {:.2}", label, d1)
                } else {
                    format!("{:.2}", d1)
                };
                self.draw_world_label(mid1, &text, text_col, final_offset, view, proj, viewport);
            }

            if d2 > 0.01 {
                let mid2 = (p_clamped + p_max) * 0.5;
                let text = if d1 < 0.01 {
                    format!("{}: {:.2}", label, d2)
                } else {
                    format!("{:.2}", d2)
                };
                self.draw_world_label(mid2, &text, text_col, final_offset, view, proj, viewport);
            }
        };

        draw_axis(0, Vec4::new(1.0, 0.2, 0.2, 1.0), Vec4::new(1.0, 0.75, 0.75, 1.0), "X");
        draw_axis(1, Vec4::new(0.2, 1.0, 0.2, 1.0), Vec4::new(0.75, 1.0, 0.75, 1.0), "Y");
        draw_axis(2, Vec4::new(0.4, 0.4, 1.0, 1.0), Vec4::new(0.75, 0.75, 1.0, 1.0), "Z");
    }

    pub fn draw_obb_measurements(
        &mut self,
        line_renderer: &mut BatchRenderer,
        center: Vec3,
        size: Vec3,
        rot: Quat,
        world_cursor_point: Vec3,
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        if quat_is_identity(rot) {
            let half = size * 0.5;
            self.draw_measurements(
                line_renderer,
                center - half,
                center + half,
                world_cursor_point,
                view,
                proj,
                viewport,
            );
            return;
        }

        let half = size * 0.5;
        let l_min = -half;
        let l_max = half;
        let l_cursor = (rot.inverse() * (world_cursor_point - center)).clamp(l_min, l_max);

        let mut draw_axis = |axis: usize, line_col: Vec4, text_col: Vec4, label: &str| {
            let total_len = size[axis];
            if total_len < 0.001 {
                return;
            }
            let mut lp_min = l_cursor;
            lp_min[axis] = l_min[axis];
            let mut lp_max = l_cursor;
            lp_max[axis] = l_max[axis];

            let wp_min = center + rot * lp_min;
            let wp_max = center + rot * lp_max;
            let wp_cur = center + rot * l_cursor;
            line_renderer.add_line(wp_min, wp_max, line_col);

            let d1 = (l_cursor[axis] - l_min[axis]).abs();
            let d2 = total_len - d1;

            let mut final_offset = (0.0f32, -20.0f32);
            if let (Some(s0), Some(s1)) = (
                project(wp_min, view, proj, viewport),
                project(wp_max, view, proj, viewport),
            ) {
                if (s1.0 - s0.0).abs() > (s1.1 - s0.1).abs() {
                    final_offset = (0.0, -24.0);
                } else {
                    final_offset = (24.0, 0.0);
                }
            }

            if d1 > 0.01 {
                let mid1 = (wp_min + wp_cur) * 0.5;
                let text = if d2 < 0.01 {
                    format!("{}: {:.2}", label, d1)
                } else {
                    format!("{:.2}", d1)
                };
                self.draw_world_label(mid1, &text, text_col, final_offset, view, proj, viewport);
            }
            if d2 > 0.01 {
                let mid2 = (wp_cur + wp_max) * 0.5;
                let text = if d1 < 0.01 {
                    format!("{}: {:.2}", label, d2)
                } else {
                    format!("{:.2}", d2)
                };
                self.draw_world_label(mid2, &text, text_col, final_offset, view, proj, viewport);
            }
        };

        draw_axis(0, Vec4::new(1.0, 0.2, 0.2, 1.0), Vec4::new(1.0, 0.75, 0.75, 1.0), "X");
        draw_axis(1, Vec4::new(0.2, 1.0, 0.2, 1.0), Vec4::new(0.75, 1.0, 0.75, 1.0), "Y");
        draw_axis(2, Vec4::new(0.4, 0.4, 1.0, 1.0), Vec4::new(0.75, 0.75, 1.0, 1.0), "Z");
    }

    pub fn draw_obb_edge_distances(
        &mut self,
        line_renderer: &mut BatchRenderer,
        ent_pos: Vec3,
        ent_scale: Vec3,
        rot: Quat,
        world_curr: Vec3,
        world_norm: Vec3,
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        if quat_is_identity(rot) {
            let half = ent_scale * 0.5;
            self.draw_edge_distances(
                line_renderer,
                ent_pos - half,
                ent_pos + half,
                world_curr,
                world_norm,
                view,
                proj,
                viewport,
            );
            return;
        }
        let inv_q = rot.inverse();
        let l_curr = inv_q * (world_curr - ent_pos);
        let l_norm = (inv_q * world_norm).normalize_or_zero();
        let half = ent_scale * 0.5;
        let l_min = -half;
        let l_max = half;
        let norm_axis = if l_norm.x.abs() > l_norm.y.abs() && l_norm.x.abs() > l_norm.z.abs() {
            0
        } else if l_norm.y.abs() > l_norm.x.abs() && l_norm.y.abs() > l_norm.z.abs() {
            1
        } else {
            2
        };
        let (a1, a2) = match norm_axis {
            0 => (2, 1),
            1 => (0, 2),
            _ => (0, 1),
        };
        let offset_vec = world_norm * 0.01;
        let col = Vec4::new(1.0, 1.0, 0.0, 0.7);
        let to_w = |lp: Vec3| ent_pos + rot * lp + offset_vec;

        let mut p_a1_min = l_curr;
        p_a1_min[a1] = l_min[a1];
        let mut p_a1_max = l_curr;
        p_a1_max[a1] = l_max[a1];
        let mut p_a2_min = l_curr;
        p_a2_min[a2] = l_min[a2];
        let mut p_a2_max = l_curr;
        p_a2_max[a2] = l_max[a2];

        let wc = world_curr + offset_vec;
        line_renderer.add_line(wc, to_w(p_a1_min), col);
        line_renderer.add_line(wc, to_w(p_a1_max), col);
        line_renderer.add_line(wc, to_w(p_a2_min), col);
        line_renderer.add_line(wc, to_w(p_a2_max), col);

        if let Some((sx, sy, sz)) = project(world_curr, view, proj, viewport) {
            if sz >= 0.0 && sz <= 1.0 {
                let d1_min = (l_curr[a1] - l_min[a1]).abs();
                let d1_max = (l_curr[a1] - l_max[a1]).abs();
                let d2_min = (l_curr[a2] - l_min[a2]).abs();
                let d2_max = (l_curr[a2] - l_max[a2]).abs();

                let layout = [
                    (d1_min, -40.0f32, 0.0f32),
                    (d1_max, 40.0f32, 0.0f32),
                    (d2_min, 0.0f32, 20.0f32),
                    (d2_max, 0.0f32, -20.0f32),
                ];
                let scr_y = viewport.3 - sy;
                for (val, ox, oy) in layout {
                    if self.pool_cursor >= self.label_pool.len() {
                        break;
                    }
                    let idx = self.pool_cursor;
                    let lbl = &mut self.label_pool[idx];
                    self.pool_cursor += 1;
                    lbl.set_text(&format!("{:.2}", val));
                    lbl.set_color(Vec4::new(1.0, 1.0, 0.0, 1.0));
                    if lbl.tex_id.is_some() {
                        let w = lbl.width as f32;
                        let h = lbl.height as f32;
                        self.pending_draws.push((idx, sx + ox - w * 0.5, scr_y + oy - h * 0.5));
                    }
                }
            }
        }
    }

    pub fn draw_edge_distances(
        &mut self,
        line_renderer: &mut BatchRenderer,
        min_pos: Vec3,
        max_pos: Vec3,
        curr: Vec3,
        norm: Vec3,
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        let norm_axis = if norm.x.abs() > norm.y.abs() && norm.x.abs() > norm.z.abs() {
            0
        } else if norm.y.abs() > norm.x.abs() && norm.y.abs() > norm.z.abs() {
            1
        } else {
            2
        };
        let (a1, a2) = match norm_axis {
            0 => (2, 1),
            1 => (0, 2),
            _ => (0, 1),
        };

        let offset_vec = norm * 0.01;
        let col = Vec4::new(1.0, 1.0, 0.0, 0.7);

        let mut p_a1_min = curr;
        p_a1_min[a1] = min_pos[a1];
        let mut p_a1_max = curr;
        p_a1_max[a1] = max_pos[a1];
        let mut p_a2_min = curr;
        p_a2_min[a2] = min_pos[a2];
        let mut p_a2_max = curr;
        p_a2_max[a2] = max_pos[a2];

        line_renderer.add_line(curr + offset_vec, p_a1_min + offset_vec, col);
        line_renderer.add_line(curr + offset_vec, p_a1_max + offset_vec, col);
        line_renderer.add_line(curr + offset_vec, p_a2_min + offset_vec, col);
        line_renderer.add_line(curr + offset_vec, p_a2_max + offset_vec, col);

        if let Some((sx, sy, sz)) = project(curr, view, proj, viewport) {
            if sz >= 0.0 && sz <= 1.0 {
                let d1_min = (curr[a1] - min_pos[a1]).abs();
                let d1_max = (curr[a1] - max_pos[a1]).abs();
                let d2_min = (curr[a2] - min_pos[a2]).abs();
                let d2_max = (curr[a2] - max_pos[a2]).abs();

                let layout = [
                    (d1_min, -40.0f32, 0.0f32),
                    (d1_max, 40.0f32, 0.0f32),
                    (d2_min, 0.0f32, 20.0f32),
                    (d2_max, 0.0f32, -20.0f32),
                ];

                let scr_y = viewport.3 - sy;
                for (val, ox, oy) in layout {
                    if self.pool_cursor >= self.label_pool.len() {
                        break;
                    }
                    let idx = self.pool_cursor;
                    let lbl = &mut self.label_pool[idx];
                    self.pool_cursor += 1;
                    lbl.set_text(&format!("{:.2}", val));
                    lbl.set_color(Vec4::new(1.0, 1.0, 0.0, 1.0));
                    if lbl.tex_id.is_some() {
                        let w = lbl.width as f32;
                        let h = lbl.height as f32;
                        let lx = sx + ox - w * 0.5;
                        let ly = scr_y + oy - h * 0.5;
                        self.pending_draws.push((idx, lx, ly));
                    }
                }
            }
        }
    }

    /// Возвращает `(min_arm_len, tick_step, center_box_r, color)` для перекрестия на земле
    /// в зависимости от активного шага привязки (`0.01` см, `0.10` дм, `1.00` м).
    pub fn ground_crosshair_style(snap: f32) -> (f32, f32, f32, Vec4) {
        if snap <= 0.02 {
            // Ctrl — сантиметровая точность
            (0.85, 0.05, 0.02, Vec4::new(0.25, 0.95, 1.0, 0.94))
        } else if snap >= 0.95 {
            // Shift — метровая точность
            (2.20, 1.0, 0.16, Vec4::new(1.0, 0.72, 0.15, 0.95))
        } else {
            // По умолчанию — дециметровая точность
            (1.25, 0.10, 0.05, Vec4::new(1.0, 1.0, 0.12, 0.92))
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_ground_crosshair(
        &mut self,
        line_renderer: &mut BatchRenderer,
        point: Vec3,
        snap: f32,
        rot: Quat,
        cam_pos: Vec3,
        show_label: bool,
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        let (u_ax, v_ax) = if quat_is_identity(rot) {
            (Vec3::X, Vec3::Z)
        } else {
            let rx = rot * Vec3::X;
            let rx_flat = Vec3::new(rx.x, 0.0, rx.z);
            let u = if rx_flat.length_squared() > 1e-4 {
                rx_flat.normalize()
            } else {
                Vec3::X
            };
            let v = Vec3::Y.cross(u).normalize_or_zero();
            (u, v)
        };

        let (min_arm, tick_step, box_r, main_col) = Self::ground_crosshair_style(snap);
        let cam_d = (point - cam_pos).length().clamp(0.5, 40.0);
        let arm_len = if snap <= 0.02 {
            (cam_d * 0.14).clamp(min_arm, 1.8)
        } else if snap >= 0.95 {
            (cam_d * 0.24).clamp(min_arm, 4.5)
        } else {
            (cam_d * 0.18).clamp(min_arm, 2.8)
        };

        let y_off = if cam_pos.y >= point.y { 0.02 } else { -0.02 };
        let center = Vec3::new(point.x, point.y + y_off, point.z);

        // Четыре длинных луча перекрестия от центрального маркера
        for dir in [u_ax, -u_ax, v_ax, -v_ax] {
            line_renderer.add_line(center + dir * box_r, center + dir * arm_len, main_col);
        }

        // Чёткая рамка шага в центре и тонкий белый прицельный крестик ровно в точке привязки
        let c0 = center - u_ax * box_r - v_ax * box_r;
        let c1 = center + u_ax * box_r - v_ax * box_r;
        let c2 = center + u_ax * box_r + v_ax * box_r;
        let c3 = center - u_ax * box_r + v_ax * box_r;
        line_renderer.add_line(c0, c1, main_col);
        line_renderer.add_line(c1, c2, main_col);
        line_renderer.add_line(c2, c3, main_col);
        line_renderer.add_line(c3, c0, main_col);

        let inner_r = (box_r * 0.72).max(0.012);
        let center_col = Vec4::new(1.0, 1.0, 1.0, 0.95);
        line_renderer.add_line(center - u_ax * inner_r, center + u_ax * inner_r, center_col);
        line_renderer.add_line(center - v_ax * inner_r, center + v_ax * inner_r, center_col);

        // Деления-линейки на лучах, отражающие текущий масштаб шага (см / дм / м)
        let tick_col = Vec4::new(main_col.x, main_col.y, main_col.z, 0.72);
        let major_col = Vec4::new(1.0, 1.0, 1.0, 0.85);
        let max_ticks = (arm_len / tick_step).floor().min(20.0) as i32;
        for step_i in 1..=max_ticks {
            let d = step_i as f32 * tick_step;
            if d <= box_r + 0.005 || d > arm_len - 0.01 {
                continue;
            }
            let is_major = if snap <= 0.02 {
                step_i % 2 == 0 // каждые 10 см
            } else if snap >= 0.95 {
                true // каждый 1 м
            } else {
                step_i % 5 == 0 // каждые 50 см и 1 м
            };
            let half_t = if snap >= 0.95 {
                0.14
            } else if snap <= 0.02 {
                if is_major { 0.055 } else { 0.03 }
            } else if is_major {
                0.085
            } else {
                0.04
            };
            let t_col = if is_major { major_col } else { tick_col };
            for &(dir, perp) in &[
                (u_ax, v_ax),
                (-u_ax, v_ax),
                (v_ax, u_ax),
                (-v_ax, u_ax),
            ] {
                let p = center + dir * d;
                line_renderer.add_line(p - perp * half_t, p + perp * half_t, t_col);
            }
        }

        // Дополнительные 1-сантиметровые риски у центра в режиме Ctrl
        if snap <= 0.02 {
            for cm in 1..=4 {
                let d = cm as f32 * 0.01;
                if d <= box_r + 0.002 {
                    continue;
                }
                for &(dir, perp) in &[
                    (u_ax, v_ax),
                    (-u_ax, v_ax),
                    (v_ax, u_ax),
                    (-v_ax, u_ax),
                ] {
                    let p = center + dir * d;
                    line_renderer.add_line(p - perp * 0.016, p + perp * 0.016, tick_col);
                }
            }
        }

        if show_label {
            let lbl_col = Vec4::new(main_col.x, main_col.y, main_col.z, 1.0);
            let txt = format!("({:.2}, {:.2}) [{:.2}m]", point.x, point.z, snap);
            self.draw_world_label(
                center,
                &txt,
                lbl_col,
                (18.0, -22.0),
                view,
                proj,
                viewport,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_triangle_cut_measurements(
        &mut self,
        line_renderer: &mut BatchRenderer,
        p0: Vec3,
        p1: Vec3,
        p2_opt: Option<Vec3>,
        plane_norm: Vec3,
        angles_deg: Option<(i32, i32, i32)>,
        edge_angle_deg: f32,
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        let bias = plane_norm.normalize_or_zero() * 0.008;
        let line_col = Vec4::new(1.0, 0.25, 0.15, 1.0);
        let len_col = Vec4::new(1.0, 0.92, 0.45, 1.0);
        let ang_col = Vec4::new(0.45, 0.95, 1.0, 1.0);

        if let Some(p2) = p2_opt {
            let centroid = (p0 + p1 + p2) / 3.0;
            let edges = [(p0, p1), (p1, p2), (p2, p0)];
            for &(a, b) in &edges {
                line_renderer.add_line(a + bias, b + bias, line_col);
                let len = (b - a).length();
                let mid = (a + b) * 0.5;
                let out_dir = (mid - centroid).normalize_or_zero();
                self.draw_world_label(
                    mid + bias + out_dir * 0.08,
                    &format!("{:.2}m", len),
                    len_col,
                    (0.0, -10.0),
                    view,
                    proj,
                    viewport,
                );
            }

            if let Some((a0, a1, a2)) = angles_deg {
                let verts = [(p0, p1, p2, a0), (p1, p2, p0, a1), (p2, p0, p1, a2)];
                for &(v, prev_v, next_v, deg) in &verts {
                    let d1 = (prev_v - v).normalize_or_zero();
                    let d2 = (next_v - v).normalize_or_zero();
                    let min_leg = (prev_v - v).length().min((next_v - v).length());
                    let r = (min_leg * 0.22).clamp(0.04, 0.22);
                    let steps = 8usize;
                    let mut prev_arc = v + d1 * r + bias;
                    for s in 1..=steps {
                        let t = s as f32 / steps as f32;
                        let dir = (d1 * (1.0 - t) + d2 * t).normalize_or_zero();
                        let cur_arc = v + dir * r + bias;
                        line_renderer.add_line(prev_arc, cur_arc, ang_col);
                        prev_arc = cur_arc;
                    }
                    let bisect = (d1 + d2).normalize_or_zero();
                    let lbl_pos = v + bisect * (r * 1.45) + bias;
                    self.draw_world_label(
                        lbl_pos,
                        &format!("{}°", deg),
                        ang_col,
                        (0.0, -8.0),
                        view,
                        proj,
                        viewport,
                    );
                }
            }
        } else {
            line_renderer.add_line(p0 + bias, p1 + bias, line_col);
            let len = (p1 - p0).length();
            let mid = (p0 + p1) * 0.5 + bias;
            self.draw_world_label(
                mid,
                &format!("{:.2}m ({:.0}°)", len, edge_angle_deg),
                len_col,
                (0.0, -18.0),
                view,
                proj,
                viewport,
            );
        }
    }

    pub fn draw_tool_angle_gizmo(
        &mut self,
        line_renderer: &mut BatchRenderer,
        origin: Vec3,
        rot: Quat,
        angle_deg: f32,
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        let r = 0.36f32;
        let x_ax = (rot * Vec3::X).normalize_or_zero();
        let y_ax = (rot * Vec3::Y).normalize_or_zero();
        let z_ax = (rot * Vec3::Z).normalize_or_zero();

        line_renderer.add_circle(origin, x_ax, z_ax, r, 32, Vec4::new(0.35, 0.90, 1.0, 0.85));
        line_renderer.add_line(origin, origin + x_ax * (r * 1.15), Vec4::new(1.0, 0.25, 0.25, 0.95));
        line_renderer.add_line(origin, origin + y_ax * (r * 0.95), Vec4::new(0.25, 1.0, 0.25, 0.95));
        line_renderer.add_line(origin, origin + z_ax * (r * 1.15), Vec4::new(0.35, 0.65, 1.0, 0.95));
        line_renderer.add_line(origin, origin + Vec3::X * (r * 0.75), Vec4::new(1.0, 1.0, 1.0, 0.35));

        let [ex, ey, ez] = crate::math::quat_to_euler_deg(rot);
        let txt = if ex.abs() > 0.5 || ez.abs() > 0.5 {
            format!("{:.0}° / {:.0}° / {:.0}°", ex, ey, ez)
        } else {
            format!("{:.0}°", angle_deg)
        };
        self.draw_world_label(
            origin + Vec3::Y * 0.22,
            &txt,
            Vec4::new(0.45, 0.95, 1.0, 1.0),
            (0.0, -14.0),
            view,
            proj,
            viewport,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_uv_rotate_gizmo(
        &mut self,
        line_renderer: &mut BatchRenderer,
        origin: Vec3,
        u_dir: Vec3,
        v_dir: Vec3,
        radius: f32,
        total_deg: f32,
        flip_h: bool,
        flip_v: bool,
        view: Mat4,
        proj: Mat4,
        viewport: (f32, f32, f32, f32),
    ) {
        let sx = if flip_h { -1.0f32 } else { 1.0f32 };
        let sy = if flip_v { -1.0f32 } else { 1.0f32 };
        let norm_deg = total_deg.rem_euclid(360.0);
        let rad = norm_deg.to_radians();

        let ref_up = (v_dir * sy).normalize_or_zero();
        let tex_up = (u_dir * (sx * rad.sin()) + v_dir * (sy * rad.cos())).normalize_or_zero();
        let tex_right = (u_dir * (sx * rad.cos()) - v_dir * (sy * rad.sin())).normalize_or_zero();

        line_renderer.add_circle(
            origin,
            u_dir,
            v_dir,
            radius,
            48,
            Vec4::new(0.25, 0.88, 1.0, 0.85),
        );
        line_renderer.add_line(
            origin,
            origin + ref_up * (radius * 1.12),
            Vec4::new(1.0, 1.0, 1.0, 0.50),
        );

        let tip = origin + tex_up * (radius * 1.18);
        let arrow_col = Vec4::new(1.0, 0.92, 0.22, 1.0);
        line_renderer.add_line(origin, tip, arrow_col);
        line_renderer.add_line(
            tip,
            tip - tex_up * (radius * 0.18) + tex_right * (radius * 0.11),
            arrow_col,
        );
        line_renderer.add_line(
            tip,
            tip - tex_up * (radius * 0.18) - tex_right * (radius * 0.11),
            arrow_col,
        );
        line_renderer.add_line(
            origin - tex_right * (radius * 0.42),
            origin + tex_right * (radius * 0.42),
            Vec4::new(0.25, 0.88, 1.0, 0.72),
        );

        let arc_r = radius * 0.56;
        if norm_deg > 0.4 && norm_deg < 359.6 {
            let steps = ((norm_deg / 8.0).ceil() as usize).clamp(4, 48);
            let mut prev_pt = origin + ref_up * arc_r;
            for s in 1..=steps {
                let a = (norm_deg * (s as f32 / steps as f32)).to_radians();
                let dir = (u_dir * (sx * a.sin()) + v_dir * (sy * a.cos())).normalize_or_zero();
                let cur_pt = origin + dir * arc_r;
                line_renderer.add_line(prev_pt, cur_pt, Vec4::new(1.0, 0.85, 0.25, 0.92));
                prev_pt = cur_pt;
            }
        }

        let mid_rad = if norm_deg > 0.4 && norm_deg < 359.6 {
            (norm_deg * 0.5).to_radians()
        } else {
            0.0
        };
        let label_dir =
            (u_dir * (sx * mid_rad.sin()) + v_dir * (sy * mid_rad.cos())).normalize_or_zero();
        let label_pos = origin + label_dir * (radius * 0.78);
        let angle_txt = if (norm_deg - norm_deg.round()).abs() < 0.05 {
            format!("{:.0}°", norm_deg.round().rem_euclid(360.0))
        } else {
            format!("{:.1}°", norm_deg)
        };
        self.draw_world_label(
            label_pos,
            &angle_txt,
            Vec4::new(1.0, 0.95, 0.35, 1.0),
            (0.0, -10.0),
            view,
            proj,
            viewport,
        );
    }
}