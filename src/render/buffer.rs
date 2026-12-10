use bytemuck::{Pod, Zeroable};
use std::ffi::c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],      // 12 bytes - location 0
    pub color: [f32; 4],    // 16 bytes - location 1
    pub normal: [f32; 3],   // 12 bytes - location 2
    pub uv: [f32; 2],       // 8 bytes  - location 3
    pub emission: f32,      // 4 bytes  - location 4
    pub gloss: f32,         // 4 bytes  - location 5
    pub reflect: f32,       // 4 bytes  - location 6
} // Total: 60 bytes

impl Vertex {
    pub fn new(
        pos: [f32; 3],
        color: [f32; 4],
        normal: [f32; 3],
        uv: [f32; 2],
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) -> Self {
        Self {
            pos,
            color,
            normal,
            uv,
            emission,
            gloss,
            reflect,
        }
    }
}

pub struct MeshBuffer {
    pub vao: u32,
    pub vbo: u32,
    pub lm_vbo: u32,
    pub vertex_count: usize,
    pub capacity: usize,
}

impl MeshBuffer {
    fn setup_attribs() {
        let stride = std::mem::size_of::<Vertex>() as i32; // 60
        unsafe {
            // 0: pos (vec3)
            gl::EnableVertexAttribArray(0);
            gl::VertexAttribPointer(0, 3, gl::FLOAT, gl::FALSE, stride, 0 as *const c_void);

            // 1: color (vec4)
            gl::EnableVertexAttribArray(1);
            gl::VertexAttribPointer(1, 4, gl::FLOAT, gl::FALSE, stride, 12 as *const c_void);

            // 2: normal (vec3)
            gl::EnableVertexAttribArray(2);
            gl::VertexAttribPointer(2, 3, gl::FLOAT, gl::FALSE, stride, 28 as *const c_void);

            // 3: uv (vec2)
            gl::EnableVertexAttribArray(3);
            gl::VertexAttribPointer(3, 2, gl::FLOAT, gl::FALSE, stride, 40 as *const c_void);

            // 4: emission (float)
            gl::EnableVertexAttribArray(4);
            gl::VertexAttribPointer(4, 1, gl::FLOAT, gl::FALSE, stride, 48 as *const c_void);

            // 5: gloss (float)
            gl::EnableVertexAttribArray(5);
            gl::VertexAttribPointer(5, 1, gl::FLOAT, gl::FALSE, stride, 52 as *const c_void);

            // 6: reflect (float)
            gl::EnableVertexAttribArray(6);
            gl::VertexAttribPointer(6, 1, gl::FLOAT, gl::FALSE, stride, 56 as *const c_void);
        }
    }

    pub fn new(vertices: &[Vertex]) -> Self {
        Self::new_internal(vertices, None)
    }

    pub fn new_with_lm(vertices: &[Vertex], lm_uvs: &[[f32; 3]]) -> Self {
        Self::new_internal(vertices, Some(lm_uvs))
    }

    fn new_internal(vertices: &[Vertex], lm_uvs: Option<&[[f32; 3]]>) -> Self {
        let mut vao = 0;
        let mut vbo = 0;
        let mut lm_vbo = 0;

        unsafe {
            gl::GenVertexArrays(1, &mut vao);
            gl::GenBuffers(1, &mut vbo);

            gl::BindVertexArray(vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, vbo);

            let size = (vertices.len() * std::mem::size_of::<Vertex>()) as isize;
            gl::BufferData(
                gl::ARRAY_BUFFER,
                size,
                vertices.as_ptr() as *const c_void,
                gl::STATIC_DRAW,
            );

            Self::setup_attribs();

            if let Some(uvs) = lm_uvs {
                if uvs.len() == vertices.len() {
                    gl::GenBuffers(1, &mut lm_vbo);
                    gl::BindBuffer(gl::ARRAY_BUFFER, lm_vbo);
                    let lm_size = (uvs.len() * std::mem::size_of::<[f32; 3]>()) as isize;
                    gl::BufferData(
                        gl::ARRAY_BUFFER,
                        lm_size,
                        uvs.as_ptr() as *const c_void,
                        gl::STATIC_DRAW,
                    );
                    gl::EnableVertexAttribArray(7);
                    gl::VertexAttribPointer(7, 3, gl::FLOAT, gl::FALSE, 12, 0 as *const c_void);
                } else {
                    gl::DisableVertexAttribArray(7);
                }
            } else {
                gl::DisableVertexAttribArray(7);
            }

            gl::BindVertexArray(0);
        }

        Self {
            vao,
            vbo,
            lm_vbo,
            vertex_count: vertices.len(),
            capacity: vertices.len(),
        }
    }

