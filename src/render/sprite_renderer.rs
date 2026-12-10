use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, Vec4};
use std::ffi::c_void;

use super::shader::Shader;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct SpriteVertex {
    pub pos: [f32; 3],   // 12 bytes - loc 0
    pub color: [f32; 4], // 16 bytes - loc 1
    pub uv: [f32; 2],    // 8 bytes  - loc 2
} // Total: 36 bytes

const SPRITE_VERT_SHADER: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;
layout (location = 1) in vec4 aColor;
layout (location = 2) in vec2 aTex;
uniform mat4 view;
uniform mat4 projection;
out vec4 vColor;
out vec2 vTex;
void main() {
    gl_Position = projection * view * vec4(aPos, 1.0);
    vColor = aColor;
    vTex = aTex;
}
"#;

const SPRITE_FRAG_SHADER: &str = r#"#version 330 core
out vec4 FragColor;
in vec4 vColor;
in vec2 vTex;
uniform sampler2D uTex;
uniform int uMode; 
void main() {
    vec4 finalColor = vColor;
    if (uMode == 0) {
        vec4 texColor = texture(uTex, vTex);
        if (texColor.a < 0.05) discard;
        finalColor = texColor * vColor;
    } else if (uMode == 1) {
        vec2 uv = vTex - 0.5;
        float dist = length(uv);
        float ring = smoothstep(0.45, 0.40, dist) * smoothstep(0.30, 0.35, dist);
        float dot = smoothstep(0.15, 0.10, dist);
        float alpha = max(ring, dot);
        if (alpha < 0.01) discard;
        finalColor = vec4(1.0, 1.0, 1.0, alpha) * vColor;
    } else if (uMode == 2) {
        float spacing = 0.5;
        vec2 grid = abs(fract(vTex / spacing + 0.5) - 0.5) / fwidth(vTex / spacing);
        float line = min(grid.x, grid.y);
        float alpha = 1.0 - min(line, 1.0);
        if (alpha < 0.1) discard;
        finalColor = vec4(vColor.rgb, vColor.a * alpha);
    } else if (uMode == 3) {
        vec2 m = texture(uTex, vTex).rg;
        float mainA = m.r * vColor.a;
        float outA = m.g * vColor.a;
        float a = mainA + outA * (1.0 - mainA);
        if (a < 0.01) discard;
        vec3 rgb = (vColor.rgb * mainA + vec3(0.2745) * outA * (1.0 - mainA)) / a;
        finalColor = vec4(rgb, a);
    }
    FragColor = finalColor;
}
"#;

pub struct SpriteRenderer {
    pub vertices: Vec<SpriteVertex>,
    vao: u32,
    vbo: u32,
    max_sprites: usize,
    cursor_vertex: usize,
    buffer_size_bytes: isize,
    shader: Shader,
}

impl SpriteRenderer {
    pub fn new() -> Self {
        let max_sprites = 16_384;
        let buffer_size = (max_sprites * 6 * std::mem::size_of::<SpriteVertex>()) as isize;
        let mut vao = 0;
        let mut vbo = 0;

        unsafe {
            gl::GenVertexArrays(1, &mut vao);
            gl::GenBuffers(1, &mut vbo);

            gl::BindVertexArray(vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, vbo);

            gl::BufferData(gl::ARRAY_BUFFER, buffer_size, std::ptr::null(), gl::STREAM_DRAW);

            let stride = std::mem::size_of::<SpriteVertex>() as i32; // 36

            gl::EnableVertexAttribArray(0);
            gl::VertexAttribPointer(0, 3, gl::FLOAT, gl::FALSE, stride, 0 as *const c_void);

            gl::EnableVertexAttribArray(1);
            gl::VertexAttribPointer(1, 4, gl::FLOAT, gl::FALSE, stride, 12 as *const c_void);

            gl::EnableVertexAttribArray(2);
            gl::VertexAttribPointer(2, 2, gl::FLOAT, gl::FALSE, stride, 28 as *const c_void);

            gl::BindVertexArray(0);
        }

        let shader = Shader::from_source(SPRITE_VERT_SHADER, SPRITE_FRAG_SHADER)
            .expect("Failed to compile SpriteRenderer shader");

        Self {
            vertices: Vec::with_capacity(4096),
            vao,
            vbo,
            max_sprites,
            cursor_vertex: 0,
            buffer_size_bytes: buffer_size,
            shader,
        }
    }

