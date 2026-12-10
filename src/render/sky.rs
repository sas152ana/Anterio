use glam::{Mat4, Vec2, Vec3, Vec4};
use std::ffi::c_void;

use super::shader::Shader;

const STAR_VERT_SHADER: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;
layout (location = 1) in float aSize;
uniform mat4 view;
uniform mat4 projection;
uniform mat4 model;
out float vSize;
void main() {
    gl_Position = projection * view * model * vec4(aPos * 800.0, 1.0);
    gl_PointSize = aSize;
    vSize = aSize;
}
"#;

const STAR_FRAG_SHADER: &str = r#"#version 330 core
out vec4 FragColor;
in float vSize;
uniform float starAlpha;
uniform vec3 starColor;
void main() {
    vec2 coord = gl_PointCoord - vec2(0.5);
    float dist = length(coord);
    if (dist > 0.5) discard;
    float intensity = smoothstep(0.5, 0.05, dist);
    FragColor = vec4(starColor, starAlpha * intensity);
}
"#;

pub struct StarRenderer {
    vao: u32,
    vbo: u32,
    count: usize,
    shader: Shader,
}

impl StarRenderer {
    pub fn new(count: usize) -> Self {
        let mut data = Vec::with_capacity(count * 4);

        let mut seed: u64 = 77712345;
        let mut rand_f = || -> f32 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 32) as u32 as f32) / (u32::MAX as f32)
        };

        for _ in 0..count {
            let phi = rand_f() * std::f32::consts::PI * 2.0;
            let costheta = rand_f() * 2.0 - 1.0;
            let theta = costheta.acos();

            let x = theta.sin() * phi.cos();
            let y = theta.sin() * phi.sin();
            let z = theta.cos();

            let r = rand_f();
            let size = if r > 0.98 {
                2.5 + rand_f() * 1.5
            } else if r > 0.7 {
                1.5 + rand_f() * 1.0
            } else {
                0.8 + rand_f() * 0.7
            };

            data.push(x);
            data.push(y);
            data.push(z);
            data.push(size);
        }

        let mut vao = 0;
        let mut vbo = 0;

        unsafe {
            gl::GenVertexArrays(1, &mut vao);
            gl::GenBuffers(1, &mut vbo);

            gl::BindVertexArray(vao);
            gl::BindBuffer(gl::ARRAY_BUFFER, vbo);

            let bytes = data.len() * std::mem::size_of::<f32>();
            gl::BufferData(
                gl::ARRAY_BUFFER,
                bytes as isize,
                data.as_ptr() as *const c_void,
                gl::STATIC_DRAW,
            );

            let stride = 4 * std::mem::size_of::<f32>() as i32;
            gl::EnableVertexAttribArray(0);
            gl::VertexAttribPointer(0, 3, gl::FLOAT, gl::FALSE, stride, 0 as *const c_void);

            gl::EnableVertexAttribArray(1);
            gl::VertexAttribPointer(
                1,
                1,
                gl::FLOAT,
                gl::FALSE,
                stride,
                (3 * std::mem::size_of::<f32>()) as *const c_void,
            );

            gl::BindVertexArray(0);
        }

        let shader = Shader::from_source(STAR_VERT_SHADER, STAR_FRAG_SHADER)
            .expect("Failed to compile StarRenderer shader");

        Self {
            vao,
            vbo,
            count,
            shader,
        }
    }

    pub fn draw(
        &self,
        view: Mat4,
        proj: Mat4,
        cam_pos: Vec3,
        sun_angle_time: f32,
        sun_tilt: f32,
        sun_rot_y: f32,
    ) {
        let rad_time = sun_angle_time.to_radians();
        let rad_tilt = sun_tilt.to_radians();
        let base_y = rad_time.sin();
        let norm_factor = (1.0 + rad_tilt.tan().powi(2)).sqrt();
        let h = base_y / norm_factor;

        let star_fade_start = -0.05;
        let star_fade_full = -0.10;

        let alpha = if h > star_fade_start {
            0.0
        } else if h < star_fade_full {
            1.0
        } else {
            let t = (star_fade_start - h) / (star_fade_start - star_fade_full);
            t * t
        };

        if alpha <= 0.01 {
            return;
        }

        self.shader.bind();

        let tilt_mat = Mat4::from_rotation_x(sun_tilt.to_radians());
        let time_mat = Mat4::from_rotation_x(sun_angle_time.to_radians());
        let rot_y_mat = Mat4::from_rotation_y(sun_rot_y.to_radians());
        let trans = Mat4::from_translation(cam_pos);
        let model = trans * rot_y_mat * (time_mat * tilt_mat);

        self.shader.set_mat4("projection", &proj);
        self.shader.set_mat4("view", &view);
        self.shader.set_mat4("model", &model);
        self.shader.set_f32("starAlpha", alpha);
        self.shader.set_vec3("starColor", Vec3::new(1.5, 1.58, 1.8));

        unsafe {
            gl::Enable(gl::PROGRAM_POINT_SIZE);
            gl::Enable(gl::BLEND);
            gl::BlendFunc(gl::SRC_ALPHA, gl::ONE);
            gl::DepthMask(gl::FALSE);

            gl::BindVertexArray(self.vao);
            gl::DrawArrays(gl::POINTS, 0, self.count as i32);
            gl::BindVertexArray(0);

            gl::DepthMask(gl::TRUE);
            gl::BlendFunc(gl::SRC_ALPHA, gl::ONE_MINUS_SRC_ALPHA);
            gl::Disable(gl::BLEND);
            gl::Disable(gl::PROGRAM_POINT_SIZE);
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
        self.shader.delete();
    }
}