    pub fn new_streaming(vertices: &[Vertex]) -> Self {
        let mut vao = 0;
        let mut vbo = 0;
        let cap = vertices.len().max(256);

        unsafe {
            gl::GenVertexArrays(1, &mut vao);
            gl::GenBuffers(1, &mut vbo);

            gl::BindVertexArray(vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, vbo);

            let cap_bytes = (cap * std::mem::size_of::<Vertex>()) as isize;
            let data_bytes = (vertices.len() * std::mem::size_of::<Vertex>()) as isize;
            gl::BufferData(gl::ARRAY_BUFFER, cap_bytes, std::ptr::null(), gl::STREAM_DRAW);
            if !vertices.is_empty() {
                gl::BufferSubData(
                    gl::ARRAY_BUFFER,
                    0,
                    data_bytes,
                    vertices.as_ptr() as *const c_void,
                );
            }

            Self::setup_attribs();
            gl::DisableVertexAttribArray(7);
            gl::BindVertexArray(0);
        }

        Self {
            vao,
            vbo,
            lm_vbo: 0,
            vertex_count: vertices.len(),
            capacity: cap,
        }
    }

    pub fn update_streaming(&mut self, vertices: &[Vertex]) {
        self.vertex_count = vertices.len();
        if vertices.is_empty() {
            return;
        }
        let elem_size = std::mem::size_of::<Vertex>();
        unsafe {
            gl::BindBuffer(gl::ARRAY_BUFFER, self.vbo);
            if vertices.len() > self.capacity {
                self.capacity = (vertices.len() * 3 / 2).max(256);
                let cap_bytes = (self.capacity * elem_size) as isize;
                gl::BufferData(gl::ARRAY_BUFFER, cap_bytes, std::ptr::null(), gl::STREAM_DRAW);
            } else {
                let cap_bytes = (self.capacity * elem_size) as isize;
                gl::BufferData(gl::ARRAY_BUFFER, cap_bytes, std::ptr::null(), gl::STREAM_DRAW);
            }
            let data_bytes = (vertices.len() * elem_size) as isize;
            gl::BufferSubData(
                gl::ARRAY_BUFFER,
                0,
                data_bytes,
                vertices.as_ptr() as *const c_void,
            );
            gl::BindBuffer(gl::ARRAY_BUFFER, 0);
        }
    }

    pub fn draw(&self) {
        if self.vertex_count > 0 {
            unsafe {
                if self.lm_vbo == 0 {
                    gl::VertexAttrib3f(7, -1.0, -1.0, 0.0);
                }
                gl::BindVertexArray(self.vao);
                gl::DrawArrays(gl::TRIANGLES, 0, self.vertex_count as i32);
                gl::BindVertexArray(0);
            }
        }
    }

    pub fn delete(&mut self) {
        unsafe {
            if self.lm_vbo != 0 {
                gl::DeleteBuffers(1, &self.lm_vbo);
                self.lm_vbo = 0;
            }
            if self.vbo != 0 {
                gl::DeleteBuffers(1, &self.vbo);
                self.vbo = 0;
            }
            if self.vao != 0 {
                gl::DeleteVertexArrays(1, &self.vao);
                self.vao = 0;
            }
            self.vertex_count = 0;
        }
    }
}

impl Drop for MeshBuffer {
    fn drop(&mut self) {
        self.delete();
    }
}

pub struct ReflectionArray {
    pub fbo: u32,
    pub tex: u32,
    pub rbo: u32,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
}

impl ReflectionArray {
    pub fn new(width: u32, height: u32, layers: u32) -> Self {
        let mut ra = Self {
            fbo: 0,
            tex: 0,
            rbo: 0,
            width: 0,
            height: 0,
            layers: 0,
        };
        ra.ensure_size(width, height, layers);
        ra
    }

