use glam::{Mat4, Vec2, Vec3, Vec4};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;

pub struct Shader {
    pub program: u32,
    uniform_cache: RefCell<HashMap<String, i32>>,
}

impl Shader {
    pub fn from_source(vert_src: &str, frag_src: &str) -> Result<Self, String> {
        let vs = Self::compile_shader(vert_src, gl::VERTEX_SHADER)?;
        let fs = match Self::compile_shader(frag_src, gl::FRAGMENT_SHADER) {
            Ok(s) => s,
            Err(e) => {
                unsafe { gl::DeleteShader(vs); }
                return Err(e);
            }
        };

        unsafe {
            let program = gl::CreateProgram();
            gl::AttachShader(program, vs);
            gl::AttachShader(program, fs);
            gl::LinkProgram(program);

            let mut success = 0;
            gl::GetProgramiv(program, gl::LINK_STATUS, &mut success);
            if success == 0 {
                let mut len = 0;
                gl::GetProgramiv(program, gl::INFO_LOG_LENGTH, &mut len);
                let mut buffer = vec![0u8; len as usize];
                gl::GetProgramInfoLog(
                    program,
                    len,
                    std::ptr::null_mut(),
                    buffer.as_mut_ptr() as *mut i8,
                );
                gl::DeleteShader(vs);
                gl::DeleteShader(fs);
                gl::DeleteProgram(program);
                return Err(format!(
                    "Shader link error: {}",
                    String::from_utf8_lossy(&buffer)
                ));
            }

            gl::DeleteShader(vs);
            gl::DeleteShader(fs);

            Ok(Self {
                program,
                uniform_cache: RefCell::new(HashMap::with_capacity(64)),
            })
        }
    }

    fn compile_shader(src: &str, shader_type: u32) -> Result<u32, String> {
        let c_str = CString::new(src).map_err(|e| e.to_string())?;
        unsafe {
            let shader = gl::CreateShader(shader_type);
            gl::ShaderSource(shader, 1, &c_str.as_ptr(), std::ptr::null());
            gl::CompileShader(shader);

            let mut success = 0;
            gl::GetShaderiv(shader, gl::COMPILE_STATUS, &mut success);
            if success == 0 {
                let mut len = 0;
                gl::GetShaderiv(shader, gl::INFO_LOG_LENGTH, &mut len);
                let mut buffer = vec![0u8; len as usize];
                gl::GetShaderInfoLog(
                    shader,
                    len,
                    std::ptr::null_mut(),
                    buffer.as_mut_ptr() as *mut i8,
                );
                gl::DeleteShader(shader);
                let type_str = if shader_type == gl::VERTEX_SHADER {
                    "VERTEX"
                } else {
                    "FRAGMENT"
                };
                return Err(format!(
                    "{} Shader compile error: {}",
                    type_str,
                    String::from_utf8_lossy(&buffer)
                ));
            }

            Ok(shader)
        }
    }

    pub fn bind(&self) {
        unsafe {
            gl::UseProgram(self.program);
        }
    }

    pub fn get_uniform_location(&self, name: &str) -> i32 {
        if let Some(&loc) = self.uniform_cache.borrow().get(name) {
            return loc;
        }
        let c_name = CString::new(name).unwrap();
        let loc = unsafe { gl::GetUniformLocation(self.program, c_name.as_ptr()) };
        self.uniform_cache.borrow_mut().insert(name.to_string(), loc);
        loc
    }

    #[inline]
    pub fn set_i32_loc(&self, loc: i32, val: i32) {
        if loc >= 0 {
            unsafe { gl::Uniform1i(loc, val); }
        }
    }

    #[inline]
    pub fn set_f32_loc(&self, loc: i32, val: f32) {
        if loc >= 0 {
            unsafe { gl::Uniform1f(loc, val); }
        }
    }

    #[inline]
    pub fn set_vec3_loc(&self, loc: i32, val: Vec3) {
        if loc >= 0 {
            unsafe { gl::Uniform3f(loc, val.x, val.y, val.z); }
        }
    }

    pub fn set_mat4(&self, name: &str, mat: &Mat4) {
        let loc = self.get_uniform_location(name);
        if loc >= 0 {
            unsafe {
                gl::UniformMatrix4fv(loc, 1, gl::FALSE, mat.to_cols_array().as_ptr());
            }
        }
    }

    pub fn set_vec2(&self, name: &str, val: Vec2) {
        let loc = self.get_uniform_location(name);
        if loc >= 0 {
            unsafe {
                gl::Uniform2f(loc, val.x, val.y);
            }
        }
    }

    pub fn set_vec3(&self, name: &str, val: Vec3) {
        let loc = self.get_uniform_location(name);
        if loc >= 0 {
            unsafe {
                gl::Uniform3f(loc, val.x, val.y, val.z);
            }
        }
    }

    pub fn set_vec4(&self, name: &str, val: Vec4) {
        let loc = self.get_uniform_location(name);
        if loc >= 0 {
            unsafe {
                gl::Uniform4f(loc, val.x, val.y, val.z, val.w);
            }
        }
    }

    pub fn set_f32(&self, name: &str, val: f32) {
        let loc = self.get_uniform_location(name);
        if loc >= 0 {
            unsafe {
                gl::Uniform1f(loc, val);
            }
        }
    }

    pub fn set_i32(&self, name: &str, val: i32) {
        let loc = self.get_uniform_location(name);
        if loc >= 0 {
            unsafe {
                gl::Uniform1i(loc, val);
            }
        }
    }

    pub fn set_vec3_array(&self, name: &str, count: i32, data: &[f32]) {
        let loc = self.get_uniform_location(name);
        if loc >= 0 {
            unsafe {
                gl::Uniform3fv(loc, count, data.as_ptr());
            }
        }
    }

    pub fn set_vec4_array(&self, name: &str, count: i32, data: &[f32]) {
        let loc = self.get_uniform_location(name);
        if loc >= 0 {
            unsafe {
                gl::Uniform4fv(loc, count, data.as_ptr());
            }
        }
    }

    pub fn delete(&mut self) {
        unsafe {
            if self.program != 0 {
                gl::DeleteProgram(self.program);
                self.program = 0;
            }
        }
    }
}

impl Drop for Shader {
    fn drop(&mut self) {
        self.delete();
    }
}

pub const DEFAULT_VERT_SHADER: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;
layout (location = 1) in vec4 aColor;
layout (location = 2) in vec3 aNormal;
layout (location = 3) in vec2 aTexCoord;
layout (location = 4) in float aEmission;
layout (location = 5) in float aGloss;
layout (location = 6) in float aReflect;
layout (location = 7) in vec3 aLightmapUV;

uniform mat4 model;
uniform mat4 view;
uniform mat4 projection;
uniform int useWorldUV; 
uniform float uvScale;
uniform vec4 uClipPlane;
uniform vec4 uClipPlane2;
uniform int uFlipNormal;

out vec3 FragPos;
out vec4 vColor;
out vec3 Normal;
out vec2 TexCoord;
out vec3 vLightmapUV;
out float vEmission;
out float vGloss;
out float vReflect;
out float vIsFloor;

invariant gl_Position;

void main()
{
    vec4 worldPos = model * vec4(aPos, 1.0);
    gl_ClipDistance[0] = dot(worldPos, uClipPlane);
    gl_ClipDistance[1] = dot(worldPos, uClipPlane2);
    FragPos = vec3(worldPos);
    vec3 n = mat3(transpose(inverse(model))) * aNormal;
    Normal = (uFlipNormal == 1) ? -n : n;
    vColor = aColor;
    vEmission = aEmission;
    vGloss = aGloss;
    vReflect = aReflect;
    vLightmapUV = aLightmapUV;
    vIsFloor = float(useWorldUV);
    if (useWorldUV == 1) {
        TexCoord = vec2(worldPos.x, worldPos.z) * uvScale;
    } else {
        TexCoord = aTexCoord;
    }
    gl_Position = projection * view * worldPos;
}
"#;

pub const DEPTH_VERT_SHADER: &str = r#"#version 330 core
layout (location = 0) in vec3 aPos;

uniform mat4 model;
uniform mat4 view;
uniform mat4 projection;
uniform vec4 uClipPlane;

invariant gl_Position;

void main()
{
    vec4 worldPos = model * vec4(aPos, 1.0);
    gl_ClipDistance[0] = dot(worldPos, uClipPlane);
    gl_Position = projection * view * worldPos;
}
"#;

pub const DEPTH_FRAG_SHADER: &str = r#"#version 330 core
void main() {}
"#;