impl Drop for StarRenderer {
    fn drop(&mut self) {
        self.delete();
    }
}

const CLOUD_VERT_SHADER: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;
layout (location = 1) in vec2 aTex;
uniform mat4 view;
uniform mat4 projection;
uniform mat4 model;
uniform vec2 uvOffset;
uniform float cloudScale;
out vec2 vTex;
out vec3 FragPos; 
void main() {
    vec4 worldPos = model * vec4(aPos, 1.0);
    gl_Position = projection * view * worldPos;
    float cNear = 0.1;
    float cFar = 20000.0;
    gl_Position.z = gl_Position.w * ((cFar + cNear) / (cFar - cNear)) - (2.0 * cFar * cNear) / (cFar - cNear);
    FragPos = vec3(worldPos);
    vTex = aTex * cloudScale + uvOffset; 
}
"#;

const CLOUD_FRAG_SHADER: &str = r#"#version 330 core
out vec4 FragColor;
in vec2 vTex;
in vec3 FragPos;
uniform sampler2D cloudTex;
uniform vec4 cloudColorTint;
uniform float visibility;
uniform vec3 viewPos;
uniform float fogLimit; 

vec2 rotate(vec2 uv, float angle) {
    float s = sin(angle);
    float c = cos(angle);
    mat2 rot = mat2(c, -s, s, c);
    return rot * uv;
}

void main() {
    vec2 uv1 = rotate(vTex, 0.18);
    vec4 col1 = texture(cloudTex, uv1);
    vec2 uv2 = rotate(vTex * 1.55 + vec2(2.3, 5.1), -0.68);
    vec4 col2 = texture(cloudTex, uv2);
    float combinedAlpha = col1.a * 0.62 + col2.a * 0.38;
    float density = smoothstep(0.15, 0.72, combinedAlpha);
    if (density < 0.01) discard;
    vec3 finalRGB = pow(max(cloudColorTint.rgb, vec3(1e-4)), vec3(2.2));
    float alpha = density * visibility;
    float dist = length(FragPos - viewPos);
    float fadeStart = fogLimit * 0.6;
    float fadeEnd = fogLimit * 0.95;
    float fogFactor = (fadeEnd - dist) / (fadeEnd - fadeStart);
    fogFactor = clamp(fogFactor, 0.0, 1.0);
    alpha *= fogFactor;
    FragColor = vec4(finalRGB, alpha);
}
"#;

