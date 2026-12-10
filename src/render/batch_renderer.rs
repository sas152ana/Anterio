use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3, Vec4};
use std::ffi::c_void;

use super::shader::Shader;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct BatchVertex {
    pub pos: [f32; 3],   // 12 bytes
    pub color: [f32; 4], // 16 bytes
} // Total: 28 bytes

const BATCH_VERT_SHADER: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;
layout (location = 1) in vec4 aColor;
uniform mat4 model;
uniform mat4 view;
uniform mat4 projection;
out vec4 vColor;
void main() {
    gl_Position = projection * view * model * vec4(aPos, 1.0);
    vColor = aColor;
}
"#;

const BATCH_FRAG_SHADER: &str = r#"#version 330 core
out vec4 FragColor;
in vec4 vColor;
void main() {
    FragColor = vColor;
}
"#;

pub struct BatchRenderer {
    pub vertices: Vec<BatchVertex>,
    pub mode: u32, // gl::LINES or gl::TRIANGLES
    vao: u32,
    vbo: u32,
    max_vertices: usize,
    cursor_vertex: usize,
    buffer_size_bytes: isize,
    shader: Shader,
}

impl BatchRenderer {
    pub fn new(mode: u32) -> Self {
        let max_vertices = 100_000;
        let buffer_size = (max_vertices * std::mem::size_of::<BatchVertex>()) as isize;
        let mut vao = 0;
        let mut vbo = 0;

        unsafe {
            gl::GenVertexArrays(1, &mut vao);
            gl::GenBuffers(1, &mut vbo);

            gl::BindVertexArray(vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, vbo);

            gl::BufferData(gl::ARRAY_BUFFER, buffer_size, std::ptr::null(), gl::STREAM_DRAW);

            let stride = std::mem::size_of::<BatchVertex>() as i32; // 28

            gl::EnableVertexAttribArray(0);
            gl::VertexAttribPointer(0, 3, gl::FLOAT, gl::FALSE, stride, 0 as *const c_void);

            gl::EnableVertexAttribArray(1);
            gl::VertexAttribPointer(1, 4, gl::FLOAT, gl::FALSE, stride, 12 as *const c_void);

            gl::BindVertexArray(0);
        }

        let shader = Shader::from_source(BATCH_VERT_SHADER, BATCH_FRAG_SHADER)
            .expect("Failed to compile BatchRenderer shader");

        Self {
            vertices: Vec::with_capacity(4096),
            mode,
            vao,
            vbo,
            max_vertices,
            cursor_vertex: 0,
            buffer_size_bytes: buffer_size,
            shader,
        }
    }

    #[inline]
    pub fn add_line(&mut self, p1: Vec3, p2: Vec3, color: Vec4) {
        if self.mode != gl::LINES {
            return;
        }
        let c = [color.x, color.y, color.z, color.w];
        self.vertices.push(BatchVertex {
            pos: [p1.x, p1.y, p1.z],
            color: c,
        });
        self.vertices.push(BatchVertex {
            pos: [p2.x, p2.y, p2.z],
            color: c,
        });
    }

    pub fn add_thick_line_3d(&mut self, p1: Vec3, p2: Vec3, radius: f32, color: Vec4) {
        if self.mode != gl::TRIANGLES || radius <= 0.0 {
            return;
        }
        let dir = p2 - p1;
        let len = dir.length();
        if len < 1e-5 {
            return;
        }
        let fwd = dir / len;
        let ref_up = if fwd.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let u = ref_up.cross(fwd).normalize_or_zero();
        let v = fwd.cross(u).normalize_or_zero();
        let c = [color.x, color.y, color.z, color.w];

        let ext = (radius * 0.25).min(0.05);
        let a = p1 - fwd * ext;
        let b = p2 + fwd * ext;

        const SIDES: usize = 6;
        let mut ring_a = [Vec3::ZERO; SIDES];
        let mut ring_b = [Vec3::ZERO; SIDES];
        for i in 0..SIDES {
            let ang = (i as f32 / SIDES as f32) * std::f32::consts::TAU;
            let off = (u * ang.cos() + v * ang.sin()) * radius;
            ring_a[i] = a + off;
            ring_b[i] = b + off;
        }

        let mut push_tri = |v0: Vec3, v1: Vec3, v2: Vec3| {
            self.vertices.push(BatchVertex { pos: v0.to_array(), color: c });
            self.vertices.push(BatchVertex { pos: v1.to_array(), color: c });
            self.vertices.push(BatchVertex { pos: v2.to_array(), color: c });
        };

        for i in 0..SIDES {
            let ni = (i + 1) % SIDES;
            push_tri(ring_a[i], ring_a[ni], ring_b[ni]);
            push_tri(ring_a[i], ring_b[ni], ring_b[i]);
            push_tri(a, ring_a[ni], ring_a[i]);
            push_tri(b, ring_b[i], ring_b[ni]);
        }
    }