    pub fn ensure_size(&mut self, width: u32, height: u32, layers: u32) {
        if !gl::GenFramebuffers::is_loaded() {
            return;
        }
        let target_w = width.max(2);
        let target_h = height.max(2);
        let target_layers = layers.max(1);

        if self.fbo == 0 {
            unsafe {
                gl::GenFramebuffers(1, &mut self.fbo);
                gl::GenTextures(1, &mut self.tex);
                gl::GenRenderbuffers(1, &mut self.rbo);
            }
        }

        if self.width == target_w && self.height == target_h && self.layers >= target_layers {
            return;
        }

        let alloc_layers = if target_layers <= 4 {
            target_layers
        } else {
            ((target_layers + 3) & !3).min(crate::config::MAX_MIRRORS as u32)
        };
        self.width = target_w;
        self.height = target_h;
        self.layers = self.layers.max(alloc_layers);

        unsafe {
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.fbo);

            gl::BindTexture(gl::TEXTURE_2D_ARRAY, self.tex);
            gl::TexImage3D(
                gl::TEXTURE_2D_ARRAY,
                0,
                gl::RGBA16F as i32,
                self.width as i32,
                self.height as i32,
                self.layers as i32,
                0,
                gl::RGBA,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D_ARRAY, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);

            gl::BindRenderbuffer(gl::RENDERBUFFER, self.rbo);
            gl::RenderbufferStorage(
                gl::RENDERBUFFER,
                gl::DEPTH24_STENCIL8,
                self.width as i32,
                self.height as i32,
            );

            gl::FramebufferTextureLayer(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                self.tex,
                0,
                0,
            );
            gl::FramebufferRenderbuffer(
                gl::FRAMEBUFFER,
                gl::DEPTH_STENCIL_ATTACHMENT,
                gl::RENDERBUFFER,
                self.rbo,
            );

            if gl::CheckFramebufferStatus(gl::FRAMEBUFFER) != gl::FRAMEBUFFER_COMPLETE {
                eprintln!("ERROR: ReflectionArray Framebuffer is not complete!");
            }

            gl::BindTexture(gl::TEXTURE_2D_ARRAY, 0);
            gl::BindFramebuffer(gl::FRAMEBUFFER, 0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn bind_layer_rect(
        &self,
        layer: u32,
        vp_w: u32,
        vp_h: u32,
        sc_x: i32,
        sc_y: i32,
        sc_w: i32,
        sc_h: i32,
    ) {
        if self.fbo == 0 {
            return;
        }
        let safe_layer = layer.min(self.layers.saturating_sub(1));
        let sx = sc_x.clamp(0, vp_w as i32);
        let sy = sc_y.clamp(0, vp_h as i32);
        let sw = sc_w.clamp(1, (vp_w as i32 - sx).max(1));
        let sh = sc_h.clamp(1, (vp_h as i32 - sy).max(1));
        unsafe {
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.fbo);
            gl::FramebufferTextureLayer(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                self.tex,
                0,
                safe_layer as i32,
            );
            gl::Viewport(0, 0, self.width as i32, self.height as i32);
            gl::Disable(gl::SCISSOR_TEST);
            gl::ColorMask(gl::TRUE, gl::TRUE, gl::TRUE, gl::TRUE);
            gl::DepthMask(gl::TRUE);
            gl::StencilMask(0xFF);
            gl::ClearColor(0.0, 0.0, 0.0, 0.0);
            gl::Clear(gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT | gl::STENCIL_BUFFER_BIT);
            gl::Viewport(0, 0, vp_w as i32, vp_h as i32);
            gl::Enable(gl::SCISSOR_TEST);
            gl::Scissor(sx, sy, sw, sh);
        }
    }

    pub fn unbind(scr_width: u32, scr_height: u32) {
        unsafe {
            gl::Disable(gl::SCISSOR_TEST);
            gl::BindFramebuffer(gl::FRAMEBUFFER, 0);
            gl::Viewport(0, 0, scr_width as i32, scr_height as i32);
        }
    }

    pub fn delete(&mut self) {
        if !gl::DeleteFramebuffers::is_loaded() {
            return;
        }
        unsafe {
            if self.fbo != 0 {
                gl::DeleteFramebuffers(1, &self.fbo);
                self.fbo = 0;
            }
            if self.tex != 0 {
                gl::DeleteTextures(1, &self.tex);
                self.tex = 0;
            }
            if self.rbo != 0 {
                gl::DeleteRenderbuffers(1, &self.rbo);
                self.rbo = 0;
            }
        }
    }
}

impl Drop for ReflectionArray {
    fn drop(&mut self) {
        self.delete();
    }
}

pub struct DynamicMeshBuffer {
    pub vao: u32,
    pub vbo: u32,
    max_vertices: usize,
    vbo_cursor: usize,
}

impl DynamicMeshBuffer {
    pub fn new(max_vertices: usize) -> Self {
        let max_vertices = max_vertices.max(1024);
        let mut vao = 0;
        let mut vbo = 0;

        unsafe {
            gl::GenVertexArrays(1, &mut vao);
            gl::GenBuffers(1, &mut vbo);

            gl::BindVertexArray(vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, vbo);

            let size = (max_vertices * std::mem::size_of::<Vertex>()) as isize;
            gl::BufferData(gl::ARRAY_BUFFER, size, std::ptr::null(), gl::STREAM_DRAW);

            let stride = std::mem::size_of::<Vertex>() as i32; // 60

            gl::EnableVertexAttribArray(0);
            gl::VertexAttribPointer(0, 3, gl::FLOAT, gl::FALSE, stride, 0 as *const c_void);

            gl::EnableVertexAttribArray(1);
            gl::VertexAttribPointer(1, 4, gl::FLOAT, gl::FALSE, stride, 12 as *const c_void);

            gl::EnableVertexAttribArray(2);
            gl::VertexAttribPointer(2, 3, gl::FLOAT, gl::FALSE, stride, 28 as *const c_void);

            gl::EnableVertexAttribArray(3);
            gl::VertexAttribPointer(3, 2, gl::FLOAT, gl::FALSE, stride, 40 as *const c_void);

            gl::EnableVertexAttribArray(4);
            gl::VertexAttribPointer(4, 1, gl::FLOAT, gl::FALSE, stride, 48 as *const c_void);

            gl::EnableVertexAttribArray(5);
            gl::VertexAttribPointer(5, 1, gl::FLOAT, gl::FALSE, stride, 52 as *const c_void);

            gl::EnableVertexAttribArray(6);
            gl::VertexAttribPointer(6, 1, gl::FLOAT, gl::FALSE, stride, 56 as *const c_void);

            gl::BindVertexArray(0);
        }

        Self {
            vao,
            vbo,
            max_vertices,
            vbo_cursor: 0,
        }
    }