pub struct CloudRenderer {
    pub tex_id: u32,
    vao: u32,
    vbo: u32,
    ebo: u32,
    shader: Shader,
    pub smooth_vis: f32,
    pub smooth_color: Vec3,
    pub cloud_offset_x: f32,
    pub cloud_offset_z: f32,
    pub sub_smooth_vis: [f32; 10],
    pub sub_smooth_color: [Vec3; 10],
    pub sub_offset_x: [f32; 10],
    pub sub_offset_z: [f32; 10],
}

impl CloudRenderer {
    pub fn new(tex_id: u32) -> Self {
        let shader = Shader::from_source(CLOUD_VERT_SHADER, CLOUD_FRAG_SHADER)
            .expect("Failed to compile CloudRenderer shader");

        let vertices: [f32; 20] = [
            -0.5, 0.0, -0.5, 0.0, 0.0,
             0.5, 0.0, -0.5, 1.0, 0.0,
             0.5, 0.0,  0.5, 1.0, 1.0,
            -0.5, 0.0,  0.5, 0.0, 1.0,
        ];
        let indices: [u32; 6] = [0, 1, 2, 2, 3, 0];

        let mut vao = 0;
        let mut vbo = 0;
        let mut ebo = 0;

        unsafe {
            gl::GenVertexArrays(1, &mut vao);
            gl::GenBuffers(1, &mut vbo);
            gl::GenBuffers(1, &mut ebo);

            gl::BindVertexArray(vao);

            gl::BindBuffer(gl::ARRAY_BUFFER, vbo);
            gl::BufferData(
                gl::ARRAY_BUFFER,
                (vertices.len() * std::mem::size_of::<f32>()) as isize,
                vertices.as_ptr() as *const c_void,
                gl::STATIC_DRAW,
            );

            gl::BindBuffer(gl::ELEMENT_ARRAY_BUFFER, ebo);
            gl::BufferData(
                gl::ELEMENT_ARRAY_BUFFER,
                (indices.len() * std::mem::size_of::<u32>()) as isize,
                indices.as_ptr() as *const c_void,
                gl::STATIC_DRAW,
            );

            let stride = 5 * std::mem::size_of::<f32>() as i32;
            gl::EnableVertexAttribArray(0);
            gl::VertexAttribPointer(0, 3, gl::FLOAT, gl::FALSE, stride, 0 as *const c_void);

            gl::EnableVertexAttribArray(1);
            gl::VertexAttribPointer(
                1,
                2,
                gl::FLOAT,
                gl::FALSE,
                stride,
                (3 * std::mem::size_of::<f32>()) as *const c_void,
            );

            gl::BindVertexArray(0);
        }

        Self {
            tex_id,
            vao,
            vbo,
            ebo,
            shader,
            smooth_vis: 0.0,
            smooth_color: Vec3::ONE,
            cloud_offset_x: 0.0,
            cloud_offset_z: 0.0,
            sub_smooth_vis: [0.0; 10],
            sub_smooth_color: [Vec3::ONE; 10],
            sub_offset_x: [0.0; 10],
            sub_offset_z: [0.0; 10],
        }
    }

    pub fn update_subspace(
        &mut self,
        subspace: u8,
        dt: f32,
        sun_speed: f32,
        light_color: Vec3,
        light_intensity: f32,
    ) {
        let s = (subspace as usize).min(9);
        let wind_speed = sun_speed * 0.004;
        self.sub_offset_x[s] += wind_speed * dt;
        self.sub_offset_z[s] += (wind_speed * 0.6) * dt;

        let target_tint = light_color * 0.8 + Vec3::splat(0.2);
        let color_lerp = if dt <= 0.0 { 1.0 } else { (2.0 * dt).min(1.0) };
        self.sub_smooth_color[s] = self.sub_smooth_color[s].lerp(target_tint, color_lerp);

        let target_vis = 0.15 + (light_intensity * 0.85);
        let vis_lerp = if dt <= 0.0 { 1.0 } else { (1.5 * dt).min(1.0) };
        self.sub_smooth_vis[s] = crate::math::lerp(self.sub_smooth_vis[s], target_vis, vis_lerp);

        if s == 0 {
            self.cloud_offset_x = self.sub_offset_x[0];
            self.cloud_offset_z = self.sub_offset_z[0];
            self.smooth_color = self.sub_smooth_color[0];
            self.smooth_vis = self.sub_smooth_vis[0];
        }
    }

