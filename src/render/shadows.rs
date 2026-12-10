use glam::{Mat4, Vec3};
use std::ffi::c_void;

use super::shader::Shader;

pub const CSM_SIZE: u32 = 2048;
pub const GLASS_SHADOW_SIZE: u32 = 2048;
pub const SKY_MAP_SIZE: u32 = 512;
pub const SKY_MAP_RADIUS: f32 = 55.0;
pub const LIGHT_TILE_SIZE: u32 = 32;

const SHADOW_DEPTH_VERT: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;
layout (location = 1) in vec4 aColor;
layout (location = 4) in float aEmission;
uniform mat4 uLightSpaceMatrix;
uniform mat4 model;
uniform vec4 uClipPlane;
out vec3 vColorRGB;
out float vEmission;
void main() {
    vColorRGB = aColor.rgb;
    vEmission = aEmission;
    vec4 wp = model * vec4(aPos, 1.0);
    gl_ClipDistance[0] = dot(wp, uClipPlane);
    gl_Position = uLightSpaceMatrix * wp;
}
"#;

const SHADOW_DEPTH_FRAG: &str = r#"#version 330 core
in vec3 vColorRGB;
in float vEmission;
uniform float uSunLum;
void main() {
    if (vEmission > 0.05) {
        vec3 lin = pow(max(vColorRGB, vec3(0.0)), vec3(2.2));
        float emitLum = dot(lin, vec3(0.2126, 0.7152, 0.0722)) * vEmission * 2.3;
        if (emitLum > max(uSunLum * 1.45, 0.16)) {
            discard;
        }
    }
}
"#;

const SKY_GLASS_VERT: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;
layout (location = 1) in vec4 aColor;
uniform mat4 uSkyMatrix;
uniform mat4 model;
out vec4 vColor;
out float vWorldY;
void main() {
    vec4 wp = model * vec4(aPos, 1.0);
    vWorldY = wp.y;
    vColor = aColor;
    gl_Position = uSkyMatrix * wp;
}
"#;

const SKY_GLASS_FRAG: &str = r#"#version 330 core
out vec4 FragColor;
in vec4 vColor;
in float vWorldY;
void main() {
    if (vColor.a < 0.01) discard;
    FragColor = vec4(vColor.rgb, vColor.a);
}
"#;

const GLASS_SHADOW_VERT: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;
layout (location = 1) in vec4 aColor;
layout (location = 3) in vec2 aTexCoord;
uniform mat4 uLightSpaceMatrix;
uniform mat4 model;
out vec4 vColor;
out vec2 vTexCoord;
void main() {
    vColor = aColor;
    vTexCoord = aTexCoord;
    gl_Position = uLightSpaceMatrix * model * vec4(aPos, 1.0);
}
"#;

const GLASS_THICK_FRAG: &str = r#"#version 330 core
out vec4 FragColor;
in vec4 vColor;
uniform sampler2D uOpaqueDepth;
uniform vec2 uInvMapSize;
uniform vec4 uAtlasRect;
uniform float uDepthSpan;
void main() {
    if (vColor.a < 0.01) discard;
    vec2 uv = (gl_FragCoord.xy - uAtlasRect.xy) * uAtlasRect.zw;
    float wallZ = texture(uOpaqueDepth, uv).r;
    float zClamped = min(gl_FragCoord.z, wallZ);
    float dMeters = (zClamped - 0.5) * uDepthSpan;
    if (gl_FrontFacing) {
        float vis = (gl_FragCoord.z <= wallZ + 0.0003) ? 1.0 : 0.0;
        FragColor = vec4(-dMeters, vis, 0.0, 0.0);
    } else {
        FragColor = vec4(dMeters, 0.0, 0.0, 0.0);
    }
}
"#;

const GLASS_COLOR_FRAG: &str = r#"#version 330 core
out vec4 FragColor;
in vec4 vColor;
in vec2 vTexCoord;
uniform sampler2D uTexMain;
uniform int uTexType;
uniform sampler2D uOpaqueDepth;
uniform sampler2D uGlassThickTex;
uniform vec2 uInvMapSize;
uniform vec4 uAtlasRect;
uniform vec2 uThickTexInvSize;

vec3 applyGlassFilterShadow(vec3 lightCol, float opacity, vec3 glassColor, float pathLen) {
    if (opacity >= 0.98) {
        return vec3(0.0);
    }
    if (opacity <= 0.005) {
        return lightCol;
    }
    float op = clamp(opacity, 0.0, 0.98);
    float surfTrans = pow(max(1.0 - op, 1e-4), 1.35);
    vec3 gLin = clamp(pow(max(glassColor, vec3(1e-4)), vec3(2.2)), vec3(0.005), vec3(1.0));
    vec3 tintSurf = mix(vec3(1.0), gLin, clamp(op * 1.9, 0.0, 1.0));
    float baseSigma = -log(max(1.0 - op * 0.92, 0.02)) * 1.4;
    vec3 tintSigma = -log(gLin) * (0.45 + op * 2.2);
    vec3 volAtten = exp(-(vec3(baseSigma) + tintSigma) * max(pathLen, 0.0));
    return lightCol * tintSurf * surfTrans * volAtten;
}