    pub fn add_quad(&mut self, p1: Vec3, p2: Vec3, p3: Vec3, p4: Vec3, color: Vec4) {
        let c = [color.x, color.y, color.z, color.w];
        self.vertices.push(SpriteVertex { pos: p1.to_array(), color: c, uv: [0.0, 0.0] });
        self.vertices.push(SpriteVertex { pos: p2.to_array(), color: c, uv: [1.0, 0.0] });
        self.vertices.push(SpriteVertex { pos: p3.to_array(), color: c, uv: [1.0, 1.0] });

        self.vertices.push(SpriteVertex { pos: p1.to_array(), color: c, uv: [0.0, 0.0] });
        self.vertices.push(SpriteVertex { pos: p3.to_array(), color: c, uv: [1.0, 1.0] });
        self.vertices.push(SpriteVertex { pos: p4.to_array(), color: c, uv: [0.0, 1.0] });
    }

    pub fn add_quad_uv(
        &mut self,
        p1: Vec3,
        p2: Vec3,
        p3: Vec3,
        p4: Vec3,
        uvs: [Vec2; 4],
        color: Vec4,
    ) {
        let c = [color.x, color.y, color.z, color.w];
        self.vertices.push(SpriteVertex { pos: p1.to_array(), color: c, uv: uvs[0].to_array() });
        self.vertices.push(SpriteVertex { pos: p2.to_array(), color: c, uv: uvs[1].to_array() });
        self.vertices.push(SpriteVertex { pos: p3.to_array(), color: c, uv: uvs[2].to_array() });

        self.vertices.push(SpriteVertex { pos: p1.to_array(), color: c, uv: uvs[0].to_array() });
        self.vertices.push(SpriteVertex { pos: p3.to_array(), color: c, uv: uvs[2].to_array() });
        self.vertices.push(SpriteVertex { pos: p4.to_array(), color: c, uv: uvs[3].to_array() });
    }

    pub fn add_billboard(
        &mut self,
        center: Vec3,
        size: f32,
        color: Vec4,
        cam_right: Vec3,
        cam_up: Vec3,
    ) {
        let half = size * 0.5;
        let rx = cam_right * half;
        let ux = cam_up * half;

        let p1 = center - rx - ux;
        let p2 = center + rx - ux;
        let p3 = center + rx + ux;
        let p4 = center - rx + ux;

        self.add_quad(p1, p2, p3, p4, color);
    }

    #[inline]
    pub fn add_ui_quad(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        color: Vec4,
    ) {
        let c = [color.x, color.y, color.z, color.w];
        let p_tl = [x, y, 0.0];
        let p_tr = [x + w, y, 0.0];
        let p_br = [x + w, y + h, 0.0];
        let p_bl = [x, y + h, 0.0];

        self.vertices.push(SpriteVertex { pos: p_tl, color: c, uv: [uv_min[0], uv_min[1]] });
        self.vertices.push(SpriteVertex { pos: p_tr, color: c, uv: [uv_max[0], uv_min[1]] });
        self.vertices.push(SpriteVertex { pos: p_br, color: c, uv: [uv_max[0], uv_max[1]] });

        self.vertices.push(SpriteVertex { pos: p_tl, color: c, uv: [uv_min[0], uv_min[1]] });
        self.vertices.push(SpriteVertex { pos: p_br, color: c, uv: [uv_max[0], uv_max[1]] });
        self.vertices.push(SpriteVertex { pos: p_bl, color: c, uv: [uv_min[0], uv_max[1]] });
    }

    pub fn draw_ui_sprite(
        &mut self,
        tex_id: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        proj_mat: Mat4,
        color: Vec4,
    ) {
        self.vertices.clear();
        self.add_ui_quad(x, y, w, h, [0.0, 0.0], [1.0, 1.0], color);
        self.flush(Mat4::IDENTITY, proj_mat, tex_id, 0);
    }

    pub fn flush(&mut self, view: Mat4, proj: Mat4, texture_id: u32, mode: i32) {
        if self.vertices.is_empty() {
            return;
        }

        self.shader.bind();
        self.shader.set_mat4("view", &view);
        self.shader.set_mat4("projection", &proj);
        self.shader.set_i32("uMode", mode);

        let max_verts = self.max_sprites * 6;
        let count = self.vertices.len().min(max_verts);
        let elem_size = std::mem::size_of::<SpriteVertex>();

        unsafe {
            gl::Disable(gl::CULL_FACE);
            gl::Enable(gl::BLEND);
            gl::BlendFunc(gl::SRC_ALPHA, gl::ONE_MINUS_SRC_ALPHA);

            gl::ActiveTexture(gl::TEXTURE0);
            gl::BindTexture(gl::TEXTURE_2D, texture_id);
            self.shader.set_i32("uTex", 0);

            gl::BindVertexArray(self.vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, self.vbo);

            if self.cursor_vertex + count > max_verts {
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

            gl::DrawArrays(gl::TRIANGLES, start_vertex as i32, count as i32);
            gl::BindVertexArray(0);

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

impl Drop for SpriteRenderer {
    fn drop(&mut self) {
        self.delete();
    }
}