    pub fn add_box(&mut self, min: Vec3, max: Vec3, color: Vec4) {
        if self.mode != gl::LINES {
            return;
        }
        let p0 = Vec3::new(min.x, min.y, min.z);
        let p1 = Vec3::new(max.x, min.y, min.z);
        let p2 = Vec3::new(max.x, min.y, max.z);
        let p3 = Vec3::new(min.x, min.y, max.z);
        let p4 = Vec3::new(min.x, max.y, min.z);
        let p5 = Vec3::new(max.x, max.y, min.z);
        let p6 = Vec3::new(max.x, max.y, max.z);
        let p7 = Vec3::new(min.x, max.y, max.z);

        let lines = [
            (p0, p1), (p1, p2), (p2, p3), (p3, p0),
            (p4, p5), (p5, p6), (p6, p7), (p7, p4),
            (p0, p4), (p1, p5), (p2, p6), (p3, p7),
        ];

        for (s, e) in lines {
            self.add_line(s, e, color);
        }
    }

    pub fn add_box_with_diagonals(&mut self, min: Vec3, max: Vec3, color: Vec4) {
        if self.mode != gl::LINES {
            return;
        }
        let p0 = Vec3::new(min.x, min.y, min.z);
        let p1 = Vec3::new(max.x, min.y, min.z);
        let p2 = Vec3::new(max.x, max.y, min.z);
        let p3 = Vec3::new(min.x, max.y, min.z);
        let p4 = Vec3::new(min.x, min.y, max.z);
        let p5 = Vec3::new(max.x, min.y, max.z);
        let p6 = Vec3::new(max.x, max.y, max.z);
        let p7 = Vec3::new(min.x, max.y, max.z);

        let pairs = [
            (p0, p1), (p1, p2), (p2, p3), (p3, p0),
            (p4, p5), (p5, p6), (p6, p7), (p7, p4),
            (p0, p4), (p1, p5), (p2, p6), (p3, p7),
            (p0, p2), (p1, p3),
            (p4, p6), (p5, p7),
            (p0, p5), (p1, p4),
            (p3, p6), (p2, p7),
            (p0, p7), (p3, p4),
            (p1, p6), (p2, p5),
        ];

        for (s, e) in pairs {
            self.add_line(s, e, color);
        }
    }

    pub fn add_obb(&mut self, center: Vec3, size: Vec3, rot: Quat, color: Vec4) {
        if self.mode != gl::LINES {
            return;
        }
        let h = size * 0.5;
        let tp = |lp: Vec3| center + rot * lp;
        let p0 = tp(Vec3::new(-h.x, -h.y, -h.z));
        let p1 = tp(Vec3::new(h.x, -h.y, -h.z));
        let p2 = tp(Vec3::new(h.x, -h.y, h.z));
        let p3 = tp(Vec3::new(-h.x, -h.y, h.z));
        let p4 = tp(Vec3::new(-h.x, h.y, -h.z));
        let p5 = tp(Vec3::new(h.x, h.y, -h.z));
        let p6 = tp(Vec3::new(h.x, h.y, h.z));
        let p7 = tp(Vec3::new(-h.x, h.y, h.z));

        for (s, e) in [
            (p0, p1), (p1, p2), (p2, p3), (p3, p0),
            (p4, p5), (p5, p6), (p6, p7), (p7, p4),
            (p0, p4), (p1, p5), (p2, p6), (p3, p7),
        ] {
            self.add_line(s, e, color);
        }
    }