void main() {
    vec2 uv = (gl_FragCoord.xy - uAtlasRect.xy) * uAtlasRect.zw;
    float wallZ = texture(uOpaqueDepth, uv).r;
    if (gl_FragCoord.z > wallZ + 0.0003) discard;

    vec4 baseRGBA = vColor;
    if (uTexType == 1) {
        if (vTexCoord.x >= 0.001 && vTexCoord.x <= 0.999 &&
            vTexCoord.y >= 0.001 && vTexCoord.y <= 0.999) {
            baseRGBA *= texture(uTexMain, vTexCoord);
        }
    } else if (uTexType == 2) {
        baseRGBA *= texture(uTexMain, vTexCoord);
    }
    if (baseRGBA.a < 0.01) discard;

    vec2 thickUV = gl_FragCoord.xy * uThickTexInvSize;
    vec2 td = texture(uGlassThickTex, thickUV).rg;
    float pathLen = (td.g >= 0.5) ? clamp(max(td.r, 0.0) / td.g, 0.0, 50.0) : 0.0;
    vec3 filtered = applyGlassFilterShadow(vec3(1.0), baseRGBA.a, baseRGBA.rgb, pathLen);
    FragColor = vec4(filtered, 1.0);
}
"#;

const GLASS_DEPTH_FRAG: &str = r#"#version 330 core
out vec4 FragColor;
in vec4 vColor;
in vec2 vTexCoord;
uniform sampler2D uTexMain;
uniform int uTexType;
uniform sampler2D uOpaqueDepth;
uniform vec2 uInvMapSize;
uniform vec4 uAtlasRect;
void main() {
    vec2 uv = (gl_FragCoord.xy - uAtlasRect.xy) * uAtlasRect.zw;
    float wallZ = texture(uOpaqueDepth, uv).r;
    if (gl_FragCoord.z > wallZ + 0.0003) discard;

    vec4 baseRGBA = vColor;
    if (uTexType == 1) {
        if (vTexCoord.x >= 0.001 && vTexCoord.x <= 0.999 &&
            vTexCoord.y >= 0.001 && vTexCoord.y <= 0.999) {
            baseRGBA *= texture(uTexMain, vTexCoord);
        }
    } else if (uTexType == 2) {
        baseRGBA *= texture(uTexMain, vTexCoord);
    }
    if (baseRGBA.a < 0.01) discard;
    FragColor = vec4(gl_FragCoord.z, 0.0, 0.0, 1.0);
}
"#;

pub const PORTAL_CSM_SIZE: u32 = 2048;
pub const PORTAL_CSM1_SIZE: u32 = 1024;
pub const PORTAL_GLASS_SIZE: u32 = 1024;

pub struct ShadowSystem {
    pub csm_fbos: [u32; 2],
    pub csm_tex: [u32; 2],
    pub csm_sizes: [u32; 2],
    pub csm_matrices: [Mat4; 2],
    pub csm_radii: [f32; 2],
    pub csm_depth_spans: [f32; 2],
    pub portal_csm_fbo: u32,
    pub portal_csm_tex: u32,
    pub portal_csm_matrix: Mat4,
    pub portal_csm_radius: f32,
    pub portal_csm1_fbo: u32,
    pub portal_csm1_tex: u32,
    pub portal_csm1_matrix: Mat4,
    pub portal_csm1_radius: f32,
    pub portal_combined_fbo: u32,
    pub portal_combined_tex: u32,
    pub portal_src_combined_matrix: Mat4,
    pub csm_shader: Shader,
    pub glass_shadow_size: u32,

    pub glass_thick_fbo: u32,
    pub glass_thick_tex: u32,
    pub glass_color_fbo: u32,
    pub glass_color_tex: u32,
    pub glass_depth_fbo: u32,
    pub glass_depth_tex: u32,
    pub portal_glass_thick_fbo: u32,
    pub portal_glass_thick_tex: u32,
    pub portal_glass_color_fbo: u32,
    pub portal_glass_color_tex: u32,
    pub portal_glass_depth_fbo: u32,
    pub portal_glass_depth_tex: u32,
    pub glass_thick_shader: Shader,
    pub glass_color_shader: Shader,
    pub glass_depth_shader: Shader,
    pub has_glass_shadows: bool,
    pub has_portal_glass_shadows: bool,
    pub glass_shadow_mask: i32,
    pub portal_glass_shadow_mask: i32,
    pub glass_c1_active: bool,
    pub csm1_last_cam: Vec3,
    pub csm1_last_dir: Vec3,
    pub csm1_dirty: bool,
    pub csm1_last_players: Vec<(u64, Vec3, f32, f32)>,
    csm_anchors: [glam::DVec3; 2],
    csm_anchors_valid: [bool; 2],

    pub sky_fbo: u32,
    pub sky_depth_tex: u32,
    pub sky_glass_fbo: u32,
    pub sky_glass_tex: u32,
    pub sky_matrix: Mat4,
    pub sky_center: Vec3,
    pub sky_dirty: bool,
    pub sky_glass_shader: Shader,
    pub sky_near_y: f32,
    pub sky_far_y: f32,

    pub tile_tex: u32,
    pub tile_grid_w: u32,
    pub tile_grid_h: u32,
    pub tile_buffer: Vec<u32>,
    initialized: bool,
}