    pub fn draw_subspace(
        &self,
        subspace: u8,
        view: Mat4,
        proj: Mat4,
        cam_pos: Vec3,
        fog_dist: f32,
    ) {
        let s = (subspace as usize).min(9);
        self.draw_with_params(
            view,
            proj,
            cam_pos,
            fog_dist,
            self.sub_offset_x[s],
            self.sub_offset_z[s],
            self.sub_smooth_color[s],
            self.sub_smooth_vis[s],
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_with_params(
        &self,
        view: Mat4,
        proj: Mat4,
        cam_pos: Vec3,
        fog_dist: f32,
        off_x: f32,
        off_z: f32,
        color: Vec3,
        vis: f32,
    ) {
        self.shader.bind();

        let cloud_height = 300.0;
        let height_scale = cloud_height / 100.0;
        let plane_size = (fog_dist * 10.0 * height_scale).max(18000.0);

        let m_trans = Mat4::from_translation(Vec3::new(cam_pos.x, cloud_height, cam_pos.z));
        let m_scale = Mat4::from_scale(Vec3::new(plane_size, 1.0, plane_size));
        let model = m_trans * m_scale;

        self.shader.set_mat4("view", &view);
        self.shader.set_mat4("projection", &proj);
        self.shader.set_mat4("model", &model);
        self.shader.set_vec3("viewPos", cam_pos);

        let limit = (fog_dist * 6.0 * height_scale).min(plane_size * 0.48);
        self.shader.set_f32("fogLimit", limit);

        let world_scale_factor = 6000.0;
        let tiling = plane_size / world_scale_factor;
        let u_shift = off_x + (cam_pos.x / plane_size) * tiling;
        let v_shift = off_z + (cam_pos.z / plane_size) * tiling;
        self.shader.set_vec2("uvOffset", Vec2::new(u_shift, v_shift));
        self.shader.set_f32("cloudScale", tiling);

        self.shader.set_vec4(
            "cloudColorTint",
            Vec4::new(color.x, color.y, color.z, 1.0),
        );
        self.shader.set_f32("visibility", vis);

        unsafe {
            gl::Disable(gl::CULL_FACE);
            gl::Disable(gl::DEPTH_TEST);
            gl::ActiveTexture(gl::TEXTURE0);
            gl::BindTexture(gl::TEXTURE_2D, self.tex_id);
            self.shader.set_i32("cloudTex", 0);

            gl::DepthMask(gl::FALSE);
            gl::Enable(gl::BLEND);
            gl::BlendFunc(gl::SRC_ALPHA, gl::ONE_MINUS_SRC_ALPHA);

            gl::BindVertexArray(self.vao);
            gl::DrawElements(gl::TRIANGLES, 6, gl::UNSIGNED_INT, std::ptr::null());
            gl::BindVertexArray(0);

            gl::DepthMask(gl::TRUE);
            gl::Enable(gl::DEPTH_TEST);
            gl::Disable(gl::BLEND);
            gl::Enable(gl::CULL_FACE);
        }
    }

    pub fn delete(&mut self) {
        unsafe {
            if self.vbo != 0 {
                gl::DeleteBuffers(1, &self.vbo);
                self.vbo = 0;
            }
            if self.ebo != 0 {
                gl::DeleteBuffers(1, &self.ebo);
                self.ebo = 0;
            }
            if self.vao != 0 {
                gl::DeleteVertexArrays(1, &self.vao);
                self.vao = 0;
            }
        }
        self.shader.delete();
    }
}

impl Drop for CloudRenderer {
    fn drop(&mut self) {
        self.delete();
    }
}