    pub fn add_obb_with_diagonals(&mut self, center: Vec3, size: Vec3, rot: Quat, color: Vec4) {
        if self.mode != gl::LINES {
            return;
        }
        let h = size * 0.5;
        let tp = |lp: Vec3| center + rot * lp;
        let p0 = tp(Vec3::new(-h.x, -h.y, -h.z));
        let p1 = tp(Vec3::new(h.x, -h.y, -h.z));
        let p2 = tp(Vec3::new(h.x, h.y, -h.z));
        let p3 = tp(Vec3::new(-h.x, h.y, -h.z));
        let p4 = tp(Vec3::new(-h.x, -h.y, h.z));
        let p5 = tp(Vec3::new(h.x, -h.y, h.z));
        let p6 = tp(Vec3::new(h.x, h.y, h.z));
        let p7 = tp(Vec3::new(-h.x, h.y, h.z));

        for (s, e) in [
            (p0, p1), (p1, p2), (p2, p3), (p3, p0),
            (p4, p5), (p5, p6), (p6, p7), (p7, p4),
            (p0, p4), (p1, p5), (p2, p6), (p3, p7),
            (p0, p2), (p1, p3),
            (p4, p6), (p5, p7),
            (p0, p5), (p1, p4),
            (p3, p6), (p2, p7),
            (p0, p7), (p3, p4),
            (p1, p6), (p2, p5),
        ] {
            self.add_line(s, e, color);
        }
    }

    pub fn add_obb_solid(&mut self, center: Vec3, size: Vec3, rot: Quat, color: Vec4) {
        if self.mode != gl::TRIANGLES {
            return;
        }
        let h = size * 0.5;
        let c = [color.x, color.y, color.z, color.w];
        let tp = |lp: Vec3| center + rot * lp;

        let p0 = tp(Vec3::new(-h.x, -h.y, h.z));
        let p1 = tp(Vec3::new(h.x, -h.y, h.z));
        let p2 = tp(Vec3::new(h.x, h.y, h.z));
        let p3 = tp(Vec3::new(-h.x, h.y, h.z));
        let p4 = tp(Vec3::new(h.x, -h.y, -h.z));
        let p5 = tp(Vec3::new(-h.x, -h.y, -h.z));
        let p6 = tp(Vec3::new(-h.x, h.y, -h.z));
        let p7 = tp(Vec3::new(h.x, h.y, -h.z));

        let mut add_quad = |v1: Vec3, v2: Vec3, v3: Vec3, v4: Vec3| {
            self.vertices.push(BatchVertex { pos: v1.to_array(), color: c });
            self.vertices.push(BatchVertex { pos: v2.to_array(), color: c });
            self.vertices.push(BatchVertex { pos: v3.to_array(), color: c });
            self.vertices.push(BatchVertex { pos: v1.to_array(), color: c });
            self.vertices.push(BatchVertex { pos: v3.to_array(), color: c });
            self.vertices.push(BatchVertex { pos: v4.to_array(), color: c });
        };

        add_quad(p0, p1, p2, p3);
        add_quad(p4, p5, p6, p7);
        add_quad(p5, p0, p3, p6);
        add_quad(p1, p4, p7, p2);
        add_quad(p3, p2, p7, p6);
        add_quad(p5, p4, p1, p0);
    }

    pub fn add_circle(
        &mut self,
        center: Vec3,
        u_axis: Vec3,
        v_axis: Vec3,
        radius: f32,
        segments: usize,
        color: Vec4,
    ) {
        if self.mode != gl::LINES || segments < 6 {
            return;
        }
        let step = std::f32::consts::TAU / segments as f32;
        for i in 0..segments {
            let a0 = i as f32 * step;
            let a1 = (i + 1) as f32 * step;
            let p0 = center + (u_axis * a0.cos() + v_axis * a0.sin()) * radius;
            let p1 = center + (u_axis * a1.cos() + v_axis * a1.sin()) * radius;
            self.add_line(p0, p1, color);
        }
    }

    pub fn add_quad_2d(&mut self, x: f32, y: f32, w: f32, h: f32, color: Vec4) {
        if self.mode != gl::TRIANGLES {
            return;
        }
        let c = [color.x, color.y, color.z, color.w];
        let p1 = [x, y + h, 0.0];
        let p2 = [x + w, y + h, 0.0];
        let p3 = [x + w, y, 0.0];
        let p4 = [x, y, 0.0];

        self.vertices.push(BatchVertex { pos: p1, color: c });
        self.vertices.push(BatchVertex { pos: p2, color: c });
        self.vertices.push(BatchVertex { pos: p3, color: c });

        self.vertices.push(BatchVertex { pos: p1, color: c });
        self.vertices.push(BatchVertex { pos: p3, color: c });
        self.vertices.push(BatchVertex { pos: p4, color: c });
    }