impl ShadowSystem {
    pub fn new(win_w: f32, win_h: f32) -> Self {
        let mut sys = Self {
            csm_fbos: [0; 2],
            csm_tex: [0; 2],
            csm_sizes: [CSM_SIZE, CSM_SIZE],
            csm_matrices: [Mat4::IDENTITY; 2],
            csm_radii: [20.0, 85.0],
            csm_depth_spans: [129.0, 239.0],
            portal_csm_fbo: 0,
            portal_csm_tex: 0,
            portal_csm_matrix: Mat4::IDENTITY,
            portal_csm_radius: 20.0,
            portal_csm1_fbo: 0,
            portal_csm1_tex: 0,
            portal_csm1_matrix: Mat4::IDENTITY,
            portal_csm1_radius: 65.0,
            portal_combined_fbo: 0,
            portal_combined_tex: 0,
            portal_src_combined_matrix: Mat4::IDENTITY,
            csm_shader: Shader::from_source(SHADOW_DEPTH_VERT, SHADOW_DEPTH_FRAG)
                .expect("Failed to compile shadow depth shader"),
            glass_shadow_size: GLASS_SHADOW_SIZE,

            glass_thick_fbo: 0,
            glass_thick_tex: 0,
            glass_color_fbo: 0,
            glass_color_tex: 0,
            glass_depth_fbo: 0,
            glass_depth_tex: 0,
            portal_glass_thick_fbo: 0,
            portal_glass_thick_tex: 0,
            portal_glass_color_fbo: 0,
            portal_glass_color_tex: 0,
            portal_glass_depth_fbo: 0,
            portal_glass_depth_tex: 0,
            glass_thick_shader: Shader::from_source(GLASS_SHADOW_VERT, GLASS_THICK_FRAG)
                .expect("Failed to compile glass thick shader"),
            glass_color_shader: Shader::from_source(GLASS_SHADOW_VERT, GLASS_COLOR_FRAG)
                .expect("Failed to compile glass color shader"),
            glass_depth_shader: Shader::from_source(GLASS_SHADOW_VERT, GLASS_DEPTH_FRAG)
                .expect("Failed to compile glass depth shader"),
            has_glass_shadows: false,
            has_portal_glass_shadows: false,
            glass_shadow_mask: 0,
            portal_glass_shadow_mask: 0,
            glass_c1_active: false,
            csm1_last_cam: Vec3::splat(1e9),
            csm1_last_dir: Vec3::Y,
            csm1_dirty: true,
            csm1_last_players: Vec::new(),
            csm_anchors: [glam::DVec3::ZERO; 2],
            csm_anchors_valid: [false; 2],

            sky_fbo: 0,
            sky_depth_tex: 0,
            sky_glass_fbo: 0,
            sky_glass_tex: 0,
            sky_matrix: Mat4::IDENTITY,
            sky_center: Vec3::splat(1e9),
            sky_dirty: true,
            sky_glass_shader: Shader::from_source(SKY_GLASS_VERT, SKY_GLASS_FRAG)
                .expect("Failed to compile sky glass shader"),
            sky_near_y: 120.0,
            sky_far_y: -40.0,

            tile_tex: 0,
            tile_grid_w: ((win_w.max(1.0) as u32) + LIGHT_TILE_SIZE - 1) / LIGHT_TILE_SIZE,
            tile_grid_h: ((win_h.max(1.0) as u32) + LIGHT_TILE_SIZE - 1) / LIGHT_TILE_SIZE,
            tile_buffer: Vec::new(),
            initialized: false,
        };
        sys.ensure_gl_resources();
        sys
    }