    pub fn upload(&mut self, vertices: &[Vertex]) -> i32 {
        if vertices.is_empty() {
            return 0;
        }
        let v_size = std::mem::size_of::<Vertex>();
        let mut count = vertices.len();
        if count > self.max_vertices {
            self.max_vertices = count.next_power_of_two();
            self.vbo_cursor = 0;
            unsafe {
                gl::BindBuffer(gl::ARRAY_BUFFER, self.vbo);
                gl::BufferData(
                    gl::ARRAY_BUFFER,
                    (self.max_vertices * v_size) as isize,
                    std::ptr::null(),
                    gl::STREAM_DRAW,
                );
            }
        }

        unsafe {
            gl::BindBuffer(gl::ARRAY_BUFFER, self.vbo);
            if self.vbo_cursor + count > self.max_vertices {
                self.vbo_cursor = 0;
                gl::BufferData(
                    gl::ARRAY_BUFFER,
                    (self.max_vertices * v_size) as isize,
                    std::ptr::null(),
                    gl::STREAM_DRAW,
                );
            }

            let start_vertex = self.vbo_cursor as i32;
            let byte_offset = (self.vbo_cursor * v_size) as isize;
            let byte_size = (count * v_size) as isize;

            if gl::MapBufferRange::is_loaded() {
                let map_flags = if self.vbo_cursor == 0 {
                    gl::MAP_WRITE_BIT | gl::MAP_INVALIDATE_BUFFER_BIT
                } else {
                    gl::MAP_WRITE_BIT | gl::MAP_UNSYNCHRONIZED_BIT
                };
                let ptr = gl::MapBufferRange(
                    gl::ARRAY_BUFFER,
                    byte_offset,
                    byte_size,
                    map_flags,
                );
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(vertices.as_ptr(), ptr as *mut Vertex, count);
                    gl::UnmapBuffer(gl::ARRAY_BUFFER);
                } else {
                    gl::BufferSubData(
                        gl::ARRAY_BUFFER,
                        byte_offset,
                        byte_size,
                        vertices.as_ptr() as *const c_void,
                    );
                }
            } else {
                gl::BufferSubData(
                    gl::ARRAY_BUFFER,
                    byte_offset,
                    byte_size,
                    vertices.as_ptr() as *const c_void,
                );
            }

            self.vbo_cursor += count;
            count = count.min(i32::MAX as usize);
            let _ = count;
            start_vertex
        }
    }

    #[inline]
    pub fn bind(&self) {
        unsafe {
            gl::VertexAttrib3f(7, -1.0, -1.0, 0.0);
            gl::BindVertexArray(self.vao);
        }
    }

    #[inline]
    pub fn draw_range(&self, start_vertex: i32, count: i32) {
        if count > 0 {
            unsafe {
                gl::DrawArrays(gl::TRIANGLES, start_vertex, count);
            }
        }
    }

    #[inline]
    pub fn unbind() {
        unsafe {
            gl::BindVertexArray(0);
        }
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
    }
}

impl Drop for DynamicMeshBuffer {
    fn drop(&mut self) {
        self.delete();
    }
}