    unsafe fn upload_and_draw(&mut self, count: usize, line_width: f32) {
        unsafe {
            let elem_size = std::mem::size_of::<BatchVertex>();
            if self.cursor_vertex + count > self.max_vertices {
                gl::BufferData(
                    gl::ARRAY_BUFFER,
                    self.buffer_size_bytes,
                    std::ptr::null(),
                    gl::STREAM_DRAW,
                );
                self.cursor_vertex = 0;
            }

            let start_vertex = self.cursor_vertex;
            let byte_offset = (start_vertex * elem_size) as isize;
            let byte_size = (count * elem_size) as isize;

            let ptr = gl::MapBufferRange(
                gl::ARRAY_BUFFER,
                byte_offset,
                byte_size,
                gl::MAP_WRITE_BIT | gl::MAP_UNSYNCHRONIZED_BIT,
            );
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(
                    self.vertices.as_ptr() as *const u8,
                    ptr as *mut u8,
                    byte_size as usize,
                );
                gl::UnmapBuffer(gl::ARRAY_BUFFER);
            } else {
                gl::BufferSubData(
                    gl::ARRAY_BUFFER,
                    byte_offset,
                    byte_size,
                    self.vertices.as_ptr() as *const c_void,
                );
            }

            self.cursor_vertex += count;

            if self.mode == gl::LINES {
                gl::LineWidth(line_width);
            }

            gl::DrawArrays(self.mode, start_vertex as i32, count as i32);
        }
    }

    pub fn flush(&mut self, view_mat: Mat4, proj_mat: Mat4, line_width: f32) {
        if self.vertices.is_empty() {
            return;
        }

        self.shader.bind();
        self.shader.set_mat4("model", &Mat4::IDENTITY);
        self.shader.set_mat4("view", &view_mat);
        self.shader.set_mat4("projection", &proj_mat);

        let count = self.vertices.len().min(self.max_vertices);
        unsafe {
            gl::Disable(gl::CULL_FACE);
            gl::Enable(gl::BLEND);
            gl::BlendFunc(gl::SRC_ALPHA, gl::ONE_MINUS_SRC_ALPHA);
            gl::BindVertexArray(self.vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, self.vbo);

            self.upload_and_draw(count, line_width);

            gl::BindVertexArray(0);
            gl::Enable(gl::CULL_FACE);
        }

        self.vertices.clear();
    }

    pub fn flush_inverted(&mut self, view_mat: Mat4, proj_mat: Mat4, line_width: f32) {
        if self.vertices.is_empty() {
            return;
        }

        self.shader.bind();
        self.shader.set_mat4("model", &Mat4::IDENTITY);
        self.shader.set_mat4("view", &view_mat);
        self.shader.set_mat4("projection", &proj_mat);

        let count = self.vertices.len().min(self.max_vertices);
        unsafe {
            gl::Disable(gl::CULL_FACE);
            gl::Enable(gl::BLEND);
            gl::BlendFuncSeparate(gl::ONE_MINUS_DST_COLOR, gl::ZERO, gl::ONE, gl::ZERO);
            gl::BindVertexArray(self.vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, self.vbo);

            self.upload_and_draw(count, line_width);

            gl::BindVertexArray(0);
            gl::BlendFunc(gl::SRC_ALPHA, gl::ONE_MINUS_SRC_ALPHA);
            gl::Enable(gl::CULL_FACE);
        }

        self.vertices.clear();
    }

    pub fn delete(&mut self) {
        unsafe {
            if self.vbo != 0 {
                gl::DeleteBuffers(1, &self.vbo);
                self.vbo = 0;
            }
            if self.vao != 0 {
                gl::DeleteVertexArrays(1, &self.vao);
                self.vao = 0;
            }
        }
        self.shader.delete();
    }
}

impl Drop for BatchRenderer {
    fn drop(&mut self) {
        self.delete();
    }
}