    fn ensure_gl_resources(&mut self) {
        if self.initialized || !gl::GenFramebuffers::is_loaded() {
            return;
        }
        unsafe {
            let border_one = [1.0f32, 1.0, 1.0, 1.0];
            gl::GenFramebuffers(2, self.csm_fbos.as_mut_ptr());
            gl::GenTextures(2, self.csm_tex.as_mut_ptr());

            for i in 0..2 {
                let sz = self.csm_sizes[i] as i32;
                gl::BindTexture(gl::TEXTURE_2D, self.csm_tex[i]);
                gl::TexImage2D(
                    gl::TEXTURE_2D,
                    0,
                    gl::DEPTH_COMPONENT24 as i32,
                    sz,
                    sz,
                    0,
                    gl::DEPTH_COMPONENT,
                    gl::FLOAT,
                    std::ptr::null(),
                );
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
                gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
                gl::TexParameteri(
                    gl::TEXTURE_2D,
                    gl::TEXTURE_COMPARE_MODE,
                    gl::COMPARE_REF_TO_TEXTURE as i32,
                );
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_COMPARE_FUNC, gl::LEQUAL as i32);

                gl::BindFramebuffer(gl::FRAMEBUFFER, self.csm_fbos[i]);
                gl::FramebufferTexture2D(
                    gl::FRAMEBUFFER,
                    gl::DEPTH_ATTACHMENT,
                    gl::TEXTURE_2D,
                    self.csm_tex[i],
                    0,
                );
                gl::DrawBuffer(gl::NONE);
                gl::ReadBuffer(gl::NONE);
            }

            // Sky depth map (top-down opaque roof height)
            gl::GenFramebuffers(1, &mut self.sky_fbo);
            gl::GenTextures(1, &mut self.sky_depth_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.sky_depth_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::DEPTH_COMPONENT24 as i32,
                SKY_MAP_SIZE as i32,
                SKY_MAP_SIZE as i32,
                0,
                gl::DEPTH_COMPONENT,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.sky_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::DEPTH_ATTACHMENT,
                gl::TEXTURE_2D,
                self.sky_depth_tex,
                0,
            );
            gl::DrawBuffer(gl::NONE);
            gl::ReadBuffer(gl::NONE);

            // Sky glass color map (for stained glass roofs/gazebos)
            gl::GenFramebuffers(1, &mut self.sky_glass_fbo);
            gl::GenTextures(1, &mut self.sky_glass_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.sky_glass_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::RGBA8 as i32,
                SKY_MAP_SIZE as i32,
                SKY_MAP_SIZE as i32,
                0,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.sky_glass_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                self.sky_glass_tex,
                0,
            );

            let gs = self.glass_shadow_size as i32;
            // Glass thickness buffer (RG32F, 2*gs x gs: left=C0, right=C1)
            gl::GenFramebuffers(1, &mut self.glass_thick_fbo);
            gl::GenTextures(1, &mut self.glass_thick_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.glass_thick_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::RG32F as i32,
                gs * 2,
                gs,
                0,
                gl::RG,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.glass_thick_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                self.glass_thick_tex,
                0,
            );

            // Glass color transmittance map (RGBA16F, 2*gs x gs: left=C0, right=C1)
            gl::GenFramebuffers(1, &mut self.glass_color_fbo);
            gl::GenTextures(1, &mut self.glass_color_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.glass_color_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::RGBA16F as i32,
                gs * 2,
                gs,
                0,
                gl::RGBA,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.glass_color_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                self.glass_color_tex,
                0,
            );

            // Glass front-most depth map (R32F, 2*gs x gs: left=C0, right=C1)
            gl::GenFramebuffers(1, &mut self.glass_depth_fbo);
            gl::GenTextures(1, &mut self.glass_depth_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.glass_depth_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::R32F as i32,
                gs * 2,
                gs,
                0,
                gl::RED,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.glass_depth_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                self.glass_depth_tex,
                0,
            );

            gl::BindFramebuffer(gl::FRAMEBUFFER, 0);

            // Portal cascade 0 (near, 2048x2048) & cascade 1 (far, 1024x1024)
            gl::GenFramebuffers(1, &mut self.portal_csm_fbo);
            gl::GenTextures(1, &mut self.portal_csm_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.portal_csm_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::DEPTH_COMPONENT24 as i32,
                PORTAL_CSM_SIZE as i32,
                PORTAL_CSM_SIZE as i32,
                0,
                gl::DEPTH_COMPONENT,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
            gl::TexParameteri(
                gl::TEXTURE_2D,
                gl::TEXTURE_COMPARE_MODE,
                gl::COMPARE_REF_TO_TEXTURE as i32,
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_COMPARE_FUNC, gl::LEQUAL as i32);
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.portal_csm_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::DEPTH_ATTACHMENT,
                gl::TEXTURE_2D,
                self.portal_csm_tex,
                0,
            );
            gl::DrawBuffer(gl::NONE);
            gl::ReadBuffer(gl::NONE);

            gl::GenFramebuffers(1, &mut self.portal_csm1_fbo);
            gl::GenTextures(1, &mut self.portal_csm1_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.portal_csm1_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::DEPTH_COMPONENT24 as i32,
                PORTAL_CSM1_SIZE as i32,
                PORTAL_CSM1_SIZE as i32,
                0,
                gl::DEPTH_COMPONENT,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
            gl::TexParameteri(
                gl::TEXTURE_2D,
                gl::TEXTURE_COMPARE_MODE,
                gl::COMPARE_REF_TO_TEXTURE as i32,
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_COMPARE_FUNC, gl::LEQUAL as i32);
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.portal_csm1_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::DEPTH_ATTACHMENT,
                gl::TEXTURE_2D,
                self.portal_csm1_tex,
                0,
            );
            gl::DrawBuffer(gl::NONE);
            gl::ReadBuffer(gl::NONE);

            // Combined portal depth atlas (4096x2048):
            // left [0..2048, 0..2048] = PortalSrc, right [2048..4096, 0..1024] = 8x512x512 PortalOut player shadows
            gl::GenFramebuffers(1, &mut self.portal_combined_fbo);
            gl::GenTextures(1, &mut self.portal_combined_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.portal_combined_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::DEPTH_COMPONENT24 as i32,
                (PORTAL_CSM_SIZE * 2) as i32,
                PORTAL_CSM_SIZE as i32,
                0,
                gl::DEPTH_COMPONENT,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
            gl::TexParameteri(
                gl::TEXTURE_2D,
                gl::TEXTURE_COMPARE_MODE,
                gl::COMPARE_REF_TO_TEXTURE as i32,
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_COMPARE_FUNC, gl::LEQUAL as i32);
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.portal_combined_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::DEPTH_ATTACHMENT,
                gl::TEXTURE_2D,
                self.portal_combined_tex,
                0,
            );
            gl::DrawBuffer(gl::NONE);
            gl::ReadBuffer(gl::NONE);
            gl::BindFramebuffer(gl::FRAMEBUFFER, 0);

            // Portal stained-glass shadow maps (2*1024 x 1024: left=C0, right=C1)
            let pgs = PORTAL_GLASS_SIZE as i32;
            gl::GenFramebuffers(1, &mut self.portal_glass_thick_fbo);
            gl::GenTextures(1, &mut self.portal_glass_thick_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.portal_glass_thick_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::RG32F as i32,
                pgs * 2,
                pgs,
                0,
                gl::RG,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.portal_glass_thick_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                self.portal_glass_thick_tex,
                0,
            );

            gl::GenFramebuffers(1, &mut self.portal_glass_color_fbo);
            gl::GenTextures(1, &mut self.portal_glass_color_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.portal_glass_color_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::RGBA16F as i32,
                pgs * 2,
                pgs,
                0,
                gl::RGBA,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.portal_glass_color_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                self.portal_glass_color_tex,
                0,
            );

            gl::GenFramebuffers(1, &mut self.portal_glass_depth_fbo);
            gl::GenTextures(1, &mut self.portal_glass_depth_tex);
            gl::BindTexture(gl::TEXTURE_2D, self.portal_glass_depth_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::R32F as i32,
                pgs * 2,
                pgs,
                0,
                gl::RED,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_BORDER as i32);
            gl::TexParameterfv(gl::TEXTURE_2D, gl::TEXTURE_BORDER_COLOR, border_one.as_ptr());
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.portal_glass_depth_fbo);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                self.portal_glass_depth_tex,
                0,
            );
            gl::BindFramebuffer(gl::FRAMEBUFFER, 0);

            // Tile light mask texture (RGBA32UI)
            gl::GenTextures(1, &mut self.tile_tex);
            self.alloc_tile_texture();
        }
        self.initialized = true;
    }

    unsafe fn alloc_tile_texture(&mut self) {
        let total_u32 = (self.tile_grid_w * self.tile_grid_h * 4) as usize;
        self.tile_buffer.resize(total_u32, 0);
        unsafe {
            gl::BindTexture(gl::TEXTURE_2D, self.tile_tex);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::NEAREST as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::RGBA32UI as i32,
                self.tile_grid_w as i32,
                self.tile_grid_h as i32,
                0,
                gl::RGBA_INTEGER,
                gl::UNSIGNED_INT,
                self.tile_buffer.as_ptr() as *const c_void,
            );
            gl::BindTexture(gl::TEXTURE_2D, 0);
        }
    }

    pub fn resize_tiles(&mut self, win_w: f32, win_h: f32) {
        let gw = ((win_w.max(1.0) as u32) + LIGHT_TILE_SIZE - 1) / LIGHT_TILE_SIZE;
        let gh = ((win_h.max(1.0) as u32) + LIGHT_TILE_SIZE - 1) / LIGHT_TILE_SIZE;
        if gw != self.tile_grid_w || gh != self.tile_grid_h {
            self.tile_grid_w = gw.max(1);
            self.tile_grid_h = gh.max(1);
            if self.initialized && self.tile_tex != 0 {
                unsafe {
                    self.alloc_tile_texture();
                }
            }
        }
    }

    pub fn ensure_resolutions(&mut self, sun_shadow_quality: f32, stained_glass_quality: f32) {
        if !self.initialized {
            return;
        }
        let target_c0 = if sun_shadow_quality < 25.0 {
            1024
        } else if sun_shadow_quality < 70.0 {
            2048
        } else if sun_shadow_quality < 90.0 {
            3072
        } else {
            4096
        };
        let target_c1 = if sun_shadow_quality < 25.0 { 1024 } else { 2048 };
        let target_gs = if stained_glass_quality < 50.0 {
            1024
        } else if stained_glass_quality < 85.0 {
            2048
        } else {
            3072
        };

        if self.csm_sizes[0] != target_c0 || self.csm_sizes[1] != target_c1 {
            self.csm_sizes = [target_c0, target_c1];
            self.csm1_dirty = true;
            self.csm_anchors_valid = [false; 2];
            unsafe {
                for i in 0..2 {
                    let sz = self.csm_sizes[i] as i32;
                    gl::BindTexture(gl::TEXTURE_2D, self.csm_tex[i]);
                    gl::TexImage2D(
                        gl::TEXTURE_2D,
                        0,
                        gl::DEPTH_COMPONENT24 as i32,
                        sz,
                        sz,
                        0,
                        gl::DEPTH_COMPONENT,
                        gl::FLOAT,
                        std::ptr::null(),
                    );
                }
                gl::BindTexture(gl::TEXTURE_2D, 0);
            }
        }

        if self.glass_shadow_size != target_gs {
            self.glass_shadow_size = target_gs;
            self.glass_c1_active = false;
            self.csm1_dirty = true;
            let gs = target_gs as i32;
            unsafe {
                gl::BindTexture(gl::TEXTURE_2D, self.glass_thick_tex);
                gl::TexImage2D(
                    gl::TEXTURE_2D,
                    0,
                    gl::RG32F as i32,
                    gs * 2,
                    gs,
                    0,
                    gl::RG,
                    gl::FLOAT,
                    std::ptr::null(),
                );
                gl::BindTexture(gl::TEXTURE_2D, self.glass_color_tex);
                gl::TexImage2D(
                    gl::TEXTURE_2D,
                    0,
                    gl::RGBA16F as i32,
                    gs * 2,
                    gs,
                    0,
                    gl::RGBA,
                    gl::FLOAT,
                    std::ptr::null(),
                );
                gl::BindTexture(gl::TEXTURE_2D, self.glass_depth_tex);
                gl::TexImage2D(
                    gl::TEXTURE_2D,
                    0,
                    gl::R32F as i32,
                    gs * 2,
                    gs,
                    0,
                    gl::RED,
                    gl::FLOAT,
                    std::ptr::null(),
                );
                gl::BindTexture(gl::TEXTURE_2D, 0);
            }
        }
    }

    pub fn invalidate_csm_anchors(&mut self) {
        self.csm_anchors_valid = [false; 2];
        self.csm1_dirty = true;
        self.csm1_last_players.clear();
        self.sky_dirty = true;
    }

    pub fn update_csm_matrices(&mut self, cam_pos: Vec3, light_dir: Vec3, fog_dist: f32) -> bool {
        let mut dir = light_dir.normalize_or_zero();
        if dir.length_squared() < 0.01 {
            dir = Vec3::Y;
        }
        // Не даём солнечному/лунному лучу быть чрезмерно пологим для стабильной матрицы теней без полос
        if dir.y < 0.075 {
            dir.y = 0.075;
            dir = dir.normalize();
        }
        let d = glam::DVec3::new(dir.x as f64, dir.y as f64, dir.z as f64).normalize();
        let up_d = if d.y.abs() > 0.98 {
            glam::DVec3::Z
        } else {
            glam::DVec3::Y
        };
        let right_d = up_d.cross(d).normalize();
        let up_l_d = d.cross(right_d);
        let cam_d = glam::DVec3::new(cam_pos.x as f64, cam_pos.y as f64, cam_pos.z as f64);

        let new_r1 = fog_dist.clamp(45.0, 85.0);
        let radius_changed = (self.csm_radii[1] - new_r1).abs() > 0.1;
        if radius_changed {
            self.csm_anchors_valid[1] = false;
        }
        self.csm_radii[0] = 20.0;
        self.csm_radii[1] = new_r1;

        let dir_changed = (dir - self.csm1_last_dir).length_squared() > 1e-10;
        let update_csm1 = self.csm1_dirty
            || radius_changed
            || (cam_pos - self.csm1_last_cam).length_squared() > 2.25
            || dir_changed;

        if update_csm1 {
            self.csm1_last_cam = cam_pos;
            self.csm1_last_dir = dir;
            self.csm1_dirty = false;
        }

        let max_idx = if update_csm1 { 2 } else { 1 };
        for i in 0..max_idx {
            let r = self.csm_radii[i] as f64;
            let texel_size = (2.0 * r) / self.csm_sizes[i].max(1) as f64;
            let target_cam = if i == 0 {
                cam_d
            } else {
                glam::DVec3::new(
                    self.csm1_last_cam.x as f64,
                    self.csm1_last_cam.y as f64,
                    self.csm1_last_cam.z as f64,
                )
            };

            // Локальный тексельный якорь: при стоянии на месте не дёргает сетку от вращения солнца,
            // а при движении камеры шагает строго на целое число текселей в базисе света.
            if !self.csm_anchors_valid[i] || (target_cam - self.csm_anchors[i]).length_squared() > r * r {
                self.csm_anchors[i] = target_cam;
                self.csm_anchors_valid[i] = true;
            } else {
                let delta = target_cam - self.csm_anchors[i];
                let du = delta.dot(right_d);
                let dv = delta.dot(up_l_d);
                let dw = delta.dot(d);
                let step_u = if du.abs() >= texel_size {
                    (du / texel_size).trunc() * texel_size
                } else {
                    0.0
                };
                let step_v = if dv.abs() >= texel_size {
                    (dv / texel_size).trunc() * texel_size
                } else {
                    0.0
                };
                self.csm_anchors[i] += right_d * step_u + up_l_d * step_v + d * dw;
            }

            let anchor_d = self.csm_anchors[i];
            let pull_back = if i == 0 { 350.0f64 } else { 420.0f64 };
            let near_z = 1.0f64;
            let far_z = if i == 0 { 520.0f64 } else { 720.0f64 };
            self.csm_depth_spans[i] = (far_z - near_z) as f32;

            let eye_d = anchor_d + d * pull_back;
            let view_d = glam::DMat4::from_cols(
                glam::DVec4::new(right_d.x, up_l_d.x, d.x, 0.0),
                glam::DVec4::new(right_d.y, up_l_d.y, d.y, 0.0),
                glam::DVec4::new(right_d.z, up_l_d.z, d.z, 0.0),
                glam::DVec4::new(
                    -right_d.dot(eye_d),
                    -up_l_d.dot(eye_d),
                    -d.dot(eye_d),
                    1.0,
                ),
            );
            let proj_d = glam::DMat4::orthographic_rh_gl(-r, r, -r, r, near_z, far_z);
            self.csm_matrices[i] = (proj_d * view_d).as_mat4();
        }
        update_csm1
    }

    pub fn update_portal_csm_matrix(&mut self, anchor: Vec3, light_dir: Vec3) -> Mat4 {
        let r_f = self.csm_radii[0].clamp(8.0, 20.0);
        self.update_portal_csm_matrix_with_radius(anchor, light_dir, r_f)
    }

    pub fn update_portal_csm_matrix_with_radius(
        &mut self,
        anchor: Vec3,
        light_dir: Vec3,
        radius: f32,
    ) -> Mat4 {
        let mut dir = light_dir.normalize_or_zero();
        if dir.length_squared() < 0.01 {
            dir = Vec3::Y;
        }
        if dir.y < 0.075 {
            dir.y = 0.075;
            dir = dir.normalize();
        }
        let d = glam::DVec3::new(dir.x as f64, dir.y as f64, dir.z as f64).normalize();
        let up_d = if d.y.abs() > 0.98 {
            glam::DVec3::Z
        } else {
            glam::DVec3::Y
        };
        let right_d = up_d.cross(d).normalize();
        let up_l_d = d.cross(right_d);
        let anchor_d = glam::DVec3::new(anchor.x as f64, anchor.y as f64, anchor.z as f64);
        let r_f = radius.clamp(5.0, 20.0);
        self.portal_csm_radius = r_f;
        let r = r_f as f64;
        let texel_size = (2.0 * r) / PORTAL_CSM_SIZE as f64;
        let u_s = (anchor_d.dot(right_d) / texel_size).round() * texel_size;
        let v_s = (anchor_d.dot(up_l_d) / texel_size).round() * texel_size;
        let snapped_anchor = right_d * u_s + up_l_d * v_s + d * anchor_d.dot(d);
        let eye_d = snapped_anchor + d * 350.0;
        let view_d = glam::DMat4::from_cols(
            glam::DVec4::new(right_d.x, up_l_d.x, d.x, 0.0),
            glam::DVec4::new(right_d.y, up_l_d.y, d.y, 0.0),
            glam::DVec4::new(right_d.z, up_l_d.z, d.z, 0.0),
            glam::DVec4::new(
                -right_d.dot(eye_d),
                -up_l_d.dot(eye_d),
                -d.dot(eye_d),
                1.0,
            ),
        );
        let proj_d = glam::DMat4::orthographic_rh_gl(-r, r, -r, r, 1.0, 520.0);
        self.portal_csm_matrix = (proj_d * view_d).as_mat4();
        self.portal_csm_matrix
    }

    pub fn update_portal_csm_matrices(&mut self, anchor: Vec3, light_dir: Vec3, fog_dist: f32) -> (Mat4, Mat4) {
        let m0 = self.update_portal_csm_matrix(anchor, light_dir);
        let mut dir = light_dir.normalize_or_zero();
        if dir.length_squared() < 0.01 {
            dir = Vec3::Y;
        }
        if dir.y < 0.075 {
            dir.y = 0.075;
            dir = dir.normalize();
        }
        let d = glam::DVec3::new(dir.x as f64, dir.y as f64, dir.z as f64).normalize();
        let up_d = if d.y.abs() > 0.98 {
            glam::DVec3::Z
        } else {
            glam::DVec3::Y
        };
        let right_d = up_d.cross(d).normalize();
        let up_l_d = d.cross(right_d);
        let anchor_d = glam::DVec3::new(anchor.x as f64, anchor.y as f64, anchor.z as f64);
        let r1_f = fog_dist.clamp(45.0, 85.0);
        self.portal_csm1_radius = r1_f;
        let r1 = r1_f as f64;
        let texel_size1 = (2.0 * r1) / PORTAL_CSM1_SIZE as f64;
        let u_s = (anchor_d.dot(right_d) / texel_size1).round() * texel_size1;
        let v_s = (anchor_d.dot(up_l_d) / texel_size1).round() * texel_size1;
        let snapped_anchor = right_d * u_s + up_l_d * v_s + d * anchor_d.dot(d);
        let eye_d = snapped_anchor + d * 420.0;
        let view_d = glam::DMat4::from_cols(
            glam::DVec4::new(right_d.x, up_l_d.x, d.x, 0.0),
            glam::DVec4::new(right_d.y, up_l_d.y, d.y, 0.0),
            glam::DVec4::new(right_d.z, up_l_d.z, d.z, 0.0),
            glam::DVec4::new(
                -right_d.dot(eye_d),
                -up_l_d.dot(eye_d),
                -d.dot(eye_d),
                1.0,
            ),
        );
        let proj_d = glam::DMat4::orthographic_rh_gl(-r1, r1, -r1, r1, 1.0, 720.0);
        self.portal_csm1_matrix = (proj_d * view_d).as_mat4();
        (m0, self.portal_csm1_matrix)
    }

    pub fn compute_portal_out_matrix_snapped(anchor: Vec3, dir_out: Vec3, radius: f32, tile_size: u32) -> Mat4 {
        let mut to_light = dir_out.normalize_or_zero();
        if to_light.length_squared() < 0.01 {
            to_light = Vec3::Y;
        }
        let d = glam::DVec3::new(to_light.x as f64, to_light.y as f64, to_light.z as f64).normalize();
        let up_d = if d.y.abs() > 0.98 {
            glam::DVec3::Z
        } else {
            glam::DVec3::Y
        };
        let right_d = up_d.cross(d).normalize();
        let up_l_d = d.cross(right_d);
        let anchor_d = glam::DVec3::new(anchor.x as f64, anchor.y as f64, anchor.z as f64);
        let r = radius.clamp(6.0, 60.0) as f64;
        let texel_size = (2.0 * r) / tile_size.max(1) as f64;
        let u_s = (anchor_d.dot(right_d) / texel_size).round() * texel_size;
        let v_s = (anchor_d.dot(up_l_d) / texel_size).round() * texel_size;
        let snapped_anchor = right_d * u_s + up_l_d * v_s + d * anchor_d.dot(d);
        let eye_d = snapped_anchor + d * 120.0;
        let view_d = glam::DMat4::from_cols(
            glam::DVec4::new(right_d.x, up_l_d.x, d.x, 0.0),
            glam::DVec4::new(right_d.y, up_l_d.y, d.y, 0.0),
            glam::DVec4::new(right_d.z, up_l_d.z, d.z, 0.0),
            glam::DVec4::new(
                -right_d.dot(eye_d),
                -up_l_d.dot(eye_d),
                -d.dot(eye_d),
                1.0,
            ),
        );
        let proj_d = glam::DMat4::orthographic_rh_gl(-r, r, -r, r, 1.0, 260.0);
        (proj_d * view_d).as_mat4()
    }

    pub fn needs_sky_update(&self, cam_pos: Vec3) -> bool {
        if self.sky_dirty {
            return true;
        }
        let dx = cam_pos.x - self.sky_center.x;
        let dz = cam_pos.z - self.sky_center.z;
        dx * dx + dz * dz > 16.0 // обновляем при сдвиге > 4 м
    }

    pub fn update_sky_matrix(&mut self, cam_pos: Vec3) {
        let texel_size = (2.0 * SKY_MAP_RADIUS) / SKY_MAP_SIZE as f32;
        let sx = (cam_pos.x / texel_size).round() * texel_size;
        let sz = (cam_pos.z / texel_size).round() * texel_size;
        self.sky_center = Vec3::new(sx, 0.0, sz);

        let eye = Vec3::new(sx, self.sky_near_y, sz);
        let target = Vec3::new(sx, 0.0, sz);
        let view = Mat4::look_at_rh(eye, target, Vec3::NEG_Z);
        let depth_span = self.sky_near_y - self.sky_far_y;
        let proj = Mat4::orthographic_rh_gl(
            -SKY_MAP_RADIUS,
            SKY_MAP_RADIUS,
            -SKY_MAP_RADIUS,
            SKY_MAP_RADIUS,
            0.1,
            depth_span,
        );
        self.sky_matrix = proj * view;
        self.sky_dirty = false;
    }

    pub fn delete(&mut self) {
        if self.initialized && gl::DeleteFramebuffers::is_loaded() {
            unsafe {
                gl::DeleteFramebuffers(2, self.csm_fbos.as_ptr());
                gl::DeleteTextures(2, self.csm_tex.as_ptr());
                gl::DeleteFramebuffers(1, &self.portal_csm_fbo);
                gl::DeleteTextures(1, &self.portal_csm_tex);
                gl::DeleteFramebuffers(1, &self.portal_csm1_fbo);
                gl::DeleteTextures(1, &self.portal_csm1_tex);
                gl::DeleteFramebuffers(1, &self.portal_combined_fbo);
                gl::DeleteTextures(1, &self.portal_combined_tex);
                gl::DeleteFramebuffers(1, &self.glass_thick_fbo);
                gl::DeleteTextures(1, &self.glass_thick_tex);
                gl::DeleteFramebuffers(1, &self.glass_color_fbo);
                gl::DeleteTextures(1, &self.glass_color_tex);
                gl::DeleteFramebuffers(1, &self.glass_depth_fbo);
                gl::DeleteTextures(1, &self.glass_depth_tex);
                gl::DeleteFramebuffers(1, &self.portal_glass_thick_fbo);
                gl::DeleteTextures(1, &self.portal_glass_thick_tex);
                gl::DeleteFramebuffers(1, &self.portal_glass_color_fbo);
                gl::DeleteTextures(1, &self.portal_glass_color_tex);
                gl::DeleteFramebuffers(1, &self.portal_glass_depth_fbo);
                gl::DeleteTextures(1, &self.portal_glass_depth_tex);
                gl::DeleteFramebuffers(1, &self.sky_fbo);
                gl::DeleteTextures(1, &self.sky_depth_tex);
                gl::DeleteFramebuffers(1, &self.sky_glass_fbo);
                gl::DeleteTextures(1, &self.sky_glass_tex);
                gl::DeleteTextures(1, &self.tile_tex);
            }
            self.initialized = false;
        }
        self.csm_shader.delete();
        self.glass_thick_shader.delete();
        self.glass_color_shader.delete();
        self.glass_depth_shader.delete();
        self.sky_glass_shader.delete();
    }
}

impl Drop for ShadowSystem {
    fn drop(&mut self) {
        self.delete();
    }
}