pub fn build_default_frag_shader() -> String {
    format!(
        r#"#version 330 core
#define MAX_MIRRORS {max_mirrors}
#define MAX_OCCLUDERS {max_occluders}
#define MAX_ROT_OCCLUDERS {max_rot_occluders}
#define MAX_GLASS_OCCLUDERS {max_glass_occluders}
#define MAX_CAM_MEDIA {max_cam_media}
#define MAX_LIGHT_PORTALS {max_light_portals}
#define MAX_AREA_LIGHTS {max_area_lights}

layout(location = 0, index = 0) out vec4 FragColor;
layout(location = 0, index = 1) out vec4 FragTransmittance;
in vec3 FragPos;
in vec4 vColor;
in vec3 Normal;
in vec2 TexCoord;
in vec3 vLightmapUV;
in float vEmission; 
in float vGloss;
in float vReflect;
in float vIsFloor;

uniform sampler2D uTexMain;
uniform sampler2D uTexNoise;
uniform sampler2DShadow uShadowMap0;
uniform sampler2DShadow uShadowMap1;
uniform sampler2D uSkyDepthMap;
uniform sampler2D uSkyGlassMap;
uniform sampler2DArray uLightmapDirect;
uniform sampler2DArray uLightmapSky;
uniform sampler3D uLightProbeTex;
uniform vec3 uProbeBoundsMin;
uniform vec3 uProbeBoundsMax;
uniform int uUseLightProbes;
uniform sampler2D uGlassShadowMap;
uniform sampler2D uGlassDepthMap;
uniform int uUseLightmap;
uniform int uUseGlassShadow;
uniform sampler2DArray uTexReflections;
uniform sampler2DArray uTexBounce;
uniform sampler2DShadow uPortalSrcShadowMap;
uniform mat4 uPortalSrcLightMat;
uniform int uUsePortalSrcShadow;
uniform int uPortalSrcSubspace;
uniform vec3 uPlayerShadowMin;
uniform vec3 uPlayerShadowMax;
uniform vec3 uShadowBiasScale;
uniform int uPortalOutShadowMask;
uniform int uPortalSrcTexIsCombined;
uniform int uNumMixedBoxes;
uniform sampler2D uMirrorDataTex;
uniform int uTexType;
uniform vec2 uWindowSize; 
uniform int uReflectionMode;
uniform int uActiveMirrors;
uniform vec2 uReflTexSize;
uniform vec3 viewPos;
uniform vec3 sunDirection;
uniform vec3 sunColor;
uniform vec3 ambientColor;
uniform float lightIntensity;

uniform mat4 uLightSpaceMatrix[2];
uniform vec2 uCascadeRadii;
uniform vec3 uShadowInvSizes;
uniform float uMainShadowTexelWorld;
uniform int uUseShadowMaps;
uniform mat4 uSkyMatrix;
uniform int uUseSkyMap;

uniform vec3 uBoxMin[MAX_OCCLUDERS];
uniform vec3 uBoxMax[MAX_OCCLUDERS];
uniform vec4 uBoxColor[MAX_OCCLUDERS];
uniform int uNumBoxes;
uniform vec3 uOccBoundsMin;
uniform vec3 uOccBoundsMax;

uniform mat4 uRotBoxInv[MAX_ROT_OCCLUDERS];
uniform vec3 uRotBoxMin[MAX_ROT_OCCLUDERS];
uniform vec3 uRotBoxMax[MAX_ROT_OCCLUDERS];
uniform vec4 uRotBoxColor[MAX_ROT_OCCLUDERS];
uniform int uNumRotBoxes;

uniform sampler2D uPolyOccTex;
uniform int uNumPolyBoxes;

uniform vec3 uGlassMin[MAX_GLASS_OCCLUDERS];
uniform vec3 uGlassMax[MAX_GLASS_OCCLUDERS];
uniform vec4 uGlassColor[MAX_GLASS_OCCLUDERS];
uniform int uNumGlassBoxes;

uniform int uIsCreative;
uniform int uIsReflectionPass;
uniform int uHasMirrorSelfClip;
uniform vec4 uMirrorSelfPlane;
uniform vec3 uMirrorSelfMin;
uniform vec3 uMirrorSelfMax;
uniform int uFlipNormal;
uniform int uSunShadowMode;
uniform float uSunShadowSoftness;
uniform int uShadowAA;
uniform int uGlassQuality;
uniform int uMaxDynOccluders;
uniform float uTime;
uniform vec3 uSkySunDir;
uniform float uMirrorAtten;
uniform float uGiFactor;

#define NR_POINT_LIGHTS {max_point_lights}
uniform vec4 uLightPosRange[NR_POINT_LIGHTS]; // xyz = pos (or dir for sun beam), w = maxRangeSq
uniform vec4 uLightColor[NR_POINT_LIGHTS];    // rgb = color, w = maxChannel
uniform vec4 uLightAtten[NR_POINT_LIGHTS];    // x = constant, y = linear, z = quadratic, w = portal_idx + 1 (0 = direct)
uniform ivec3 uLightBoxData[NR_POINT_LIGHTS];
uniform int numLights;
uniform sampler2D uAreaLightDataTex;          // 5 x MAX_AREA_LIGHTS (center+portal, halfU+rangeSq, halfV+huLen, normal+hvLen, color+maxC)
uniform ivec3 uAreaLightBoxData[MAX_AREA_LIGHTS];
uniform int numAreaLights;
uniform vec4 uLightPortalCenter[MAX_LIGHT_PORTALS]; // xyz = center, w = bidirectional (0/1)
uniform vec4 uLightPortalRight[MAX_LIGHT_PORTALS];  // xyz = right, w = half_w
uniform vec4 uLightPortalUp[MAX_LIGHT_PORTALS];     // xyz = up, w = half_h
uniform vec4 uLightPortalNormal[MAX_LIGHT_PORTALS]; // xyz = out normal, w = directional_mode (0=point, 1=sun beam)
uniform vec3 fogColor;
uniform float fogStart;
uniform float fogEnd;
uniform vec3 uCamForward;
uniform float uNearClip;
uniform int uNumCamMedia;
uniform vec3 uCamMedMin[MAX_CAM_MEDIA];
uniform vec3 uCamMedMax[MAX_CAM_MEDIA];
uniform vec4 uCamMedColor[MAX_CAM_MEDIA];  // rgb = sRGB color, a = base alpha
uniform vec4 uCamMedParams[MAX_CAM_MEDIA]; // x = density

vec3 hash33(vec3 p3) {{
    p3 = fract(p3 * vec3(0.1031, 0.1030, 0.0973));
    p3 += dot(p3, p3.yxz + 33.33);
    return fract((p3.xxy + p3.yxx) * p3.zyx) - 0.5;
}}

vec3 safeInvDir(vec3 rd) {{
    return 1.0 / (rd + vec3(
        rd.x >= 0.0 ? 1e-9 : -1e-9,
        rd.y >= 0.0 ? 1e-9 : -1e-9,
        rd.z >= 0.0 ? 1e-9 : -1e-9
    ));
}}

bool rayAABBIntersect(vec3 ro, vec3 rd, vec3 invR, vec3 boxMin, vec3 boxMax, out float tEnter, out float tExit) {{
    vec3 tbot = invR * (boxMin - ro);
    vec3 ttop = invR * (boxMax - ro);
    vec3 tmin = min(tbot, ttop);
    vec3 tmax = max(tbot, ttop);
    float t0 = max(tmin.x, max(tmin.y, tmin.z));
    float t1 = min(tmax.x, min(tmax.y, tmax.z));
    
    if (t1 < 0.0 || t1 < t0) return false;
    
    if (t0 < 0.0) {{
        vec3 d_min = ro - boxMin;
        vec3 d_max = boxMax - ro;
        
        float min_x = min(d_min.x, d_max.x);
        float min_y = min(d_min.y, d_max.y);
        float min_z = min(d_min.z, d_max.z);
        
        float closest_dist = min(min_x, min(min_y, min_z));
        
        if (closest_dist < 0.025) {{
            if (closest_dist == min_x) {{
                if ((d_min.x < d_max.x && rd.x < 0.0) || (d_min.x >= d_max.x && rd.x > 0.0)) return false;
            }} else if (closest_dist == min_y) {{
                if ((d_min.y < d_max.y && rd.y < 0.0) || (d_min.y >= d_max.y && rd.y > 0.0)) return false;
            }} else {{
                if ((d_min.z < d_max.z && rd.z < 0.0) || (d_min.z >= d_max.z && rd.z > 0.0)) return false;
            }}
        }}
        
        tEnter = 0.0;
        tExit = t1;
        return true;
    }}
    
    tEnter = t0;
    tExit = t1;
    return true;
}}

bool isInsideAABB(vec3 p, vec3 boxMin, vec3 boxMax) {{
    return (p.x >= boxMin.x && p.x <= boxMax.x &&
            p.y >= boxMin.y && p.y <= boxMax.y &&
            p.z >= boxMin.z && p.z <= boxMax.z);
}}

bool rayAABBExact(vec3 ro, vec3 invR, vec3 boxMin, vec3 boxMax, out float tEnter, out float tExit) {{
    vec3 tbot = invR * (boxMin - ro);
    vec3 ttop = invR * (boxMax - ro);
    vec3 tmin = min(tbot, ttop);
    vec3 tmax = max(tbot, ttop);
    tEnter = max(tmin.x, max(tmin.y, tmin.z));
    tExit  = min(tmax.x, min(tmax.y, tmax.z));
    return (tExit > 0.0 && tEnter <= tExit);
}}

bool rayPolyIntersect(vec3 ro, vec3 rd, vec3 invR, int polyIdx, float pad, out float tEnter, out float tExit) {{
    vec4 b0 = texelFetch(uPolyOccTex, ivec2(0, polyIdx), 0);
    vec4 b1 = texelFetch(uPolyOccTex, ivec2(1, polyIdx), 0);
    float t0, t1;
    if (!rayAABBIntersect(ro, rd, invR, b0.xyz - vec3(pad), b1.xyz + vec3(pad), t0, t1)) {{
        return false;
    }}
    int numPlanes = int(b0.w + 0.5);
    float pEnter = -1e20;
    float pExit = 1e20;
    bool insideAll = true;
    for (int k = 0; k < 28; k++) {{
        if (k >= numPlanes) break;
        vec4 pl = texelFetch(uPolyOccTex, ivec2(3 + k, polyIdx), 0);
        float effD = pl.w + pad;
        float distPlane = dot(pl.xyz, ro) - effD;
        if (distPlane > 0.0) insideAll = false;
        float denom = dot(pl.xyz, rd);
        if (abs(denom) < 1e-8) {{
            if (distPlane > 1e-4) return false;
        }} else {{
            float t = -distPlane / denom;
            if (denom < 0.0) {{
                pEnter = max(pEnter, t);
            }} else {{
                pExit = min(pExit, t);
            }}
            if (pEnter > pExit + 1e-4) return false;
        }}
    }}
    if (pExit < 0.0) return false;
    if (insideAll) {{
        if (pExit < 0.025) return false;
        tEnter = 0.0;
    }} else {{
        tEnter = max(pEnter, 0.0);
    }}
    tExit = pExit;
    return true;
}}

bool isInsidePolyOcc(vec3 p, int polyIdx) {{
    vec4 b0 = texelFetch(uPolyOccTex, ivec2(0, polyIdx), 0);
    vec4 b1 = texelFetch(uPolyOccTex, ivec2(1, polyIdx), 0);
    if (p.x < b0.x - 0.01 || p.x > b1.x + 0.01 ||
        p.y < b0.y - 0.01 || p.y > b1.y + 0.01 ||
        p.z < b0.z - 0.01 || p.z > b1.z + 0.01) {{
        return false;
    }}
    int numPlanes = int(b0.w + 0.5);
    for (int k = 0; k < 28; k++) {{
        if (k >= numPlanes) break;
        vec4 pl = texelFetch(uPolyOccTex, ivec2(3 + k, polyIdx), 0);
        if (dot(pl.xyz, p) > pl.w + 0.01) return false;
    }}
    return true;
}}

// Оптическая фильтрация света сквозь цветной или плотный объект по закону Бугера–Ламберта–Бера
vec3 applyGlassFilter(vec3 lightCol, float opacity, vec3 glassColor, float pathLen) {{
    if (opacity >= 0.98) {{
        return vec3(0.0);
    }}
    if (opacity <= 0.005) {{
        return lightCol;
    }}
    float op = clamp(opacity, 0.0, 0.98);
    float surfTrans = pow(max(1.0 - op, 1e-4), 1.35);
    vec3 gLin = clamp(pow(max(glassColor, vec3(1e-4)), vec3(2.2)), vec3(0.005), vec3(1.0));
    vec3 tintSurf = mix(vec3(1.0), gLin, clamp(op * 1.9, 0.0, 1.0));
    float baseSigma = -log(max(1.0 - op * 0.92, 0.02)) * 1.4;
    vec3 tintSigma = -log(gLin) * (0.45 + op * 2.2);
    vec3 volAtten = exp(-(vec3(baseSigma) + tintSigma) * max(pathLen, 0.0));
    return lightCol * tintSurf * surfTrans * volAtten;
}}

vec2 computeReceiverSlopeUV(mat4 lightMat, vec3 n) {{
    vec3 t1 = (abs(n.y) < 0.9) ? normalize(cross(n, vec3(0.0, 1.0, 0.0))) : normalize(cross(n, vec3(0.0, 0.0, 1.0)));
    vec3 t2 = cross(n, t1);
    vec3 ls_t1 = (lightMat * vec4(t1, 0.0)).xyz * 0.5;
    vec3 ls_t2 = (lightMat * vec4(t2, 0.0)).xyz * 0.5;
    float det = ls_t1.x * ls_t2.y - ls_t1.y * ls_t2.x;
    if (abs(det) < 1e-4) return vec2(0.0);
    return vec2(
        ( ls_t2.y * ls_t1.z - ls_t1.y * ls_t2.z) / det,
        (-ls_t2.x * ls_t1.z + ls_t1.x * ls_t2.z) / det
    );
}}

float ignNoise(vec2 xy) {{
    return fract(52.9829189 * fract(dot(xy, vec2(0.06711056, 0.00583715))));
}}

float sampleCascade0(vec3 p, vec3 n, float ndl) {{
    float texel = uShadowInvSizes.x;
    float texelWorld = (2.0 * uCascadeRadii.x) * texel;
    float soft = clamp(uSunShadowSoftness, 0.0, 1.0);
    float slopeBoost = (uShadowAA == 1) ? mix(1.30, 1.0, smoothstep(0.12, 0.58, ndl)) : 1.0;
    float filterSpan = ((uSunShadowMode <= 1) ? 0.85
        : (uSunShadowMode == 2) ? mix(0.75, 1.75, soft)
        : (uSunShadowMode == 3) ? mix(0.95, 2.45, soft)
        : mix(1.15, 3.25, soft)) * slopeBoost;

    float slope = clamp(sqrt(max(1.0 - ndl * ndl, 0.0)) / max(ndl, 0.04), 0.0, 20.0);
    float biasScale0 = (uShadowBiasScale.x > 0.0001) ? uShadowBiasScale.x : 1.0;
    float bias = 0.000050 * biasScale0 * (0.85 + slope);
    vec3 offP = p + n * (texelWorld * (0.45 + 0.90 * (1.0 - ndl)));
    vec4 ls = uLightSpaceMatrix[0] * vec4(offP, 1.0);
    vec3 proj = ls.xyz / ls.w * 0.5 + 0.5;
    if (proj.x <= 0.002 || proj.x >= 0.998 || proj.y <= 0.002 || proj.y >= 0.998 || proj.z <= 0.0 || proj.z >= 1.0) {{
        return 1.0;
    }}
    float z = proj.z - bias;
    if (uIsReflectionPass >= 1 || (uSunShadowMode <= 1 && uShadowAA == 0)) {{
        return texture(uShadowMap0, vec3(proj.xy, z - 0.00005 * biasScale0 * slope));
    }}

    vec2 raw_dz_duv = computeReceiverSlopeUV(uLightSpaceMatrix[0], n);
    float slopeAtten = smoothstep(0.015, 0.06, ndl);
    vec2 dz_duv = raw_dz_duv * slopeAtten;
    float rawMaxDelta = length(raw_dz_duv) * (texel * filterSpan);
    if (uSunShadowMode <= 1) {{
        float uncomp = min(max(rawMaxDelta - min(rawMaxDelta * slopeAtten, 0.024), 0.0), 0.010);
        float z4 = z - uncomp;
        float a = ignNoise(gl_FragCoord.xy) * 1.5707963;
        float ca = cos(a);
        float sa = sin(a);
        float r = texel * filterSpan;
        float sum = 0.0;
        vec2 o0 = vec2(-0.35 * ca - -0.95 * sa, -0.35 * sa + -0.95 * ca) * r;
        vec2 o1 = vec2( 0.95 * ca - -0.35 * sa,  0.95 * sa + -0.35 * ca) * r;
        vec2 o2 = vec2(-0.95 * ca -  0.35 * sa, -0.95 * sa +  0.35 * ca) * r;
        vec2 o3 = vec2( 0.35 * ca -  0.95 * sa,  0.35 * sa +  0.95 * ca) * r;
        sum += texture(uShadowMap0, vec3(proj.xy + o0, z4 + clamp(dot(dz_duv, o0), -0.024, 0.024)));
        sum += texture(uShadowMap0, vec3(proj.xy + o1, z4 + clamp(dot(dz_duv, o1), -0.024, 0.024)));
        sum += texture(uShadowMap0, vec3(proj.xy + o2, z4 + clamp(dot(dz_duv, o2), -0.024, 0.024)));
        sum += texture(uShadowMap0, vec3(proj.xy + o3, z4 + clamp(dot(dz_duv, o3), -0.024, 0.024)));
        return sum * 0.25;
    }} else if (uSunShadowMode == 2 && uShadowAA == 0) {{
        float uncomp = min(max(rawMaxDelta - min(rawMaxDelta * slopeAtten, 0.024), 0.0), 0.010);
        float z4 = z - uncomp;
        float a = ignNoise(gl_FragCoord.xy) * 1.5707963;
        float ca = cos(a);
        float sa = sin(a);
        float r = texel * filterSpan;
        float sum = 0.0;
        vec2 o0 = vec2(-0.35 * ca - -0.95 * sa, -0.35 * sa + -0.95 * ca) * r;
        vec2 o1 = vec2( 0.95 * ca - -0.35 * sa,  0.95 * sa + -0.35 * ca) * r;
        vec2 o2 = vec2(-0.95 * ca -  0.35 * sa, -0.95 * sa +  0.35 * ca) * r;
        vec2 o3 = vec2( 0.35 * ca -  0.95 * sa,  0.35 * sa +  0.95 * ca) * r;
        sum += texture(uShadowMap0, vec3(proj.xy + o0, z4 + clamp(dot(dz_duv, o0), -0.024, 0.024)));
        sum += texture(uShadowMap0, vec3(proj.xy + o1, z4 + clamp(dot(dz_duv, o1), -0.024, 0.024)));
        sum += texture(uShadowMap0, vec3(proj.xy + o2, z4 + clamp(dot(dz_duv, o2), -0.024, 0.024)));
        sum += texture(uShadowMap0, vec3(proj.xy + o3, z4 + clamp(dot(dz_duv, o3), -0.024, 0.024)));
        return sum * 0.25;
    }} else {{
        float uncomp = min(max(rawMaxDelta - min(rawMaxDelta * slopeAtten, 0.028), 0.0), 0.010);
        float zp = z - uncomp;
        const float GOLDEN_ANGLE = 2.39996323;
        int taps = (uSunShadowMode == 2) ? 8 : (uSunShadowMode == 3) ? ((uShadowAA == 1) ? 12 : 9) : ((ndl < 0.25) ? 16 : 12);
        float rotScale = (taps <= 9) ? 1.5707963 : 1.2566371;
        float rot = ignNoise(gl_FragCoord.xy) * rotScale;
        float rMax = texel * filterSpan;
        float sum = 0.0;
        float wSum = 0.0;
        for (int i = 0; i < 16; i++) {{
            if (i >= taps) break;
            float normR = sqrt((float(i) + 0.5) / float(taps));
            float r = normR * rMax;
            float a = float(i) * GOLDEN_ANGLE + rot;
            vec2 o = vec2(cos(a), sin(a)) * r;
            float w = 1.0 - smoothstep(0.18, 1.05, normR) * 0.65;
            sum += texture(uShadowMap0, vec3(proj.xy + o, zp + clamp(dot(dz_duv, o), -0.028, 0.028))) * w;
            wSum += w;
        }}
        return sum / max(wSum, 0.001);
    }}
}}

float sampleCascade1(vec3 p, vec3 n, float ndl) {{
    float texel = uShadowInvSizes.y;
    float texelWorld = (2.0 * uCascadeRadii.y) * texel;
    float soft = clamp(uSunShadowSoftness, 0.0, 1.0);
    float slopeBoost = (uShadowAA == 1) ? mix(1.22, 1.0, smoothstep(0.12, 0.58, ndl)) : 1.0;
    float filterSpan = ((uSunShadowMode <= 1) ? 0.75
        : (uSunShadowMode == 2) ? mix(0.70, 1.45, soft)
        : mix(0.90, 2.15, soft)) * slopeBoost;

    float slope = clamp(sqrt(max(1.0 - ndl * ndl, 0.0)) / max(ndl, 0.04), 0.0, 20.0);
    float biasScale1 = (uShadowBiasScale.y > 0.0001) ? uShadowBiasScale.y : 1.0;
    float bias = 0.000085 * biasScale1 * (0.85 + slope);
    vec3 offP = p + n * (texelWorld * (0.40 + 0.85 * (1.0 - ndl)));
    vec4 ls = uLightSpaceMatrix[1] * vec4(offP, 1.0);
    vec3 proj = ls.xyz / ls.w * 0.5 + 0.5;
    if (proj.x <= 0.002 || proj.x >= 0.998 || proj.y <= 0.002 || proj.y >= 0.998 || proj.z <= 0.0 || proj.z >= 1.0) {{
        return 1.0;
    }}
    float z = proj.z - bias;
    if (uIsReflectionPass >= 1 || (uSunShadowMode <= 1 && uShadowAA == 0)) {{
        return texture(uShadowMap1, vec3(proj.xy, z - 0.00008 * biasScale1 * slope));
    }}
    vec2 raw_dz_duv = computeReceiverSlopeUV(uLightSpaceMatrix[1], n);
    float slopeAtten = smoothstep(0.015, 0.06, ndl);
    vec2 dz_duv = raw_dz_duv * slopeAtten;
    float rawMaxDelta = length(raw_dz_duv) * (texel * filterSpan);
    if (uSunShadowMode <= 2 && uShadowAA == 0) {{
        float uncomp = min(max(rawMaxDelta - min(rawMaxDelta * slopeAtten, 0.024), 0.0), 0.012);
        float z4 = z - uncomp;
        float a = ignNoise(gl_FragCoord.xy) * 1.5707963;
        float ca = cos(a);
        float sa = sin(a);
        float r = texel * filterSpan;
        float sum = 0.0;
        vec2 o0 = vec2(-0.35 * ca - -0.95 * sa, -0.35 * sa + -0.95 * ca) * r;
        vec2 o1 = vec2( 0.95 * ca - -0.35 * sa,  0.95 * sa + -0.35 * ca) * r;
        vec2 o2 = vec2(-0.95 * ca -  0.35 * sa, -0.95 * sa +  0.35 * ca) * r;
        vec2 o3 = vec2( 0.35 * ca -  0.95 * sa,  0.35 * sa +  0.95 * ca) * r;
        sum += texture(uShadowMap1, vec3(proj.xy + o0, z4 + clamp(dot(dz_duv, o0), -0.024, 0.024)));
        sum += texture(uShadowMap1, vec3(proj.xy + o1, z4 + clamp(dot(dz_duv, o1), -0.024, 0.024)));
        sum += texture(uShadowMap1, vec3(proj.xy + o2, z4 + clamp(dot(dz_duv, o2), -0.024, 0.024)));
        sum += texture(uShadowMap1, vec3(proj.xy + o3, z4 + clamp(dot(dz_duv, o3), -0.024, 0.024)));
        return sum * 0.25;
    }}
    float uncomp = min(max(rawMaxDelta - min(rawMaxDelta * slopeAtten, 0.028), 0.0), 0.012);
    float zp = z - uncomp;
    const float GOLDEN_ANGLE = 2.39996323;
    int taps = (uSunShadowMode <= 2) ? 6 : (uSunShadowMode == 4 && uShadowAA == 1) ? 12 : 9;
    float rot = ignNoise(gl_FragCoord.xy) * 1.5707963;
    float rMax = texel * filterSpan;
    float sum = 0.0;
    float wSum = 0.0;
    for (int i = 0; i < 12; i++) {{
        if (i >= taps) break;
        float normR = sqrt((float(i) + 0.5) / float(taps));
        float r = normR * rMax;
        float a = float(i) * GOLDEN_ANGLE + rot;
        vec2 o = vec2(cos(a), sin(a)) * r;
        float w = 1.0 - smoothstep(0.18, 1.05, normR) * 0.65;
        sum += texture(uShadowMap1, vec3(proj.xy + o, zp + clamp(dot(dz_duv, o), -0.028, 0.028))) * w;
        wSum += w;
    }}
    return sum / max(wSum, 0.001);
}}

float sampleCSM(vec3 p, vec3 n, float ndl, float camDist) {{
    if (uUseShadowMaps == 0 || uSunShadowMode == 0) return 1.0;
    float blendStart = uCascadeRadii.x * 0.78;
    float blendEnd = uCascadeRadii.x * 0.95;
    if (camDist < blendStart) {{
        return sampleCascade0(p, n, ndl);
    }} else if (camDist < blendEnd) {{
        float t = smoothstep(blendStart, blendEnd, camDist);
        return mix(sampleCascade0(p, n, ndl), sampleCascade1(p, n, ndl), t);
    }}
    return sampleCascade1(p, n, ndl);
}}

float sampleAtlasShadow(
    vec3 p,
    vec3 n,
    float ndl,
    mat4 lightMat,
    vec2 tileOrigin,
    vec2 tileScale,
    float tilePx,
    float rawBiasScale
) {{
    float uvPerMeter = 0.5 * length(vec3(lightMat[0].x, lightMat[1].x, lightMat[2].x));
    float tileTexel = 1.0 / max(tilePx, 1.0);
    float tileTexelWorld = 1.0 / max(uvPerMeter * tilePx, 0.1);
    float texelWorld0 = (uMainShadowTexelWorld > 0.0001)
        ? uMainShadowTexelWorld
        : ((2.0 * uCascadeRadii.x) * uShadowInvSizes.x);

    float normPush = max(tileTexelWorld, texelWorld0 * 0.5) * (0.45 + 0.90 * (1.0 - ndl));
    vec4 ls = lightMat * vec4(p + n * normPush, 1.0);
    vec3 proj = ls.xyz / ls.w * 0.5 + 0.5;
    if (proj.x <= 0.003 || proj.x >= 0.997 || proj.y <= 0.003 || proj.y >= 0.997 || proj.z <= 0.0 || proj.z >= 1.0) {{
        return 1.0;
    }}

    float soft = clamp(uSunShadowSoftness, 0.0, 1.0);
    float slopeBoost = (uShadowAA == 1) ? mix(1.30, 1.0, smoothstep(0.12, 0.58, ndl)) : 1.0;
    float filterSpan = ((uSunShadowMode <= 1) ? 0.85
        : (uSunShadowMode == 2) ? mix(0.75, 1.75, soft)
        : (uSunShadowMode == 3) ? mix(0.95, 2.45, soft)
        : mix(1.15, 3.25, soft)) * slopeBoost;

    float slope = clamp(sqrt(max(1.0 - ndl * ndl, 0.0)) / max(ndl, 0.04), 0.0, 20.0);
    float bias = 0.000050 * rawBiasScale * (0.85 + slope);
    float z = proj.z - bias;

    float halfTilePx = 0.5 * tileTexel;
    vec2 cMin = vec2(halfTilePx);
    vec2 cMax = vec2(1.0 - halfTilePx);

    if (uIsReflectionPass >= 1 || (uSunShadowMode <= 1 && uShadowAA == 0)) {{
        vec2 cUV = tileOrigin + clamp(proj.xy, cMin, cMax) * tileScale;
        return texture(uPortalSrcShadowMap, vec3(cUV, z - 0.00005 * rawBiasScale * slope));
    }}

    float rWorld = texelWorld0 * filterSpan;
    float rMax = clamp(rWorld * uvPerMeter, 0.70 * tileTexel, 8.0 * tileTexel);
    vec2 raw_dz_duv = computeReceiverSlopeUV(lightMat, n);
    float slopeAtten = smoothstep(0.015, 0.06, ndl);
    vec2 dz_duv = raw_dz_duv * slopeAtten;
    float rawMaxDelta = length(raw_dz_duv) * rMax;

    if (uSunShadowMode <= 1 || (uSunShadowMode == 2 && uShadowAA == 0)) {{
        float uncomp = min(max(rawMaxDelta - min(rawMaxDelta * slopeAtten, 0.024), 0.0), 0.010);
        float z4 = z - uncomp;
        float a = ignNoise(gl_FragCoord.xy) * 1.5707963;
        float ca = cos(a);
        float sa = sin(a);
        float sum = 0.0;
        vec2 o0 = vec2(-0.35 * ca - -0.95 * sa, -0.35 * sa + -0.95 * ca) * rMax;
        vec2 o1 = vec2( 0.95 * ca - -0.35 * sa,  0.95 * sa + -0.35 * ca) * rMax;
        vec2 o2 = vec2(-0.95 * ca -  0.35 * sa, -0.95 * sa +  0.35 * ca) * rMax;
        vec2 o3 = vec2( 0.35 * ca -  0.95 * sa,  0.35 * sa +  0.95 * ca) * rMax;
        sum += texture(uPortalSrcShadowMap, vec3(tileOrigin + clamp(proj.xy + o0, cMin, cMax) * tileScale, z4 + clamp(dot(dz_duv, o0), -0.024, 0.024)));
        sum += texture(uPortalSrcShadowMap, vec3(tileOrigin + clamp(proj.xy + o1, cMin, cMax) * tileScale, z4 + clamp(dot(dz_duv, o1), -0.024, 0.024)));
        sum += texture(uPortalSrcShadowMap, vec3(tileOrigin + clamp(proj.xy + o2, cMin, cMax) * tileScale, z4 + clamp(dot(dz_duv, o2), -0.024, 0.024)));
        sum += texture(uPortalSrcShadowMap, vec3(tileOrigin + clamp(proj.xy + o3, cMin, cMax) * tileScale, z4 + clamp(dot(dz_duv, o3), -0.024, 0.024)));
        return sum * 0.25;
    }}

    float uncomp = min(max(rawMaxDelta - min(rawMaxDelta * slopeAtten, 0.028), 0.0), 0.010);
    float zp = z - uncomp;
    const float GOLDEN_ANGLE = 2.39996323;
    int taps = (uSunShadowMode == 2) ? 8 : (uSunShadowMode == 3) ? ((uShadowAA == 1) ? 12 : 9) : ((ndl < 0.25) ? 16 : 12);
    float rotScale = (taps <= 9) ? 1.5707963 : 1.2566371;
    float rot = ignNoise(gl_FragCoord.xy) * rotScale;
    float sum = 0.0;
    float wSum = 0.0;
    for (int i = 0; i < 16; i++) {{
        if (i >= taps) break;
        float normR = sqrt((float(i) + 0.5) / float(taps));
        float r = normR * rMax;
        float a = float(i) * GOLDEN_ANGLE + rot;
        vec2 o = vec2(cos(a), sin(a)) * r;
        vec2 tUV = tileOrigin + clamp(proj.xy + o, cMin, cMax) * tileScale;
        float w = 1.0 - smoothstep(0.18, 1.05, normR) * 0.65;
        sum += texture(uPortalSrcShadowMap, vec3(tUV, zp + clamp(dot(dz_duv, o), -0.028, 0.028))) * w;
        wSum += w;
    }}
    return sum / max(wSum, 0.001);
}}

vec3 sampleGlassCascade(
    vec3 p,
    vec3 n,
    float ndl,
    mat4 lightMat,
    float radius,
    float invTileSz,
    float biasScale,
    float xOffsetAtlas,
    out bool inBounds
) {{
    inBounds = false;
    float gTexel = invTileSz;
    float gTexelWorld = (2.0 * radius) * gTexel;
    float gSlope = clamp(sqrt(max(1.0 - ndl * ndl, 0.0)) / max(ndl, 0.08), 0.0, 10.0);
    float gBias = 0.000045 * max(biasScale, 0.0001) * (0.5 + gSlope);
    vec4 ls = lightMat * vec4(p + n * (gTexelWorld * (0.45 + 0.55 * (1.0 - ndl))), 1.0);
    vec3 proj = ls.xyz / ls.w * 0.5 + 0.5;
    if (proj.x <= 0.003 || proj.x >= 0.997 || proj.y <= 0.003 || proj.y >= 0.997 || proj.z <= 0.0 || proj.z >= 1.0) {{
        return vec3(1.0);
    }}
    inBounds = true;
    float slopeAtten = smoothstep(0.015, 0.06, ndl);
    vec2 dz_duv_g = computeReceiverSlopeUV(lightMat, n) * slopeAtten;
    float gSoft = clamp(uSunShadowSoftness, 0.0, 1.0);
    float halfPx = 0.5 * gTexel;
    vec2 cMin = vec2(halfPx);
    vec2 cMax = vec2(1.0 - halfPx);
    if (uGlassQuality == 1 || uIsReflectionPass == 1) {{
        float r = gTexel * mix(0.65, 1.45, gSoft);
        vec2 gOffs[4] = vec2[4](
            vec2(-0.35, -0.95) * r,
            vec2( 0.95, -0.35) * r,
            vec2(-0.95,  0.35) * r,
            vec2( 0.35,  0.95) * r
        );
        vec3 glassAcc = vec3(0.0);
        for (int gi = 0; gi < 4; gi++) {{
            vec2 o = gOffs[gi];
            vec2 tileUV = clamp(proj.xy + o, cMin, cMax);
            vec2 suv = vec2(xOffsetAtlas + tileUV.x * 0.5, tileUV.y);
            float gDepth = texture(uGlassDepthMap, suv).r;
            float gz = proj.z - gBias + clamp(dot(dz_duv_g, o), -0.004, 0.004);
            vec3 gCol = texture(uGlassShadowMap, suv).rgb;
            glassAcc += (gDepth < 0.998 && gz > gDepth) ? gCol : vec3(1.0);
        }}
        return glassAcc * 0.25;
    }}
    float rMax = gTexel * mix(0.95, 2.85, gSoft);
    vec2 probeOffs[4] = vec2[4](
        vec2(-0.35, -0.95) * rMax,
        vec2( 0.95, -0.35) * rMax,
        vec2(-0.95,  0.35) * rMax,
        vec2( 0.35,  0.95) * rMax
    );
    bool anyGlass = false;
    vec2 cUV = vec2(xOffsetAtlas + clamp(proj.x, halfPx, 1.0 - halfPx) * 0.5, clamp(proj.y, halfPx, 1.0 - halfPx));
    float gDepthC = texture(uGlassDepthMap, cUV).r;
    if (gDepthC < 0.998 && (proj.z - gBias) > gDepthC) {{
        anyGlass = true;
    }} else {{
        for (int pi = 0; pi < 4; pi++) {{
            vec2 tileUV = clamp(proj.xy + probeOffs[pi], cMin, cMax);
            vec2 suv = vec2(xOffsetAtlas + tileUV.x * 0.5, tileUV.y);
            float gd = texture(uGlassDepthMap, suv).r;
            if (gd < 0.998 && (proj.z - gBias + clamp(dot(dz_duv_g, probeOffs[pi]), -0.005, 0.005)) > gd) {{
                anyGlass = true;
                break;
            }}
        }}
    }}
    if (!anyGlass) {{
        return vec3(1.0);
    }}
    const float GOLDEN_ANGLE = 2.39996323;
    float rot = ignNoise(gl_FragCoord.xy) * 0.62831853;
    vec3 glassAcc = vec3(0.0);
    for (int gi = 0; gi < 16; gi++) {{
        float r = sqrt((float(gi) + 0.5) / 16.0) * rMax;
        float a = float(gi) * GOLDEN_ANGLE + rot;
        vec2 o = vec2(cos(a), sin(a)) * r;
        vec2 tileUV = clamp(proj.xy + o, cMin, cMax);
        vec2 suv = vec2(xOffsetAtlas + tileUV.x * 0.5, tileUV.y);
        float gDepth = texture(uGlassDepthMap, suv).r;
        float gz = proj.z - gBias + clamp(dot(dz_duv_g, o), -0.005, 0.005);
        vec3 gCol = texture(uGlassShadowMap, suv).rgb;
        glassAcc += (gDepth < 0.998 && gz > gDepth) ? gCol : vec3(1.0);
    }}
    return glassAcc * (1.0 / 16.0);
}}

vec3 computeAtmosphereSky(vec3 rd) {{
    float up = clamp(rd.y, -1.0, 1.0);
    vec3 horizonLin = pow(max(fogColor, vec3(0.001)), vec3(2.2));
    vec3 sd = (dot(uSkySunDir, uSkySunDir) > 1e-8) ? normalize(uSkySunDir) : vec3(0.0, 1.0, 0.0);
    float dayness = clamp(sd.y * 2.5 + 0.35, 0.0, 1.0);
    vec3 zenithLin = mix(vec3(0.004, 0.006, 0.022), vec3(0.055, 0.21, 0.62), dayness);
    vec3 groundLin = horizonLin * 0.42;

    vec3 skyCol = (up >= 0.0)
        ? mix(horizonLin, zenithLin, (up > 1e-5) ? pow(up, 0.52) : 0.0)
        : mix(horizonLin, groundLin, (-up > 1e-5) ? pow(-up, 0.65) : 0.0);

    vec3 sunLin = pow(max(sunColor, vec3(0.001)), vec3(2.2));
    float sunDot = max(dot(rd, sd), 0.0);
    float sunHalo = (sunDot > 1e-4) ? (pow(sunDot, 12.0) * 0.32 + pow(sunDot, 96.0) * 0.85) : 0.0;
    float horPow = (1.0 - abs(up) > 1e-4) ? pow(1.0 - abs(up), 5.0) : 0.0;
    float sunRiseGlow = horPow * ((sunDot > 1e-4) ? pow(sunDot, 3.0) : 0.0) * 0.28 * dayness;
    float moonDot = max(dot(rd, -sd), 0.0);
    float nightFactor = clamp(-sd.y * 3.0, 0.0, 1.0);
    float moonHalo = (moonDot > 1e-4) ? (pow(moonDot, 16.0) * 0.14 * nightFactor) : 0.0;

    skyCol += sunLin * (sunHalo * max(lightIntensity, 0.15) + sunRiseGlow);
    skyCol += vec3(0.18, 0.24, 0.45) * moonHalo;
    return skyCol;
}}

float edgeFormFactor(vec3 a, vec3 b, vec3 n) {{
    vec3 cr = cross(a, b);
    float clen = length(cr);
    if (clen <= 1e-7) return 0.0;
    float theta = atan(clen, dot(a, b));
    return dot(cr, n) * (theta / clen);
}}

float rectFormFactor(vec3 p, vec3 n, vec3 c0, vec3 c1, vec3 c2, vec3 c3) {{
    float d0 = dot(c0 - p, n);
    float d1 = dot(c1 - p, n);
    float d2 = dot(c2 - p, n);
    float d3 = dot(c3 - p, n);
    if (d0 <= 1e-5 && d1 <= 1e-5 && d2 <= 1e-5 && d3 <= 1e-5) {{
        return 0.0;
    }}

    if (d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0) {{
        vec3 v0 = c0 - p;
        vec3 v1 = c1 - p;
        vec3 v2 = c2 - p;
        vec3 v3 = c3 - p;
        vec3 a0 = v0 * inversesqrt(max(dot(v0, v0), 1e-8));
        vec3 a1 = v1 * inversesqrt(max(dot(v1, v1), 1e-8));
        vec3 a2 = v2 * inversesqrt(max(dot(v2, v2), 1e-8));
        vec3 a3 = v3 * inversesqrt(max(dot(v3, v3), 1e-8));
        float sum = edgeFormFactor(a0, a1, n)
                  + edgeFormFactor(a1, a2, n)
                  + edgeFormFactor(a2, a3, n)
                  + edgeFormFactor(a3, a0, n);
        return clamp(abs(sum) * 0.15915494, 0.0, 1.0);
    }}

    vec3 src[4] = vec3[4](c0, c1, c2, c3);
    float sd[4] = float[4](d0, d1, d2, d3);
    vec3 poly[5];
    int len = 0;
    for (int k = 0; k < 4; k++) {{
        int kn = (k == 3) ? 0 : (k + 1);
        float da = sd[k];
        float db = sd[kn];
        vec3 va = src[k];
        vec3 vb = src[kn];
        if (da >= 0.0 && len < 5) {{
            poly[len] = va;
            len++;
        }}
        if ((da >= 0.0) != (db >= 0.0) && len < 5) {{
            float denom = da - db;
            if (abs(denom) > 1e-7) {{
                float t = clamp(da / denom, 0.0, 1.0);
                poly[len] = va + (vb - va) * t;
                len++;
            }}
        }}
    }}
    if (len < 3) return 0.0;

    vec3 dirs[5];
    for (int i = 0; i < 5; i++) {{
        if (i >= len) break;
        vec3 v = poly[i] - p;
        dirs[i] = v * inversesqrt(max(dot(v, v), 1e-8));
    }}
    float sum = 0.0;
    for (int i = 0; i < 5; i++) {{
        if (i >= len) break;
        int inext = (i + 1 == len) ? 0 : (i + 1);
        sum += edgeFormFactor(dirs[i], dirs[inext], n);
    }}
    return clamp(abs(sum) * 0.15915494, 0.0, 1.0);
}}

vec3 tracePointLightOcclusion(
    vec3 ro_point,
    vec3 lightDir,
    vec3 segEndPos,
    float maxOccDist,
    ivec3 lbData,
    bool skipEndInside,
    vec3 rawFragPos,
    vec3 surfNorm,
    bool hasPortalSkip,
    vec3 portalSkipCenter
) {{
    vec3 vis = vec3(1.0);
    vec3 pad = vec3(0.01);
    int boxCount = lbData.x & 255;
    if (uNumBoxes > 0 && boxCount > 0 && maxOccDist > 0.01 && uMaxDynOccluders > 0) {{
        vec3 rd_point = lightDir;
        vec3 invR_point = safeInvDir(rd_point);
        vec3 segMin = min(ro_point, segEndPos) - pad;
        vec3 segMax = max(ro_point, segEndPos) + pad;
        int mLim = min(boxCount, min(uMaxDynOccluders, 11));
        for (int m = 0; m < mLim; m++) {{
            int b = 0;
            if (m == 0) b = (lbData.x >> 8) & 63;
            else if (m == 1) b = (lbData.x >> 16) & 63;
            else if (m == 2) b = (lbData.x >> 24) & 63;
            else if (m == 3) b = lbData.y & 63;
            else if (m == 4) b = (lbData.y >> 8) & 63;
            else if (m == 5) b = (lbData.y >> 16) & 63;
            else if (m == 6) b = (lbData.y >> 24) & 63;
            else if (m == 7) b = lbData.z & 63;
            else if (m == 8) b = (lbData.z >> 8) & 63;
            else if (m == 9) b = (lbData.z >> 16) & 63;
            else b = (lbData.z >> 24) & 63;
            if (b >= uNumBoxes) continue;
            if (uBoxColor[b].a > 1.5) {{
                if (hasPortalSkip) {{
                    vec3 boxC = (uBoxMin[b] + uBoxMax[b]) * 0.5;
                    vec3 dSkip = boxC - portalSkipCenter;
                    if (dot(dSkip, dSkip) < 0.01) continue;
                }}
                vec3 ro_portal = rawFragPos + surfNorm * 0.001;
                vec3 pTo = segEndPos - ro_portal;
                float pDist = length(pTo);
                if (pDist > 0.005) {{
                    vec3 pRd = pTo / pDist;
                    vec3 pInvR = safeInvDir(pRd);
                    float ptEn, ptEx;
                    if (rayAABBExact(ro_portal, pInvR, uBoxMin[b] - vec3(0.004), uBoxMax[b] + vec3(0.004), ptEn, ptEx)) {{
                        if (ptEx > 0.0005 && ptEn < pDist - 0.005) {{
                            return vec3(0.0);
                        }}
                    }}
                }}
                continue;
            }}
            if (uBoxMax[b].x < segMin.x || uBoxMin[b].x > segMax.x ||
                uBoxMax[b].y < segMin.y || uBoxMin[b].y > segMax.y ||
                uBoxMax[b].z < segMin.z || uBoxMin[b].z > segMax.z) {{
                continue;
            }}
            vec3 bMin = uBoxMin[b] - vec3(0.004);
            vec3 bMax = uBoxMax[b] + vec3(0.004);
            float tEnter, tExit;
            if (rayAABBIntersect(ro_point, rd_point, invR_point, bMin, bMax, tEnter, tExit)) {{
                if (tEnter < maxOccDist - 0.02) {{
                    float clampedExit = min(tExit, maxOccDist - 0.015);
                    float pathLen = max(0.0, clampedExit - tEnter);
                    vis = applyGlassFilter(vis, uBoxColor[b].a, uBoxColor[b].rgb, pathLen);
                    if (dot(vis, vis) < 0.00001) {{
                        return vec3(0.0);
                    }}
                }}
            }}
        }}
    }}

    if (uNumRotBoxes > 0 && maxOccDist > 0.01 && uMaxDynOccluders > 0 && dot(vis, vis) >= 0.00001) {{
        for (int r = 0; r < uNumRotBoxes; r++) {{
            if (uRotBoxColor[r].a > 1.5) {{
                if (hasPortalSkip) {{
                    vec3 lSkip = (uRotBoxInv[r] * vec4(portalSkipCenter, 1.0)).xyz;
                    if (dot(lSkip, lSkip) < 0.01) continue;
                }}
                vec3 ro_portal = rawFragPos + surfNorm * 0.001;
                vec3 lp_ro = (uRotBoxInv[r] * vec4(ro_portal, 1.0)).xyz;
                vec3 lp_end = (uRotBoxInv[r] * vec4(segEndPos, 1.0)).xyz;
                vec3 lp_to = lp_end - lp_ro;
                float lp_dist = length(lp_to);
                if (lp_dist > 0.005) {{
                    vec3 lp_rd = lp_to / lp_dist;
                    vec3 lp_invR = safeInvDir(lp_rd);
                    float ptEn, ptEx;
                    if (rayAABBExact(lp_ro, lp_invR, uRotBoxMin[r] - vec3(0.004), uRotBoxMax[r] + vec3(0.004), ptEn, ptEx)) {{
                        if (ptEx > 0.0005 && ptEn < lp_dist - 0.005) {{
                            return vec3(0.0);
                        }}
                    }}
                }}
                continue;
            }}
            vec3 l_ro = (uRotBoxInv[r] * vec4(ro_point, 1.0)).xyz;
            vec3 l_lp = (uRotBoxInv[r] * vec4(segEndPos, 1.0)).xyz;
            if (skipEndInside &&
                l_lp.x >= uRotBoxMin[r].x - 0.01 && l_lp.x <= uRotBoxMax[r].x + 0.01 &&
                l_lp.y >= uRotBoxMin[r].y - 0.01 && l_lp.y <= uRotBoxMax[r].y + 0.01 &&
                l_lp.z >= uRotBoxMin[r].z - 0.01 && l_lp.z <= uRotBoxMax[r].z + 0.01) {{
                continue;
            }}
            vec3 l_to = l_lp - l_ro;
            float l_dist = length(l_to);
            if (l_dist < 0.02) continue;
            vec3 l_rd = l_to / l_dist;
            vec3 l_invR = safeInvDir(l_rd);
            vec3 bMin = uRotBoxMin[r] - vec3(0.004);
            vec3 bMax = uRotBoxMax[r] + vec3(0.004);
            float tEnter, tExit;
            if (rayAABBIntersect(l_ro, l_rd, l_invR, bMin, bMax, tEnter, tExit)) {{
                if (tEnter < l_dist - 0.02) {{
                    float clampedExit = min(tExit, l_dist - 0.015);
                    float pathLen = max(0.0, clampedExit - tEnter);
                    vis = applyGlassFilter(vis, uRotBoxColor[r].a, uRotBoxColor[r].rgb, pathLen);
                    if (dot(vis, vis) < 0.00001) {{
                        return vec3(0.0);
                    }}
                }}
            }}
        }}
    }}

    if (uNumPolyBoxes > 0 && maxOccDist > 0.01 && uMaxDynOccluders > 0 && dot(vis, vis) >= 0.00001) {{
        vec3 invR_poly = safeInvDir(lightDir);
        vec3 segMinP = min(ro_point, segEndPos) - pad;
        vec3 segMaxP = max(ro_point, segEndPos) + pad;
        for (int p = 0; p < uNumPolyBoxes; p++) {{
            vec4 b0 = texelFetch(uPolyOccTex, ivec2(0, p), 0);
            vec4 b1 = texelFetch(uPolyOccTex, ivec2(1, p), 0);
            if (b1.x < segMinP.x || b0.x > segMaxP.x ||
                b1.y < segMinP.y || b0.y > segMaxP.y ||
                b1.z < segMinP.z || b0.z > segMaxP.z) {{
                continue;
            }}
            if (skipEndInside && isInsidePolyOcc(segEndPos, p)) {{
                continue;
            }}
            float tEnter, tExit;
            if (rayPolyIntersect(ro_point, lightDir, invR_poly, p, 0.004, tEnter, tExit)) {{
                if (tEnter < maxOccDist - 0.02) {{
                    float clampedExit = min(tExit, maxOccDist - 0.015);
                    float pathLen = max(0.0, clampedExit - tEnter);
                    vec4 pCol = texelFetch(uPolyOccTex, ivec2(2, p), 0);
                    vis = applyGlassFilter(vis, pCol.a, pCol.rgb, pathLen);
                    if (dot(vis, vis) < 0.00001) {{
                        return vec3(0.0);
                    }}
                }}
            }}
        }}
    }}
    if (uNumMixedBoxes > 0 && maxOccDist > 0.01 && dot(vis, vis) >= 0.00001) {{
        vec3 segMinM = min(ro_point, segEndPos) - pad;
        vec3 segMaxM = max(ro_point, segEndPos) + pad;
        for (int m = 0; m < 16; m++) {{
            if (m >= uNumMixedBoxes) break;
            int row = {max_poly_occluders} + m;
            vec4 b0 = texelFetch(uPolyOccTex, ivec2(0, row), 0);
            vec4 b1 = texelFetch(uPolyOccTex, ivec2(1, row), 0);
            if (b1.x < segMinM.x || b0.x > segMaxM.x ||
                b1.y < segMinM.y || b0.y > segMaxM.y ||
                b1.z < segMinM.z || b0.z > segMaxM.z) {{
                continue;
            }}
            vec4 b2 = texelFetch(uPolyOccTex, ivec2(2, row), 0);
            vec4 m0 = texelFetch(uPolyOccTex, ivec2(3, row), 0);
            vec4 m1 = texelFetch(uPolyOccTex, ivec2(4, row), 0);
            vec4 m2 = texelFetch(uPolyOccTex, ivec2(5, row), 0);
            vec3 l_ro = vec3(dot(m0.xyz, ro_point) + m0.w, dot(m1.xyz, ro_point) + m1.w, dot(m2.xyz, ro_point) + m2.w);
            vec3 l_end = vec3(dot(m0.xyz, segEndPos) + m0.w, dot(m1.xyz, segEndPos) + m1.w, dot(m2.xyz, segEndPos) + m2.w);
            vec3 l_to = l_end - l_ro;
            float l_dist = length(l_to);
            if (l_dist < 0.02) continue;
            vec3 l_rd = l_to / l_dist;
            vec3 l_inv = safeInvDir(l_rd);
            int numPlanes = int(b0.w + 0.5);

            if (numPlanes == 0) {{
                vec3 h = b2.xyz;
                if (skipEndInside && abs(l_end.x) <= h.x + 0.01 && abs(l_end.y) <= h.y + 0.01 && abs(l_end.z) <= h.z + 0.01) {{
                    continue;
                }}
                vec3 tbot = l_inv * (-h - vec3(0.003) - l_ro);
                vec3 ttop = l_inv * ( h + vec3(0.003) - l_ro);
                vec3 tmin = min(tbot, ttop);
                vec3 tmax = max(tbot, ttop);
                float tEn = max(tmin.x, max(tmin.y, tmin.z));
                float tEx = min(tmax.x, min(tmax.y, tmax.z));
                if (tEx > 0.0 && tEn <= tEx && tEn < l_dist - 0.02) {{
                    float tSample = (tEn > 0.001) ? tEn : tEx;
                    vec3 l_hit = l_ro + l_rd * tSample;
                    vec3 rn = abs(l_hit) / max(h, vec3(1e-4));
                    int fi = (rn.x >= rn.y && rn.x >= rn.z) ? ((l_hit.x >= 0.0) ? 0 : 1)
                           : (rn.y >= rn.x && rn.y >= rn.z) ? ((l_hit.y >= 0.0) ? 2 : 3)
                           : ((l_hit.z >= 0.0) ? 4 : 5);
                    vec4 fcol = texelFetch(uPolyOccTex, ivec2(6 + fi, row), 0);
                    float pathLen = max(0.0, min(tEx, l_dist - 0.015) - max(tEn, 0.0));
                    vis = applyGlassFilter(vis, fcol.a * b2.w, fcol.rgb, pathLen);
                    if (dot(vis, vis) < 0.00001) return vec3(0.0);
                }}
            }} else {{
                float pEn = -1e20;
                float pEx = 1e20;
                int enFace = 0;
                int exFace = 0;
                bool validP = true;
                for (int k = 0; k < 20; k++) {{
                    if (k >= numPlanes) break;
                    vec4 pl = texelFetch(uPolyOccTex, ivec2(6 + k, row), 0);
                    float distPl = dot(pl.xyz, l_ro) - (pl.w + 0.003);
                    float den = dot(pl.xyz, l_rd);
                    if (abs(den) < 1e-8) {{
                        if (distPl > 1e-4) {{ validP = false; break; }}
                    }} else {{
                        float t = -distPl / den;
                        if (den < 0.0) {{
                            if (t > pEn) {{ pEn = t; enFace = k; }}
                        }} else {{
                            if (t < pEx) {{ pEx = t; exFace = k; }}
                        }}
                        if (pEn > pEx + 1e-4) {{ validP = false; break; }}
                    }}
                }}
                if (validP && pEx > 0.0 && pEn < l_dist - 0.02) {{
                    int fi = (pEn > 0.001) ? enFace : exFace;
                    vec4 fcol = texelFetch(uPolyOccTex, ivec2(26 + fi, row), 0);
                    float pathLen = max(0.0, min(pEx, l_dist - 0.015) - max(pEn, 0.0));
                    vis = applyGlassFilter(vis, fcol.a * b2.w, fcol.rgb, pathLen);
                    if (dot(vis, vis) < 0.00001) return vec3(0.0);
                }}
            }}
        }}
    }}
    return vis;
}}

void evaluateMixedObjectsShadow(
    vec3 fragPos,
    vec3 surfNorm,
    vec3 viewPosW,
    vec3 rayViewDir,
    float camDist,
    vec3 sunDirNorm,
    inout float sunVis,
    inout vec3 currentSunColor,
    inout vec3 currentAmbientColor
) {{
    if (uNumMixedBoxes <= 0) return;
    vec3 roSun = fragPos + surfNorm * 0.006;
    for (int m = 0; m < 16; m++) {{
        if (m >= uNumMixedBoxes) break;
        int row = {max_poly_occluders} + m;
        vec4 b0 = texelFetch(uPolyOccTex, ivec2(0, row), 0);
        vec4 b1 = texelFetch(uPolyOccTex, ivec2(1, row), 0);
        vec4 b2 = texelFetch(uPolyOccTex, ivec2(2, row), 0);
        vec4 m0 = texelFetch(uPolyOccTex, ivec2(3, row), 0);
        vec4 m1 = texelFetch(uPolyOccTex, ivec2(4, row), 0);
        vec4 m2 = texelFetch(uPolyOccTex, ivec2(5, row), 0);
        int numPlanes = int(b0.w + 0.5);

        vec3 l_roS = vec3(dot(m0.xyz, roSun) + m0.w, dot(m1.xyz, roSun) + m1.w, dot(m2.xyz, roSun) + m2.w);
        vec3 l_rdS = normalize(vec3(dot(m0.xyz, sunDirNorm), dot(m1.xyz, sunDirNorm), dot(m2.xyz, sunDirNorm)));
        vec3 l_invS = safeInvDir(l_rdS);

        bool sunHit = false;
        vec4 sunFaceCol = vec4(1.0);
        float sunPath = 0.0;

        if (numPlanes == 0) {{
            vec3 h = b2.xyz;
            vec3 tbot = l_invS * (-h - l_roS);
            vec3 ttop = l_invS * ( h - l_roS);
            vec3 tmin = min(tbot, ttop);
            vec3 tmax = max(tbot, ttop);
            float tEn = max(tmin.x, max(tmin.y, tmin.z));
            float tEx = min(tmax.x, min(tmax.y, tmax.z));
            if (tEx > 0.002 && tEn <= tEx && (tEn > 0.001 || tEx > 0.02)) {{
                float tSample = (tEn > 0.001) ? tEn : tEx;
                vec3 l_hit = l_roS + l_rdS * tSample;
                vec3 rn = abs(l_hit) / max(h, vec3(1e-4));
                int fi = (rn.x >= rn.y && rn.x >= rn.z) ? ((l_hit.x >= 0.0) ? 0 : 1)
                       : (rn.y >= rn.x && rn.y >= rn.z) ? ((l_hit.y >= 0.0) ? 2 : 3)
                       : ((l_hit.z >= 0.0) ? 4 : 5);
                sunFaceCol = texelFetch(uPolyOccTex, ivec2(6 + fi, row), 0);
                sunPath = max(0.0, tEx - max(tEn, 0.0));
                sunHit = true;
            }}
        }} else {{
            float pEn = -1e20;
            float pEx = 1e20;
            int enFace = 0;
            int exFace = 0;
            bool validP = true;
            for (int k = 0; k < 20; k++) {{
                if (k >= numPlanes) break;
                vec4 pl = texelFetch(uPolyOccTex, ivec2(6 + k, row), 0);
                float distPl = dot(pl.xyz, l_roS) - pl.w;
                float den = dot(pl.xyz, l_rdS);
                if (abs(den) < 1e-8) {{
                    if (distPl > 1e-4) {{ validP = false; break; }}
                }} else {{
                    float t = -distPl / den;
                    if (den < 0.0) {{
                        if (t > pEn) {{ pEn = t; enFace = k; }}
                    }} else {{
                        if (t < pEx) {{ pEx = t; exFace = k; }}
                    }}
                    if (pEn > pEx + 1e-4) {{ validP = false; break; }}
                }}
            }}
            if (validP && pEx > 0.002 && (pEn > 0.001 || pEx > 0.02)) {{
                int fi = (pEn > 0.001) ? enFace : exFace;
                sunFaceCol = texelFetch(uPolyOccTex, ivec2(26 + fi, row), 0);
                sunPath = max(0.0, pEx - max(pEn, 0.0));
                sunHit = true;
            }}
        }}

        if (!sunHit) continue;

        bool viewedThroughTrans = false;
        vec4 viewFaceCol = vec4(1.0);
        vec3 l_roV = vec3(dot(m0.xyz, viewPosW) + m0.w, dot(m1.xyz, viewPosW) + m1.w, dot(m2.xyz, viewPosW) + m2.w);
        vec3 l_rdV = normalize(vec3(dot(m0.xyz, rayViewDir), dot(m1.xyz, rayViewDir), dot(m2.xyz, rayViewDir)));
        vec3 l_invV = safeInvDir(l_rdV);

        if (numPlanes == 0) {{
            vec3 h = b2.xyz;
            vec3 tbot = l_invV * (-h - l_roV);
            vec3 ttop = l_invV * ( h - l_roV);
            vec3 tmin = min(tbot, ttop);
            vec3 tmax = max(tbot, ttop);
            float tEnV = max(tmin.x, max(tmin.y, tmin.z));
            float tExV = min(tmax.x, min(tmax.y, tmax.z));
            if (tExV > 0.001 && tEnV <= tExV && tEnV < camDist - 0.002) {{
                float tSampleV = (tEnV > 0.001) ? tEnV : tExV;
                vec3 l_hitV = l_roV + l_rdV * tSampleV;
                vec3 rn = abs(l_hitV) / max(h, vec3(1e-4));
                int fiV = (rn.x >= rn.y && rn.x >= rn.z) ? ((l_hitV.x >= 0.0) ? 0 : 1)
                        : (rn.y >= rn.x && rn.y >= rn.z) ? ((l_hitV.y >= 0.0) ? 2 : 3)
                        : ((l_hitV.z >= 0.0) ? 4 : 5);
                viewFaceCol = texelFetch(uPolyOccTex, ivec2(6 + fiV, row), 0);
                if (viewFaceCol.a < 0.98) {{
                    viewedThroughTrans = true;
                }}
            }}
        }} else {{
            float pEnV = -1e20;
            float pExV = 1e20;
            int enFaceV = 0;
            int exFaceV = 0;
            bool validPV = true;
            for (int k = 0; k < 20; k++) {{
                if (k >= numPlanes) break;
                vec4 pl = texelFetch(uPolyOccTex, ivec2(6 + k, row), 0);
                float distPl = dot(pl.xyz, l_roV) - pl.w;
                float den = dot(pl.xyz, l_rdV);
                if (abs(den) < 1e-8) {{
                    if (distPl > 1e-4) {{ validPV = false; break; }}
                }} else {{
                    float t = -distPl / den;
                    if (den < 0.0) {{
                        if (t > pEnV) {{ pEnV = t; enFaceV = k; }}
                    }} else {{
                        if (t < pExV) {{ pExV = t; exFaceV = k; }}
                    }}
                    if (pEnV > pExV + 1e-4) {{ validPV = false; break; }}
                }}
            }}
            if (validPV && pExV > 0.001 && pEnV < camDist - 0.002) {{
                int fiV = (pEnV > 0.001) ? enFaceV : exFaceV;
                viewFaceCol = texelFetch(uPolyOccTex, ivec2(26 + fiV, row), 0);
                if (viewFaceCol.a < 0.98) {{
                    viewedThroughTrans = true;
                }}
            }}
        }}

        if (viewedThroughTrans) {{
            float viewOp = clamp(viewFaceCol.a * b2.w, 0.0, 0.98);
            vec3 sunF = applyGlassFilter(vec3(1.0), sunFaceCol.a * b2.w, sunFaceCol.rgb, sunPath);
            vec3 viewF = applyGlassFilter(vec3(1.0), viewOp, viewFaceCol.rgb, 0.12);
            vec3 effFilter = mix(viewF, min(sunF, viewF), viewOp);
            currentSunColor *= effFilter;
            sunVis *= max(effFilter.r, max(effFilter.g, effFilter.b));
            currentAmbientColor *= mix(1.0, 0.45, viewOp);
        }} else {{
            vec3 sunF = applyGlassFilter(vec3(1.0), sunFaceCol.a * b2.w, sunFaceCol.rgb, sunPath);
            currentSunColor *= sunF;
            sunVis *= max(sunF.r, max(sunF.g, sunF.b));
            currentAmbientColor *= mix(1.0, 0.40, clamp(sunFaceCol.a * b2.w, 0.0, 1.0));
        }}
    }}
}}

float calculateAO(vec3 p, vec3 normal, float camDist) {{
    return 1.0;
}}

vec3 resolveReflWithFallback(sampler2DArray texArr, vec4 rSmp, vec2 uv, float layer, vec2 halfPx, vec2 maxUV, vec3 fallbackCol) {{
    if (rSmp.a > 0.015) {{
        return rSmp.rgb / rSmp.a;
    }}
    vec2 pxStep = halfPx * 2.5;
    vec4 acc = vec4(0.0);
    acc += texture(texArr, vec3(clamp(uv + vec2( pxStep.x, 0.0), halfPx, maxUV), layer));
    acc += texture(texArr, vec3(clamp(uv + vec2(-pxStep.x, 0.0), halfPx, maxUV), layer));
    acc += texture(texArr, vec3(clamp(uv + vec2(0.0,  pxStep.y), halfPx, maxUV), layer));
    acc += texture(texArr, vec3(clamp(uv + vec2(0.0, -pxStep.y), halfPx, maxUV), layer));
    if (acc.a > 0.015) {{
        return acc.rgb / acc.a;
    }}
    vec2 diagStep = halfPx * 3.5;
    vec4 acc2 = vec4(0.0);
    acc2 += texture(texArr, vec3(clamp(uv + vec2( diagStep.x,  diagStep.y), halfPx, maxUV), layer));
    acc2 += texture(texArr, vec3(clamp(uv + vec2(-diagStep.x,  diagStep.y), halfPx, maxUV), layer));
    acc2 += texture(texArr, vec3(clamp(uv + vec2( diagStep.x, -diagStep.y), halfPx, maxUV), layer));
    acc2 += texture(texArr, vec3(clamp(uv + vec2(-diagStep.x, -diagStep.y), halfPx, maxUV), layer));
    if (acc2.a > 0.015) {{
        return acc2.rgb / acc2.a;
    }}
    return fallbackCol;
}}

void main() {{
    vec3 toFrag = FragPos - viewPos;
    float camDist = length(toFrag);
    vec3 rayViewDir = (camDist > 0.0001) ? (toFrag / camDist) : vec3(0.0, 0.0, -1.0);
    float fogFactor = (fogEnd - camDist) / (fogEnd - fogStart);
    fogFactor = clamp(fogFactor, 0.0, 1.0);
    vec3 skyFogCol = (fogFactor < 0.999) ? computeAtmosphereSky(rayViewDir) : vec3(0.0);
    if (fogFactor <= 0.002 && vColor.a >= 0.99 && vEmission <= 0.01) {{
        FragColor = vec4(skyFogCol, 1.0);
        FragTransmittance = vec4(0.0);
        return;
    }}

    vec3 norm = (dot(Normal, Normal) > 1e-8) ? normalize(Normal) : vec3(0.0, 1.0, 0.0);
    vec3 viewDir = -rayViewDir;
    vec4 baseColorRGBA = vColor;
    bool applyTexture = false;
    if (uTexType == 1) {{
        if (TexCoord.x >= 0.001 && TexCoord.x <= 0.999 && 
            TexCoord.y >= 0.001 && TexCoord.y <= 0.999) {{
            vec2 tSz = vec2(textureSize(uTexMain, 0));
            vec2 halfPx = 0.5 / max(tSz, vec2(1.0));
            vec4 texVal = texture(uTexMain, clamp(TexCoord, halfPx, 1.0 - halfPx));
            baseColorRGBA *= texVal;
            applyTexture = true;
        }}
    }} 
    else if (uTexType == 2) {{
        vec4 texVal = texture(uTexMain, TexCoord);
        baseColorRGBA *= texVal;
        applyTexture = true;
    }}
    if (!applyTexture) {{
        vec2 noiseUV = TexCoord * 0.25;
        if (uTexType == 1) {{
             noiseUV *= 10.0; 
        }}
        vec3 n1 = texture(uTexNoise, noiseUV).rgb;
        vec2 rotUV = vec2(
            noiseUV.x * 0.8 - noiseUV.y * 0.6,
            noiseUV.x * 0.6 + noiseUV.y * 0.8
        ) * 0.73 + vec2(0.19, 0.37);
        vec3 n2 = texture(uTexNoise, rotUV).rgb;
        vec3 noiseVal = mix(n1, n2, 0.45);
        vec3 noisyColor = baseColorRGBA.rgb * noiseVal;
        baseColorRGBA.rgb = mix(baseColorRGBA.rgb, noisyColor, 0.28);
    }}
    if(baseColorRGBA.a < 0.01) discard;
    if (uIsReflectionPass >= 1 && uHasMirrorSelfClip == 1) {{
        float dSelfPlane = dot(FragPos, uMirrorSelfPlane.xyz) + uMirrorSelfPlane.w;
        if (dSelfPlane <= 0.00004 &&
            FragPos.x >= uMirrorSelfMin.x - 0.002 && FragPos.x <= uMirrorSelfMax.x + 0.002 &&
            FragPos.y >= uMirrorSelfMin.y - 0.002 && FragPos.y <= uMirrorSelfMax.y + 0.002 &&
            FragPos.z >= uMirrorSelfMin.z - 0.002 && FragPos.z <= uMirrorSelfMax.z + 0.002 &&
            abs(dot(norm, uMirrorSelfPlane.xyz)) < 0.95) {{
            discard;
        }}
    }}

    // Конвертация цвета материала из sRGB в линейное HDR-пространство
    vec3 albedo = pow(max(baseColorRGBA.rgb, vec3(1e-4)), vec3(2.2));
    if (vIsFloor > 0.5) {{
        float g1 = sin(FragPos.x * 0.073 + cos(FragPos.z * 0.063) * 1.3);
        float g2 = cos(FragPos.z * 0.157 - sin(FragPos.x * 0.137) * 1.1);
        float grassVar = (g1 * 0.6 + g2 * 0.4) * 0.04;
        albedo *= vec3(1.0 - grassVar * 0.5, 1.0 + grassVar, 1.0 - grassVar * 0.8);
    }}

    float waterFactor = 0.0;
    float reflectAmt = vReflect;
    if (vReflect < -0.005) {{
        float absR = -vReflect;
        if (absR >= 1.5) {{
            float bucket = floor((absR + 0.25) * 0.5);
            waterFactor = clamp((bucket - 1.0) * 0.01, 0.0, 1.0);
            reflectAmt = clamp(absR - bucket * 2.0, 0.0, 1.0);
        }} else {{
            waterFactor = 1.0;
            reflectAmt = absR;
        }}
    }}
    if (baseColorRGBA.a >= 0.99) {{
        waterFactor = 0.0;
        if (uFlipNormal == 1) {{
            reflectAmt = 0.0;
        }}
    }}
    bool isWater = (waterFactor > 0.005 && reflectAmt > 0.005);

    // Анимированная рябь волн строго для воды/жидкости (density < 1.0), без стеклянных дверей и витражей
    vec2 waterRippleUV = vec2(0.0);
    if (isWater && uGlassQuality >= 1) {{
        float w1 = sin(FragPos.x * 3.1 + uTime * 2.2 + cos(FragPos.z * 2.4 - uTime * 1.6) * 0.7);
        float w2 = cos(FragPos.z * 3.7 - uTime * 1.9 + sin(FragPos.x * 2.9 + uTime * 1.4) * 0.7);
        vec3 ripple = vec3(w1 * 0.045, 0.0, w2 * 0.045) * waterFactor;
        waterRippleUV = vec2(w1, w2) * (0.012 * waterFactor);
        if (abs(norm.y) > 0.7) {{
            norm = normalize(norm + ripple);
        }} else {{
            norm = normalize(norm + vec3(0.0, w1 * 0.03 * waterFactor, w2 * 0.03 * waterFactor));
        }}
    }}

    vec3 leakPad = vec3(0.01);

    vec3 sunDirNorm = (dot(sunDirection, sunDirection) > 1e-8) ? normalize(sunDirection) : vec3(0.0, 1.0, 0.0);
    float sunDotRaw = dot(norm, sunDirNorm);
    float sunDiff = max(sunDotRaw, 0.0);
    if (baseColorRGBA.a < 0.95) {{
        float twoSidedSun = max(sunDiff, abs(sunDotRaw) * 0.42);
        sunDiff = mix(twoSidedSun, sunDiff, isWater ? waterFactor : 0.0);
    }}

    vec3 linAmbientBase = pow(max(ambientColor, vec3(0.001)), vec3(2.2));
    vec3 linSunBase = pow(max(sunColor, vec3(0.001)), vec3(2.2));
    vec3 currentAmbientColor = linAmbientBase;
    vec3 currentSunColor = linSunBase;
    float bakedAO = 1.0;
    vec3 pointDiffuseTotal = vec3(0.0);
    vec3 pointSpecularTotal = vec3(0.0);

    bool hasValidLightmap = (uFlipNormal == 0 && uUseLightmap == 1 && vLightmapUV.x >= 0.0);
    bool isFarEmptyFloor = (vLightmapUV.x < -1.5);
    float bakedSunOpen = 1.0;
    float envSkyFactor = 1.0;

    // 1. Запечённый многослойный статический свет + Sky Visibility + 3D Light Probes для динамики/дверей
    vec3 creativeMinAmb = vec3(0.055);
    if (hasValidLightmap) {{
        vec4 lmSky = texture(uLightmapSky, vLightmapUV);
        vec4 lmDirect = texture(uLightmapDirect, vLightmapUV);
        bakedSunOpen = lmSky.a;
        envSkyFactor = clamp(max(lmSky.r, max(lmSky.g, lmSky.b)), 0.0, 1.0);
        bakedAO = lmDirect.a;
        pointDiffuseTotal += lmDirect.rgb;
        if (uIsCreative == 1) {{
            currentAmbientColor = max(currentAmbientColor * lmSky.rgb, creativeMinAmb);
        }} else {{
            currentAmbientColor *= lmSky.rgb;
        }}
    }} else if (!isFarEmptyFloor && uUseLightProbes == 1) {{
        vec3 pSpan = max(uProbeBoundsMax - uProbeBoundsMin, vec3(0.01));
        vec3 pUV = clamp((FragPos + norm * 0.25 - uProbeBoundsMin) / pSpan, vec3(0.02), vec3(0.98));
        vec4 probeVal = texture(uLightProbeTex, pUV);
        pointDiffuseTotal += probeVal.rgb;
        bakedSunOpen = clamp(probeVal.a * 4.0, 0.0, 1.0);
        envSkyFactor = clamp(probeVal.a, 0.0, 1.0);
        if (uIsCreative == 1) {{
            currentAmbientColor = max(currentAmbientColor * probeVal.a, creativeMinAmb);
        }} else {{
            currentAmbientColor *= probeVal.a;
        }}
    }} else if (!isFarEmptyFloor && uUseSkyMap == 1) {{
        vec4 skyClip = uSkyMatrix * vec4(FragPos + norm * 0.02, 1.0);
        vec2 skyUV = skyClip.xy * 0.5 + 0.5;
        if (skyUV.x >= 0.005 && skyUV.x <= 0.995 && skyUV.y >= 0.005 && skyUV.y <= 0.995) {{
            float roofDepth = texture(uSkyDepthMap, skyUV).r;
            float fragDepth = skyClip.z * 0.5 + 0.5;
            if (roofDepth < fragDepth - 0.0003) {{
                currentAmbientColor = (uIsCreative == 1) ? creativeMinAmb : vec3(0.0);
                bakedSunOpen = 0.0;
            }} else {{
                vec4 glassRoof = texture(uSkyGlassMap, skyUV);
                if (glassRoof.a > 0.01) {{
                    vec3 gCol = clamp(glassRoof.rgb / max(glassRoof.a, 0.01), 0.0, 1.0);
                    currentAmbientColor = applyGlassFilter(currentAmbientColor, glassRoof.a, gCol, 0.12);
                }}
            }}
        }}
        if (uIsCreative == 1) {{
            currentAmbientColor = max(currentAmbientColor, creativeMinAmb);
        }}
    }} else if (uIsCreative == 1) {{
        currentAmbientColor = max(currentAmbientColor, creativeMinAmb);
    }}

    // 2. Солнечные/лунные тени: 2-каскадный CSM + точная изоляция комнат + 4-tap витражные тени
    float sunVisOut = 0.0;
    if (sunDiff > 0.005 && lightIntensity > 0.01) {{
        float sunVis = sampleCSM(FragPos, norm, sunDiff, camDist);
        if (hasValidLightmap && bakedSunOpen < 0.015) {{
            sunVis = 0.0;
        }}
        // Защита от просачивания света через тонкие стыки, углы и стены (плюс точная блокировка солнца для динамики без лайтмапа)
        bool checkDynOcc = !hasValidLightmap && !isFarEmptyFloor && uIsCreative == 0;
        if (sunVis > 0.005 && (uIsReflectionPass <= 1 || checkDynOcc) && (uNumBoxes > 0 || uNumRotBoxes > 0 || uNumPolyBoxes > 0) && camDist < 120.0) {{
            vec3 ro_sun = FragPos + norm * 0.006;
            vec3 invR_sun = safeInvDir(sunDirNorm);
            float contactRadius = mix(0.16, 0.42, smoothstep(18.0, 32.0, camDist));
            float contactMinT = 10.0;
            float thinWallMask = 1.0;
            for (int b = 0; b < uNumBoxes; b++) {{
                if (uBoxColor[b].a < 0.98) continue;
                vec3 bSize = uBoxMax[b] - uBoxMin[b];
                float minDim = min(bSize.x, min(bSize.y, bSize.z));
                bool checkThinWall = (minDim < 0.16) || (camDist > 18.0);
                if (!checkDynOcc && !checkThinWall &&
                    (uBoxMax[b].x < ro_sun.x - contactRadius || uBoxMin[b].x > ro_sun.x + contactRadius ||
                     uBoxMax[b].y < ro_sun.y - contactRadius || uBoxMin[b].y > ro_sun.y + contactRadius ||
                     uBoxMax[b].z < ro_sun.z - contactRadius || uBoxMin[b].z > ro_sun.z + contactRadius)) {{
                    continue;
                }}
                float tEnter, tExit;
                if (rayAABBIntersect(ro_sun, sunDirNorm, invR_sun, uBoxMin[b], uBoxMax[b], tEnter, tExit)) {{
                    if (tExit > 0.002) {{
                        if (checkDynOcc && tEnter > 0.03 && tEnter < 120.0) {{
                            sunVis = 0.0;
                            break;
                        }}
                        if (tEnter < contactRadius) {{
                            contactMinT = min(contactMinT, tEnter);
                        }}
                        if (checkThinWall && tEnter < 45.0) {{
                            vec3 hitP = ro_sun + sunDirNorm * tEnter;
                            vec3 bMid = (uBoxMin[b] + uBoxMax[b]) * 0.5;
                            vec3 dEdge = max(bSize * 0.5 - abs(hitP - bMid), vec3(0.0));
                            float edgeDist = max(min(dEdge.x, dEdge.y), min(max(dEdge.x, dEdge.y), dEdge.z));
                            float m = 1.0 - smoothstep(0.05, 0.16, edgeDist);
                            thinWallMask = min(thinWallMask, m);
                        }}
                    }}
                }}
            }}
            if (sunVis > 0.005) {{
                for (int r = 0; r < uNumRotBoxes; r++) {{
                    if (uRotBoxColor[r].a < 0.98) continue;
                    vec3 rSize = uRotBoxMax[r] - uRotBoxMin[r];
                    float rMinDim = min(rSize.x, min(rSize.y, rSize.z));
                    bool checkThinRot = (rMinDim < 0.16) || (camDist > 18.0);
                    vec3 l_ro = (uRotBoxInv[r] * vec4(ro_sun, 1.0)).xyz;
                    vec3 l_rd = normalize(mat3(uRotBoxInv[r]) * sunDirNorm);
                    if (!checkDynOcc && !checkThinRot &&
                        (uRotBoxMax[r].x < l_ro.x - contactRadius || uRotBoxMin[r].x > l_ro.x + contactRadius ||
                         uRotBoxMax[r].y < l_ro.y - contactRadius || uRotBoxMin[r].y > l_ro.y + contactRadius ||
                         uRotBoxMax[r].z < l_ro.z - contactRadius || uRotBoxMin[r].z > l_ro.z + contactRadius)) {{
                        continue;
                    }}
                    vec3 l_invR = safeInvDir(l_rd);
                    float tEnter, tExit;
                    if (rayAABBIntersect(l_ro, l_rd, l_invR, uRotBoxMin[r], uRotBoxMax[r], tEnter, tExit)) {{
                        if (tExit > 0.002) {{
                            if (checkDynOcc && tEnter > 0.03 && tEnter < 120.0) {{
                                sunVis = 0.0;
                                break;
                            }}
                            if (tEnter < contactRadius) {{
                                contactMinT = min(contactMinT, tEnter);
                            }}
                            if (checkThinRot && tEnter < 45.0) {{
                                vec3 hitP = l_ro + l_rd * tEnter;
                                vec3 bMid = (uRotBoxMin[r] + uRotBoxMax[r]) * 0.5;
                                vec3 dEdge = max(rSize * 0.5 - abs(hitP - bMid), vec3(0.0));
                                float edgeDist = max(min(dEdge.x, dEdge.y), min(max(dEdge.x, dEdge.y), dEdge.z));
                                float m = 1.0 - smoothstep(0.05, 0.16, edgeDist);
                                thinWallMask = min(thinWallMask, m);
                            }}
                        }}
                    }}
                }}
            }}
            if (sunVis > 0.005) {{
                for (int p = 0; p < uNumPolyBoxes; p++) {{
                    vec4 pCol = texelFetch(uPolyOccTex, ivec2(2, p), 0);
                    if (pCol.a < 0.98) continue;
                    vec4 b0 = texelFetch(uPolyOccTex, ivec2(0, p), 0);
                    vec4 b1 = texelFetch(uPolyOccTex, ivec2(1, p), 0);
                    vec3 pSize = b1.xyz - b0.xyz;
                    float pMinDim = min(pSize.x, min(pSize.y, pSize.z));
                    bool checkThinPoly = (pMinDim < 0.16) || (camDist > 18.0);
                    if (!checkDynOcc && !checkThinPoly &&
                        (b1.x < ro_sun.x - contactRadius || b0.x > ro_sun.x + contactRadius ||
                         b1.y < ro_sun.y - contactRadius || b0.y > ro_sun.y + contactRadius ||
                         b1.z < ro_sun.z - contactRadius || b0.z > ro_sun.z + contactRadius)) {{
                        continue;
                    }}
                    float tEnter, tExit;
                    if (rayPolyIntersect(ro_sun, sunDirNorm, invR_sun, p, -0.001, tEnter, tExit)) {{
                        if (tExit > 0.004 && (tEnter > 0.001 || tExit > 0.035)) {{
                            if (checkDynOcc && tEnter > 0.03 && tEnter < 120.0) {{
                                sunVis = 0.0;
                                break;
                            }}
                            if (tEnter < contactRadius) {{
                                contactMinT = min(contactMinT, tEnter);
                            }}
                        }}
                    }}
                }}
            }}
            if (sunVis > 0.005) {{
                if (contactMinT < contactRadius) {{
                    sunVis *= smoothstep(contactRadius * 0.45, contactRadius, contactMinT);
                }}
                sunVis *= thinWallMask;
            }}
        }}
        sunVisOut = sunVis;
        currentSunColor *= sunVis;
        if (uNumMixedBoxes > 0) {{
            evaluateMixedObjectsShadow(
                FragPos,
                norm,
                viewPos,
                rayViewDir,
                camDist,
                sunDirNorm,
                sunVisOut,
                currentSunColor,
                currentAmbientColor
            );
        }}
        if (sunVisOut > 0.01 && uUseGlassShadow != 0 && uGlassQuality >= 1 && uIsReflectionPass <= 1) {{
            bool hasC0 = (uUseGlassShadow & 1) != 0;
            bool hasC1 = (uUseGlassShadow & 2) != 0;
            vec4 ls0 = uLightSpaceMatrix[0] * vec4(FragPos, 1.0);
            vec2 p0 = ls0.xy / ls0.w * 0.5 + 0.5;
            float boxEdge0 = max(abs(p0.x - 0.5), abs(p0.y - 0.5)) * 2.0;
            if (hasC0 && boxEdge0 < 0.96) {{
                bool in0 = false;
                vec3 g0 = sampleGlassCascade(
                    FragPos, norm, sunDiff, uLightSpaceMatrix[0], uCascadeRadii.x,
                    uShadowInvSizes.z, uShadowBiasScale.z, 0.0, in0
                );
                if (hasC1 && boxEdge0 > 0.78 && in0) {{
                    bool in1 = false;
                    vec3 g1 = sampleGlassCascade(
                        FragPos, norm, sunDiff, uLightSpaceMatrix[1], uCascadeRadii.y,
                        uShadowInvSizes.z, uShadowBiasScale.y, 0.5, in1
                    );
                    float tBlend = smoothstep(0.78, 0.96, boxEdge0);
                    currentSunColor *= (in1 ? mix(g0, g1, tBlend) : g0);
                }} else if (in0) {{
                    currentSunColor *= g0;
                }} else if (hasC1) {{
                    bool in1 = false;
                    vec3 g1 = sampleGlassCascade(
                        FragPos, norm, sunDiff, uLightSpaceMatrix[1], uCascadeRadii.y,
                        uShadowInvSizes.z, uShadowBiasScale.y, 0.5, in1
                    );
                    currentSunColor *= g1;
                }}
            }} else if (hasC1) {{
                bool in1 = false;
                vec3 g1 = sampleGlassCascade(
                    FragPos, norm, sunDiff, uLightSpaceMatrix[1], uCascadeRadii.y,
                    uShadowInvSizes.z, uShadowBiasScale.y, 0.5, in1
                );
                currentSunColor *= g1;
            }}
        }}
    }}

    // Переотражение солнечного света: внутри помещений через проёмы сильнее, на открытой улице — без пересвета
    if (lightIntensity > 0.01 && envSkyFactor > 0.001 && uGiFactor > 0.005) {{
        float bounceDir = 0.45 + 0.55 * (1.0 - sunDiff);
        float indoorBoost = mix(1.25, 0.14, smoothstep(0.42, 0.88, envSkyFactor));
        currentAmbientColor += linSunBase * lightIntensity * (indoorBoost * uGiFactor) * envSkyFactor * bounceDir;
    }}

    float sunSpec = 0.0;
    if (vGloss > 0.01 && sunDotRaw > 0.0 && lightIntensity > 0.01 && dot(currentSunColor, currentSunColor) > 1e-6) {{
        vec3 halfSum = sunDirNorm + viewDir;
        float halfLenSq = dot(halfSum, halfSum);
        if (halfLenSq > 1e-6) {{
            vec3 halfwayDir = halfSum * inversesqrt(halfLenSq);
            float ndh = dot(norm, halfwayDir);
            if (ndh > 1e-4) {{
                sunSpec = pow(ndh, 48.0) * vGloss * 1.35;
            }}
        }}
    }}

    float hemiAO = mix(0.86, 1.0, norm.y * 0.5 + 0.5);
    vec3 ambient = currentAmbientColor * albedo * bakedAO * hemiAO;
    vec3 sunDiffuse = currentSunColor * sunDiff * lightIntensity * albedo;
    vec3 sunSpecular = currentSunColor * sunSpec * lightIntensity;
    
    vec3 ro_point = FragPos + norm * 0.02;

    // 3. Динамические точечные источники (фонарик игрока, компактные лампы, полиэдры, портальный свет)
    for (int i = 0; i < numLights; i++) {{
        vec4 lp = uLightPosRange[i];
        vec4 attP = uLightAtten[i];
        int pIdx = int(attP.w + 0.5) - 1;
        bool isPortalLight = (pIdx >= 0 && pIdx < MAX_LIGHT_PORTALS);
        vec3 skipPortalCenter = vec3(0.0);
        vec3 lightDir;
        float dist;
        float maxOccDist;
        vec3 segEndPos;
        float att;

        if (isPortalLight) {{
            vec4 pC = uLightPortalCenter[pIdx];
            skipPortalCenter = pC.xyz;
            vec4 pR = uLightPortalRight[pIdx];
            vec4 pU = uLightPortalUp[pIdx];
            vec4 pN = uLightPortalNormal[pIdx];
            bool isDirBeam = (pN.w >= 0.5);
            vec3 pNormal = pN.xyz;

            if (isDirBeam) {{
                lightDir = normalize(lp.xyz);
                if (pC.w > 0.5 && dot(lightDir, pNormal) > 0.0) {{
                    pNormal = -pNormal;
                }}
                if (dot(norm, lightDir) <= 0.001) continue;
                if (dot(FragPos - pC.xyz, pNormal) <= -0.005) continue;
                float denom = dot(lightDir, pNormal);
                if (denom >= -0.008) continue;
                float t_p = dot(pC.xyz - FragPos, pNormal) / denom;
                if (t_p <= 0.0 || t_p * t_p > lp.w) continue;
                vec3 hit_p = FragPos + lightDir * t_p;
                vec3 rel = hit_p - pC.xyz;
                float edgeMargin = max(abs(dot(rel, pR.xyz)) - pR.w, abs(dot(rel, pU.xyz)) - pU.w);
                if (edgeMargin > 0.015) continue;
                float portalEdgeMask = smoothstep(0.015, -0.004, edgeMargin);

                dist = t_p;
                maxOccDist = max(t_p - 0.015, 0.0);
                segEndPos = FragPos + lightDir * maxOccDist;
                float maxBeamDist = sqrt(max(lp.w, 1.0));
                att = portalEdgeMask * smoothstep(maxBeamDist, maxBeamDist * 0.65, t_p);
                float sameSun = smoothstep(0.96, 0.995, dot(lightDir, sunDirNorm));
                att *= (1.0 - sunVisOut * sameSun);
                if (att <= 0.001) continue;
                if (uUsePortalSrcShadow == 1) {{
                    vec4 s0 = texelFetch(uAreaLightDataTex, ivec2(0, MAX_AREA_LIGHTS + pIdx), 0);
                    if (int(s0.w + 0.5) == uPortalSrcSubspace) {{
                        vec4 s1 = texelFetch(uAreaLightDataTex, ivec2(1, MAX_AREA_LIGHTS + pIdx), 0);
                        vec4 s2 = texelFetch(uAreaLightDataTex, ivec2(2, MAX_AREA_LIGHTS + pIdx), 0);
                        vec4 s3_src = texelFetch(uAreaLightDataTex, ivec2(3, MAX_AREA_LIGHTS + pIdx), 0);
                        vec3 srcLightDir = (dot(s3_src.xyz, s3_src.xyz) > 0.01) ? normalize(s3_src.xyz) : sunDirNorm;
                        float cu = dot(rel, pR.xyz) / max(pR.w, 1e-5);
                        float cv = dot(rel, pU.xyz) / max(pU.w, 1e-5);
                        vec3 hit_p_src = s0.xyz + s1.xyz * cu + s2.xyz * cv;
                        vec3 p_src_sample = hit_p_src + srcLightDir * 0.008;
                        float pSrcNdl = max(abs(dot(norm, lightDir)), 0.06);
                        float rxScale = (uPortalSrcTexIsCombined == 1) ? 0.5 : 1.0;
                        float srcTilePx = (uPortalSrcTexIsCombined == 1) ? 2048.0 : (1.0 / max(uShadowInvSizes.x, 1e-5));
                        float srcBiasScale = (uShadowBiasScale.x > 0.0001) ? uShadowBiasScale.x : 0.25;
                        float srcVis = sampleAtlasShadow(
                            p_src_sample,
                            srcLightDir,
                            pSrcNdl,
                            uPortalSrcLightMat,
                            vec2(0.0, 0.0),
                            vec2(rxScale, 1.0),
                            srcTilePx,
                            srcBiasScale
                        );
                        att *= srcVis;
                        if (att <= 0.001) continue;
                    }}
                }}
                if (uPortalSrcTexIsCombined == 1 && uPortalOutShadowMask != 0 && uSunShadowMode > 0) {{
                    vec4 s3 = texelFetch(uAreaLightDataTex, ivec2(3, MAX_AREA_LIGHTS + pIdx), 0);
                    int tileIdx = int(floor(s3.w + 0.5));
                    if (tileIdx >= 0 && tileIdx < MAX_LIGHT_PORTALS && ((uPortalOutShadowMask & (1 << tileIdx)) != 0)) {{
                        int matRow = MAX_AREA_LIGHTS + MAX_LIGHT_PORTALS + tileIdx;
                        vec4 m0 = texelFetch(uAreaLightDataTex, ivec2(0, matRow), 0);
                        vec4 m1 = texelFetch(uAreaLightDataTex, ivec2(1, matRow), 0);
                        vec4 m2 = texelFetch(uAreaLightDataTex, ivec2(2, matRow), 0);
                        vec4 m3 = texelFetch(uAreaLightDataTex, ivec2(3, matRow), 0);
                        mat4 outLightMat = mat4(m0, m1, m2, m3);
                        bool single2k = (uPortalOutShadowMask & 512) != 0;
                        bool highTiles = (uPortalOutShadowMask & 256) != 0;
                        float tilePx = single2k ? 2048.0 : (highTiles ? 1024.0 : 512.0);
                        float pNdl = max(dot(norm, lightDir), 0.01);
                        float colIdx = highTiles ? float(tileIdx & 1) : float(tileIdx & 3);
                        float rowIdx = highTiles ? float(tileIdx >> 1) : float(tileIdx >> 2);
                        vec2 tileScale = single2k ? vec2(0.5, 1.0) : (highTiles ? vec2(0.25, 0.5) : vec2(0.125, 0.25));
                        vec2 tileOrigin = single2k
                            ? vec2(0.5, 0.0)
                            : vec2(0.5 + colIdx * tileScale.x, rowIdx * tileScale.y);
                        float outBiasScale = (tilePx <= 512.0) ? 0.72 : 0.48;
                        float pVis = sampleAtlasShadow(
                            FragPos,
                            norm,
                            pNdl,
                            outLightMat,
                            tileOrigin,
                            tileScale,
                            tilePx,
                            outBiasScale
                        );
                        att *= pVis;
                        if (att <= 0.001) continue;
                    }}
                }}
                if (uPlayerShadowMax.y > uPlayerShadowMin.y) {{
                    float tPEn, tPEx;
                    vec3 invP = safeInvDir(lightDir);
                    if (rayAABBIntersect(ro_point, lightDir, invP, uPlayerShadowMin, uPlayerShadowMax, tPEn, tPEx)) {{
                        if (tPEn > 0.001 && tPEn < maxOccDist - 0.02) continue;
                    }}
                }}
            }} else {{
                if (pC.w > 0.5 && dot(lp.xyz - pC.xyz, pNormal) > 0.0) {{
                    pNormal = -pNormal;
                }}
                vec3 toLight = lp.xyz - FragPos;
                float distSq = dot(toLight, toLight);
                if (distSq > lp.w) continue;
                if (dot(norm, toLight) <= 0.001) continue;
                if (dot(FragPos - pC.xyz, pNormal) <= -0.005) continue;
                if (dot(lp.xyz - pC.xyz, pNormal) >= 0.005) continue;
                float denom = dot(toLight, pNormal);
                if (denom >= -1e-5) continue;
                float t_p = dot(pC.xyz - FragPos, pNormal) / denom;
                if (t_p <= 0.0 || t_p >= 1.0) continue;
                vec3 hit_p = FragPos + toLight * t_p;
                vec3 rel = hit_p - pC.xyz;
                float edgeMargin = max(abs(dot(rel, pR.xyz)) - pR.w, abs(dot(rel, pU.xyz)) - pU.w);
                if (edgeMargin > 0.015) continue;
                float portalEdgeMask = smoothstep(0.015, -0.004, edgeMargin);

                dist = sqrt(max(distSq, 1e-8));
                lightDir = toLight / dist;
                maxOccDist = max(dist * t_p - 0.015, 0.0);
                segEndPos = FragPos + lightDir * maxOccDist;
                float softDist = max(dist, 0.45);
                float rFrac = sqrt(clamp(distSq / max(lp.w, 0.001), 0.0, 1.0));
                float winLin = 1.0 - smoothstep(0.42, 1.0, rFrac);
                float win = winLin * winLin * winLin;
                if (win <= 0.00001) continue;
                att = (win * portalEdgeMask) / (attP.x + attP.y * softDist + attP.z * (softDist * softDist));
            }}
        }} else {{
            vec3 toLight = lp.xyz - FragPos;
            float distSq = dot(toLight, toLight);
            if (distSq > lp.w) continue;
            if (dot(norm, toLight) <= 0.001) continue;

            dist = sqrt(max(distSq, 1e-8));
            lightDir = toLight / dist;
            maxOccDist = dist;
            segEndPos = lp.xyz;
            float softDist = max(dist, 0.45);
            float rFrac = sqrt(clamp(distSq / max(lp.w, 0.001), 0.0, 1.0));
            float winLin = 1.0 - smoothstep(0.42, 1.0, rFrac);
            float win = winLin * winLin * winLin;
            if (win <= 0.00001) continue;
            att = win / (attP.x + attP.y * softDist + attP.z * (softDist * softDist));
        }}

        float diff = dot(norm, lightDir);
        vec4 lc = uLightColor[i];
        vec3 occVis = tracePointLightOcclusion(ro_point, lightDir, segEndPos, maxOccDist, uLightBoxData[i], !isPortalLight, FragPos, norm, isPortalLight, skipPortalCenter);
        if (dot(occVis, occVis) < 0.00001) continue;
        vec3 currentColor = lc.rgb * occVis;

        float spec = 0.0;
        if (vGloss > 0.01 && diff > 0.001) {{
            vec3 hSum = lightDir + viewDir;
            float hLenSq = dot(hSum, hSum);
            if (hLenSq > 1e-6) {{
                vec3 halfDir = hSum * inversesqrt(hLenSq);
                float ndh = dot(norm, halfDir);
                if (ndh > 1e-4) {{
                    spec = pow(ndh, 32.0) * vGloss;
                }}
            }}
        }}
        pointDiffuseTotal += currentColor * diff * att;
        pointSpecularTotal += currentColor * spec * att;
    }}

    // 4. Честные GPU Area Lights (двери, крупные/длинные светящиеся грани и их проброс через порталы)
    for (int i = 0; i < numAreaLights; i++) {{
        vec4 d0 = texelFetch(uAreaLightDataTex, ivec2(0, i), 0);
        vec4 d1 = texelFetch(uAreaLightDataTex, ivec2(1, i), 0);
        vec4 d2 = texelFetch(uAreaLightDataTex, ivec2(2, i), 0);
        vec4 d3 = texelFetch(uAreaLightDataTex, ivec2(3, i), 0);
        vec4 d4 = texelFetch(uAreaLightDataTex, ivec2(4, i), 0);

        vec3 aCenter = d0.xyz;
        int pIdx = int(d0.w + 0.5) - 1;
        bool isPortalLight = (pIdx >= 0 && pIdx < MAX_LIGHT_PORTALS);
        vec3 aHalfU = d1.xyz;
        float aRangeSq = d1.w;
        vec3 aHalfV = d2.xyz;
        vec3 aNorm = d3.xyz;

        if (dot(FragPos - aCenter, aNorm) <= -0.005) continue;

        vec3 relA = FragPos - aCenter;
        float hu2 = max(dot(aHalfU, aHalfU), 1e-8);
        float hv2 = max(dot(aHalfV, aHalfV), 1e-8);
        float tu = clamp(dot(relA, aHalfU) / hu2, -1.0, 1.0);
        float tv = clamp(dot(relA, aHalfV) / hv2, -1.0, 1.0);
        vec3 closestOnFace = aCenter + aHalfU * tu + aHalfV * tv;
        vec3 toClosest = closestOnFace - FragPos;
        float d2Min = dot(toClosest, toClosest);
        if (d2Min > aRangeSq) continue;

        float maxDotSurf = dot(aCenter - FragPos, norm) + abs(dot(aHalfU, norm)) + abs(dot(aHalfV, norm));
        if (maxDotSurf <= 0.0005) continue;

        float portalEdgeMask = 1.0;
        vec3 occTarget = closestOnFace + aNorm * 0.015;
        vec3 toOcc = occTarget - FragPos;
        float occDist = length(toOcc);
        vec3 occDir = (occDist > 1e-5) ? (toOcc / occDist) : aNorm;
        float maxOccDist = max(occDist - 0.025, 0.0);
        vec3 segEndPos = occTarget;

        if (isPortalLight) {{
            vec4 pC = uLightPortalCenter[pIdx];
            vec4 pR = uLightPortalRight[pIdx];
            vec4 pU = uLightPortalUp[pIdx];
            vec4 pN = uLightPortalNormal[pIdx];
            vec3 pNormal = pN.xyz;
            if (pC.w > 0.5 && dot(closestOnFace - pC.xyz, pNormal) > 0.0) {{
                pNormal = -pNormal;
            }}
            if (dot(FragPos - pC.xyz, pNormal) <= -0.005) continue;

            float denom = dot(toOcc, pNormal);
            if (denom >= -1e-5) continue;
            float t_p = dot(pC.xyz - FragPos, pNormal) / denom;
            if (t_p <= 0.0 || t_p >= 1.0) continue;
            vec3 hit_p = FragPos + toOcc * t_p;
            vec3 relP = hit_p - pC.xyz;
            float cuP = dot(relP, pR.xyz);
            float cvP = dot(relP, pU.xyz);
            float edgeMargin = max(abs(cuP) - pR.w, abs(cvP) - pU.w);

            if (edgeMargin > 0.015) {{
                vec3 pClamped = pC.xyz + pR.xyz * clamp(cuP, -pR.w, pR.w) + pU.xyz * clamp(cvP, -pU.w, pU.w);
                vec3 dirThruP = pClamped - FragPos;
                float dThruN = dot(dirThruP, aNorm);
                if (dThruN >= -1e-5) continue;
                float tPlaneA = dot(aCenter - FragPos, aNorm) / dThruN;
                if (tPlaneA <= 0.0) continue;
                vec3 ptPlaneA = FragPos + dirThruP * tPlaneA;
                vec3 relClamped = ptPlaneA - aCenter;
                vec3 targetA2 = aCenter
                    + aHalfU * clamp(dot(relClamped, aHalfU) / hu2, -1.0, 1.0)
                    + aHalfV * clamp(dot(relClamped, aHalfV) / hv2, -1.0, 1.0)
                    + aNorm * 0.015;
                vec3 toOcc2 = targetA2 - FragPos;
                float denom2 = dot(toOcc2, pNormal);
                if (denom2 >= -1e-5) continue;
                float t_p2 = dot(pC.xyz - FragPos, pNormal) / denom2;
                if (t_p2 <= 0.0 || t_p2 >= 1.0) continue;
                vec3 hit_p2 = FragPos + toOcc2 * t_p2;
                vec3 relP2 = hit_p2 - pC.xyz;
                edgeMargin = max(abs(dot(relP2, pR.xyz)) - pR.w, abs(dot(relP2, pU.xyz)) - pU.w);
                if (edgeMargin > 0.015) continue;
                t_p = t_p2;
                toOcc = toOcc2;
                occDist = length(toOcc2);
                occDir = (occDist > 1e-5) ? (toOcc2 / occDist) : aNorm;
            }}
            portalEdgeMask = smoothstep(0.015, -0.004, edgeMargin);
            maxOccDist = max(occDist * t_p - 0.015, 0.0);
            segEndPos = FragPos + occDir * maxOccDist;
        }}

        vec3 p_ff = FragPos - norm * 0.002;
        vec3 c0 = aCenter - aHalfU - aHalfV;
        vec3 c1 = aCenter + aHalfU - aHalfV;
        vec3 c2 = aCenter + aHalfU + aHalfV;
        vec3 c3 = aCenter - aHalfU + aHalfV;
        float ff = rectFormFactor(p_ff, norm, c0, c1, c2, c3);
        if (ff <= 1e-5 && vGloss <= 0.01) continue;

        float distMin = sqrt(max(d2Min, 1e-8));
        float dRatio = clamp(d2Min / max(aRangeSq, 0.001), 0.0, 1.0);
        float win = (1.0 - dRatio) * (1.0 - dRatio);
        if (win <= 0.0005) continue;
        float distAtten = (win * portalEdgeMask) / (1.0 + 0.035 * distMin + 0.012 * distMin * distMin);

        vec3 rawDiff = d4.rgb * (ff * distAtten);
        vec3 areaIrrad = rawDiff / (vec3(1.0) + 0.30 * rawDiff);

        vec3 areaSpecIrrad = vec3(0.0);
        if (vGloss > 0.01) {{
            vec3 R = reflect(rayViewDir, norm);
            float rDotN = dot(R, aNorm);
            float tPlane = (rDotN < -1e-4)
                ? clamp(dot(aCenter - FragPos, aNorm) / rDotN, 0.0, 200.0)
                : 200.0;
            vec3 rayPlanePt = FragPos + R * tPlane;
            vec3 relSpec = rayPlanePt - aCenter;
            vec3 specPoint = aCenter
                + aHalfU * clamp(dot(relSpec, aHalfU) / hu2, -1.0, 1.0)
                + aHalfV * clamp(dot(relSpec, aHalfV) / hv2, -1.0, 1.0);
            vec3 toSpec = specPoint - FragPos;
            float specDistSq = dot(toSpec, toSpec);
            if (specDistSq <= aRangeSq) {{
                float specDist = sqrt(max(specDistSq, 1e-6));
                vec3 specDir = toSpec / specDist;
                if (dot(norm, specDir) > 0.001) {{
                    vec3 hSum = specDir + viewDir;
                    float hLenSq = dot(hSum, hSum);
                    if (hLenSq > 1e-6) {{
                        vec3 halfDir = hSum * inversesqrt(hLenSq);
                        float ndh = max(dot(norm, halfDir), 0.0);
                        float specPow = mix(16.0, 96.0, vGloss);
                        float specVal = pow(ndh, specPow);
                        float specWin = 1.0 - clamp(specDistSq / max(aRangeSq, 0.001), 0.0, 1.0);
                        specWin = specWin * specWin;
                        float specAtten = (specWin * portalEdgeMask) / (1.0 + 0.035 * specDist + 0.012 * specDist * specDist);
                        float cosFace = clamp(dot(-specDir, aNorm), 0.05, 1.0);
                        float specNorm = mix(0.06, 0.22, vGloss) * cosFace * vGloss;
                        vec3 rawSpec = d4.rgb * (specVal * specAtten * specNorm);
                        areaSpecIrrad = rawSpec / (vec3(1.0) + 0.20 * rawSpec);
                    }}
                }}
            }}
        }}

        if (dot(areaIrrad, areaIrrad) + dot(areaSpecIrrad, areaSpecIrrad) < 1e-7) continue;

        vec3 skipAreaPortalCenter = isPortalLight ? uLightPortalCenter[pIdx].xyz : vec3(0.0);
        vec3 occVis = tracePointLightOcclusion(ro_point, occDir, segEndPos, maxOccDist, uAreaLightBoxData[i], false, FragPos, norm, isPortalLight, skipAreaPortalCenter);
        float areaSpan = length(aHalfU) + length(aHalfV);
        if (!isPortalLight && areaSpan > 0.75 && (occVis.r + occVis.g + occVis.b) < 2.97) {{
            vec3 accVis = occVis;
            float wVis = 1.0;
            vec2 offs[4] = vec2[4](vec2(-0.65, -0.65), vec2(0.65, -0.65), vec2(0.65, 0.65), vec2(-0.65, 0.65));
            for (int si = 0; si < 4; si++) {{
                vec3 sp = aCenter + aHalfU * offs[si].x + aHalfV * offs[si].y + aNorm * 0.015;
                vec3 toS = sp - FragPos;
                float sLen = length(toS);
                if (sLen > 0.03 && sLen * sLen <= aRangeSq * 1.35) {{
                    vec3 sDir = toS / sLen;
                    if (dot(norm, sDir) > 0.001) {{
                        accVis += tracePointLightOcclusion(ro_point, sDir, sp, max(sLen - 0.025, 0.0), uAreaLightBoxData[i], false, FragPos, norm, false, vec3(0.0));
                        wVis += 1.0;
                    }}
                }}
            }}
            occVis = accVis / wVis;
        }}
        if (dot(occVis, occVis) < 0.00001) continue;

        pointDiffuseTotal += areaIrrad * occVis;
        pointSpecularTotal += areaSpecIrrad * occVis;
    }}
    
    vec3 diffuseTotal = sunDiffuse + pointDiffuseTotal * albedo;
    vec3 specularTotal = sunSpecular + pointSpecularTotal;
    vec3 emissionLight = albedo * vEmission * 2.3; 
    vec3 result = ambient + diffuseTotal + specularTotal + emissionLight;

    if (vEmission > 0.01) {{
        vec3 surfaceGlow = albedo * (0.95 + vEmission * 2.4);
        result = max(result, surfaceGlow);
    }}

    float ndotv = clamp(dot(norm, viewDir), 0.0, 1.0);
    float oneMinusNdv = clamp(1.0 - ndotv, 1e-4, 1.0);
    float fresnel = pow(oneMinusNdv, 4.0);
    bool skipMirrorMix = false;
    if (reflectAmt > 0.01) {{
        vec3 reflectionColor = vec3(0.0);
        bool foundMirror = false;
        if (uMirrorAtten < 0.015 && waterFactor < 0.5 && reflectAmt > 0.30) {{
            skipMirrorMix = true;
            foundMirror = true;
        }} else if (uReflectionMode == 1) {{
            vec2 halfScreenPx = vec2(0.5) / max(uWindowSize, vec2(1.0));
            vec2 screenUV = clamp((gl_FragCoord.xy / uWindowSize) + waterRippleUV, halfScreenPx, vec2(1.0) - halfScreenPx);
            int bestIdx = -1;
            float bestScore = 1e9;
            vec2 bestScaleUV = vec2(1.0);
            vec4 bestM2 = vec4(-1.0, 0.0, 0.0, 0.0);
            bool fragIsTransMirror = (waterFactor > 0.5 || baseColorRGBA.a < 0.99);
            for(int i=0; i<uActiveMirrors; i++) {{
                vec4 m2 = texelFetch(uMirrorDataTex, ivec2(2, i), 0);
                bool candIsTrans = (m2.y > 0.5);
                if (candIsTrans && !fragIsTransMirror) {{
                    continue;
                }}
                vec4 m0 = texelFetch(uMirrorDataTex, ivec2(0, i), 0);
                vec4 m1 = texelFetch(uMirrorDataTex, ivec2(1, i), 0);
                float dist = abs(dot(FragPos - m0.xyz, m1.xyz));
                float align = dot(norm, m1.xyz);
                if(dist < 0.08 && align > 0.82) {{
                    vec4 m3 = texelFetch(uMirrorDataTex, ivec2(3, i), 0);
                    vec4 m4 = texelFetch(uMirrorDataTex, ivec2(4, i), 0);
                    if (FragPos.x < m3.x - 0.08 || FragPos.x > m4.x + 0.08 ||
                        FragPos.y < m3.y - 0.08 || FragPos.y > m4.y + 0.08 ||
                        FragPos.z < m3.z - 0.08 || FragPos.z > m4.z + 0.08) {{
                        continue;
                    }}
                    bool insideTight = (FragPos.x >= m3.x - 0.008 && FragPos.x <= m4.x + 0.008 &&
                                        FragPos.y >= m3.y - 0.008 && FragPos.y <= m4.y + 0.008 &&
                                        FragPos.z >= m3.z - 0.008 && FragPos.z <= m4.z + 0.008);
                    float score = dist + (insideTight ? 0.0 : 0.05) + ((fragIsTransMirror && !candIsTrans) ? 0.04 : 0.0);
                    if (score < bestScore) {{
                        bestScore = score;
                        bestIdx = i;
                        bestScaleUV = vec2(m0.w, m1.w);
                        bestM2 = m2;
                    }}
                }}
            }}
            if (bestIdx >= 0) {{
                int i = bestIdx;
                vec2 halfPx = vec2(0.5) / max(uReflTexSize, vec2(1.0));
                vec2 maxUV = max(bestScaleUV - halfPx, halfPx);
                vec2 reflUV = clamp(screenUV * bestScaleUV, halfPx, maxUV);
                vec3 dimEnd = (ambient + pointDiffuseTotal * 0.25) * 0.20;
                if (uIsReflectionPass >= 1) {{
                    int bLayer = (bestM2.x >= -0.5) ? int(floor(bestM2.x + 0.5)) : -1;
                    if (bLayer >= 0) {{
                        vec4 rSmp = texture(uTexBounce, vec3(reflUV, float(bLayer)));
                        reflectionColor = resolveReflWithFallback(uTexBounce, rSmp, reflUV, float(bLayer), halfPx, maxUV, dimEnd) * uMirrorAtten;
                    }} else {{
                        reflectionColor = dimEnd * uMirrorAtten;
                    }}
                    foundMirror = true;
                }} else {{
                    vec4 rSmp = texture(uTexReflections, vec3(reflUV, float(i)));
                    reflectionColor = resolveReflWithFallback(uTexReflections, rSmp, reflUV, float(i), halfPx, maxUV, dimEnd) * uMirrorAtten;
                    foundMirror = true;
                }}
            }}
        }}
        if (!foundMirror) {{
            if (uIsReflectionPass >= 1 && waterFactor < 0.5 && reflectAmt > 0.30) {{
                vec3 dimEnd = (ambient + pointDiffuseTotal * 0.25) * 0.20;
                reflectionColor = dimEnd * uMirrorAtten;
            }} else {{
                vec3 R = reflect(rayViewDir, norm);
                vec3 indoorFallback = (uIsReflectionPass == 1 && reflectAmt > 0.4)
                    ? vec3(0.0)
                    : (ambient + pointDiffuseTotal * 0.35) * 0.45;
                float fallbackSkyVis = envSkyFactor;
                if (fallbackSkyVis > 0.01 && reflectAmt > 0.01 && (uNumBoxes > 0 || uNumRotBoxes > 0 || uNumPolyBoxes > 0)) {{
                    vec3 invRefl = safeInvDir(R);
                    vec3 roRefl = FragPos + norm * 0.02;
                    for (int b = 0; b < uNumBoxes; b++) {{
                        if (uBoxColor[b].a < 0.98) continue;
                        float tEn, tEx;
                        if (rayAABBIntersect(roRefl, R, invRefl, uBoxMin[b], uBoxMax[b], tEn, tEx) && tEx > 0.01) {{
                            fallbackSkyVis = 0.0;
                            break;
                        }}
                    }}
                    if (fallbackSkyVis > 0.01) {{
                        for (int r = 0; r < uNumRotBoxes; r++) {{
                            if (uRotBoxColor[r].a < 0.98) continue;
                            vec3 lr_ro = (uRotBoxInv[r] * vec4(roRefl, 1.0)).xyz;
                            vec3 lr_rd = normalize(mat3(uRotBoxInv[r]) * R);
                            float tEn, tEx;
                            if (rayAABBIntersect(lr_ro, lr_rd, safeInvDir(lr_rd), uRotBoxMin[r], uRotBoxMax[r], tEn, tEx) && tEx > 0.01) {{
                                fallbackSkyVis = 0.0;
                                break;
                            }}
                        }}
                    }}
                    if (fallbackSkyVis > 0.01) {{
                        for (int p = 0; p < uNumPolyBoxes; p++) {{
                            vec4 pCol = texelFetch(uPolyOccTex, ivec2(2, p), 0);
                            if (pCol.a < 0.98) continue;
                            float tEn, tEx;
                            if (rayPolyIntersect(roRefl, R, invRefl, p, 0.0, tEn, tEx) && tEx > 0.01) {{
                                fallbackSkyVis = 0.0;
                                break;
                            }}
                        }}
                    }}
                }}
                vec3 baseReflCol;
                if (R.y > -0.01) {{
                    vec3 skyRefl = computeAtmosphereSky(R);
                    float sunDot = dot(R, sunDirNorm);
                    if (sunDot > 0.96) {{
                        skyRefl += linSunBase * smoothstep(0.96, 0.995, sunDot) * 4.0;
                    }}
                    baseReflCol = mix(indoorFallback, skyRefl, fallbackSkyVis);
                }} else {{
                    vec3 groundCol = vec3(0.015, 0.03, 0.015) * max(lightIntensity, 0.15) * fallbackSkyVis;
                    baseReflCol = mix(indoorFallback, groundCol, fallbackSkyVis);
                }}
                if (uFlipNormal == 1 && isWater) {{
                    float snellMask = smoothstep(0.54, 0.72, ndotv);
                    vec3 skyUp = computeAtmosphereSky(rayViewDir) * envSkyFactor;
                    vec3 waterReflCol = mix(albedo * 0.24 + indoorFallback, skyUp, snellMask);
                    reflectionColor = mix(baseReflCol, waterReflCol, waterFactor);
                }} else {{
                    reflectionColor = baseReflCol;
                }}
            }}
        }}
        if (!skipMirrorMix) {{
            float mirrorReflW = clamp(mix(reflectAmt * 0.95, 0.99, fresnel * reflectAmt), 0.0, 0.99);
            float waterReflW = clamp(mix(0.03, 0.94, pow(oneMinusNdv, 5.0)) * (0.45 + reflectAmt * 1.4), 0.02, 0.96);
            if (uFlipNormal == 1 && waterFactor > 0.001) {{
                float snellMask = smoothstep(0.54, 0.72, ndotv);
                waterReflW = mix(max(waterReflW, 0.65), 0.04, snellMask);
            }}
            float reflWeight = mix(mirrorReflW, waterReflW, waterFactor);
            result = mix(result, reflectionColor, reflWeight);
        }}
    }} else if (vGloss > 0.05 && baseColorRGBA.a < 0.98 && uFlipNormal == 0) {{
        vec3 R = reflect(rayViewDir, norm);
        vec3 skyRefl = computeAtmosphereSky(R) * envSkyFactor;
        result = mix(result, skyRefl, fresnel * vGloss * 0.42 * envSkyFactor);
    }}

    float outAlpha = baseColorRGBA.a;
    if (reflectAmt > 0.01 && !skipMirrorMix && outAlpha < 0.99) {{
        float stdA = clamp(max(outAlpha, reflectAmt * (0.35 + 0.65 * fresnel)), 0.0, 0.98);
        if (uFlipNormal == 1 && isWater) {{
            float snellMask = smoothstep(0.54, 0.72, ndotv);
            float rimAlpha = clamp(max(outAlpha, reflectAmt * (0.45 + 0.55 * fresnel)), 0.0, 0.96);
            float waterA = mix(rimAlpha, baseColorRGBA.a * 0.58, snellMask);
            outAlpha = mix(stdA, waterA, waterFactor);
        }} else {{
            outAlpha = stdA;
        }}
    }}

    vec3 outTrans = vec3(0.0);
    vec3 outColor = vec3(0.0);
    if (outAlpha >= 0.99) {{
        outColor = mix(skyFogCol, result, fogFactor);
        outTrans = vec3(0.0);
    }} else {{
        vec3 normAlbedo = clamp(albedo / max(max(albedo.r, max(albedo.g, albedo.b)), 0.01), vec3(0.01), vec3(1.0));
        vec3 glassFilterTint = mix(vec3(1.0), normAlbedo, clamp(baseColorRGBA.a * 1.75, 0.0, 1.0));
        vec3 bgTransNear = glassFilterTint * (1.0 - outAlpha);
        outTrans = mix(vec3(1.0 - outAlpha), bgTransNear, fogFactor);
        float surfaceDiffuseWeight = mix(outAlpha * 0.45, outAlpha, smoothstep(0.5, 0.98, outAlpha));
        vec3 glassSurfaceLit = (ambient + diffuseTotal) * surfaceDiffuseWeight + specularTotal + emissionLight * outAlpha;
        if (reflectAmt > 0.01 && !skipMirrorMix) {{
            float stdMixW = clamp(reflectAmt * (0.4 + 0.6 * fresnel), 0.0, 0.95);
            float mixW = (uFlipNormal == 1 && isWater)
                ? mix(stdMixW, clamp(mix(0.75, 0.12, smoothstep(0.54, 0.72, ndotv)), 0.08, 0.92), waterFactor)
                : stdMixW;
            glassSurfaceLit = mix(glassSurfaceLit, result, mixW);
        }}
        outColor = mix(skyFogCol * outAlpha, glassSurfaceLit, fogFactor);
    }}

    // По-лучевая оптика окружающих неплотных/полупрозрачных сред и закрытие дыр на near_clip
    if (uNumCamMedia > 0) {{
        vec3 invRayV = safeInvDir(rayViewDir);
        float zFwd = max(dot(rayViewDir, normalize(uCamForward)), 0.001);
        float nearLimit = uNearClip + 0.012;
        vec3 scatterBase = max(linAmbientBase * 0.55 + linSunBase * max(lightIntensity, 0.1) * 0.35, vec3(0.03));

        for (int k = 0; k < uNumCamMedia; k++) {{
            float tEnter, tExit;
            if (!rayAABBExact(viewPos, invRayV, uCamMedMin[k], uCamMedMax[k], tEnter, tExit)) {{
                continue;
            }}
            vec4 mc = uCamMedColor[k];
            float mAlpha = mc.a;
            float mDens = uCamMedParams[k].x;
            float effVol = clamp(mDens * mAlpha, 0.0, 0.98);
            vec3 medLin = clamp(pow(max(mc.rgb, vec3(0.001)), vec3(2.2)), vec3(0.005), vec3(1.0));

            if (tEnter <= 0.0 && tExit > 0.0) {{
                // Камера ВНУТРИ среды: затухание строго по длине луча внутри объёма
                float pathLen = min(tExit, camDist);
                if (mAlpha >= 0.99) {{
                    if (zFwd * tExit < nearLimit && camDist > tExit + 0.004) {{
                        outColor = medLin * max(linAmbientBase + linSunBase * max(lightIntensity, 0.1) * 0.4, vec3(0.08));
                        outTrans = vec3(0.0);
                        outAlpha = 1.0;
                    }}
                    continue;
                }}
                if (effVol > 0.001 && uGlassQuality >= 1 && pathLen > 0.0005) {{
                    vec3 medSigma = -log(medLin) * (0.35 + effVol * 0.9) + vec3(effVol * 0.25);
                    vec3 medBeer = exp(-medSigma * pathLen);
                    float scatterAmt = 1.0 - exp(-effVol * 0.35 * pathLen);
                    float wSurf = (outAlpha >= 0.99) ? 1.0 : outAlpha;
                    outColor = outColor * medBeer + medLin * scatterBase * (scatterAmt * wSurf);
                }}
                if (zFwd * tExit < nearLimit && camDist > tExit + 0.004) {{
                    vec3 normA = clamp(medLin / max(max(medLin.r, max(medLin.g, medLin.b)), 0.01), vec3(0.01), vec3(1.0));
                    vec3 gTint = mix(vec3(1.0), normA, clamp(mAlpha * 1.75, 0.0, 1.0));
                    float rimA = smoothstep(0.0, 0.02, tExit) * mAlpha * 0.65;
                    vec3 rimT = gTint * (1.0 - rimA);
                    outColor = outColor * rimT + medLin * scatterBase * rimA;
                    if (outAlpha < 0.99) {{
                        outTrans *= rimT;
                    }}
                }}
            }} else if (tEnter > 0.0 && zFwd * tEnter < nearLimit && camDist > tEnter + 0.004) {{
                // Камера чуть снаружи: передняя грань обрезана near_clip — закрываем дыру без шва
                if (mAlpha >= 0.99) {{
                    outColor = medLin * max(linAmbientBase + linSunBase * max(lightIntensity, 0.1) * 0.4, vec3(0.08));
                    outTrans = vec3(0.0);
                    outAlpha = 1.0;
                }} else {{
                    vec3 normA = clamp(medLin / max(max(medLin.r, max(medLin.g, medLin.b)), 0.01), vec3(0.01), vec3(1.0));
                    vec3 gTint = mix(vec3(1.0), normA, clamp(mAlpha * 1.75, 0.0, 1.0));
                    vec3 faceT = gTint * (1.0 - mAlpha);
                    float pathLen = max(0.0, min(tExit, camDist) - tEnter);
                    vec3 beer = vec3(1.0);
                    float scAmt = 0.0;
                    if (effVol > 0.001 && uGlassQuality >= 1 && pathLen > 0.0005) {{
                        vec3 medSigma = -log(medLin) * (0.35 + effVol * 0.9) + vec3(effVol * 0.25);
                        beer = exp(-medSigma * pathLen);
                        scAmt = 1.0 - exp(-effVol * 0.35 * pathLen);
                    }}
                    vec3 surfAdd = medLin * scatterBase * (mAlpha * 0.45 + scAmt);
                    outColor = outColor * faceT * beer + surfAdd;
                    if (outAlpha < 0.99) {{
                        outTrans *= faceT * beer;
                    }}
                }}
            }}
        }}
    }}

    outColor = vec3(
        (isnan(outColor.r) || isinf(outColor.r) || !(outColor.r >= 0.0 && outColor.r <= 65504.0)) ? 0.0 : outColor.r,
        (isnan(outColor.g) || isinf(outColor.g) || !(outColor.g >= 0.0 && outColor.g <= 65504.0)) ? 0.0 : outColor.g,
        (isnan(outColor.b) || isinf(outColor.b) || !(outColor.b >= 0.0 && outColor.b <= 65504.0)) ? 0.0 : outColor.b
    );
    FragColor = vec4(outColor, (outAlpha >= 0.99) ? 1.0 : outAlpha);
    FragTransmittance = vec4(clamp(outTrans, vec3(0.0), vec3(1.0)), 1.0 - outAlpha);
}}
"#,
        max_mirrors = crate::config::MAX_MIRRORS,
        max_occluders = crate::config::MAX_OCCLUDERS,
        max_rot_occluders = crate::config::MAX_ROT_OCCLUDERS,
        max_glass_occluders = crate::config::MAX_GLASS_OCCLUDERS,
        max_cam_media = crate::config::MAX_CAM_MEDIA,
        max_point_lights = crate::config::MAX_POINT_LIGHTS,
        max_area_lights = crate::config::MAX_AREA_LIGHTS,
        max_light_portals = crate::config::MAX_LIGHT_PORTALS,
        max_poly_occluders = crate::scene::MAX_POLY_OCCLUDERS
    )
}

#[cfg(test)]
mod tests {
    use super::build_default_frag_shader;

    #[test]
    fn test_glsl_function_call_arity_trace_point_light_occlusion() {
        let src = build_default_frag_shader();
        let needle = "tracePointLightOcclusion(";
        let mut idx = 0usize;
        let mut call_count = 0usize;
        while let Some(pos) = src[idx..].find(needle) {
            let start = idx + pos + needle.len();
            let mut depth = 1i32;
            let mut top_commas = 0usize;
            let mut end = start;
            for (off, ch) in src[start..].char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = start + off;
                            break;
                        }
                    }
                    ',' if depth == 1 => top_commas += 1,
                    _ => {}
                }
            }
            assert_eq!(depth, 0, "Unbalanced parentheses in tracePointLightOcclusion");
            assert_eq!(
                top_commas + 1,
                10,
                "tracePointLightOcclusion signature/call mismatch: {}",
                &src[idx + pos..=end]
            );
            call_count += 1;
            idx = end + 1;
        }
        assert!(call_count >= 4, "Expected definition + >=3 calls, got {}", call_count);
    }
}