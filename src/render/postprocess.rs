use glam::{Mat4, Vec3};

use super::shader::Shader;

const FULLSCREEN_VERT: &str = r#"#version 330 core
out vec2 vUV;
void main() {
    vec2 pos = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
    vUV = pos;
    gl_Position = vec4(pos * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const SKY_DOME_VERT: &str = r#"#version 330 core
uniform mat4 uInvViewProj;
out vec2 vUV;
out vec3 vWorldRay;
void main() {
    vec2 pos = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
    vUV = pos;
    vec4 clip = vec4(pos * 2.0 - 1.0, 1.0, 1.0);
    vec4 wp = uInvViewProj * clip;
    vWorldRay = wp.xyz / wp.w;
    gl_Position = vec4(pos * 2.0 - 1.0, 0.9999, 1.0);
}
"#;

const SKY_DOME_FRAG: &str = r#"#version 330 core
#define MAX_CAM_MEDIA 4
out vec4 FragColor;
in vec3 vWorldRay;
uniform vec3 uCamPos;
uniform vec3 uCamForward;
uniform float uNearClip;
uniform vec3 uSunDir;
uniform vec3 uSkyHorizon;
uniform vec3 uSunColor;
uniform vec3 uAmbientColor;
uniform float uLightIntensity;
uniform int uGlassQuality;
uniform int uNumCamMedia;
uniform vec3 uCamMedMin[MAX_CAM_MEDIA];
uniform vec3 uCamMedMax[MAX_CAM_MEDIA];
uniform vec4 uCamMedColor[MAX_CAM_MEDIA];
uniform vec4 uCamMedParams[MAX_CAM_MEDIA];

bool skyRayAABBExact(vec3 ro, vec3 invR, vec3 bMin, vec3 bMax, out float tEnter, out float tExit) {
    vec3 tbot = invR * (bMin - ro);
    vec3 ttop = invR * (bMax - ro);
    vec3 tmin = min(tbot, ttop);
    vec3 tmax = max(tbot, ttop);
    tEnter = max(tmin.x, max(tmin.y, tmin.z));
    tExit  = min(tmax.x, min(tmax.y, tmax.z));
    return (tExit > 0.0 && tEnter <= tExit);
}

void main() {
    vec3 rayVec = vWorldRay - uCamPos;
    float rayLenSq = dot(rayVec, rayVec);
    vec3 rd = (rayLenSq > 1e-10) ? (rayVec * inversesqrt(rayLenSq)) : vec3(0.0, 0.0, -1.0);
    float up = clamp(rd.y, -1.0, 1.0);
    vec3 sunDirSafe = (dot(uSunDir, uSunDir) > 1e-8) ? normalize(uSunDir) : vec3(0.0, 1.0, 0.0);

    // Линейный цвет горизонта и градиент к глубокому зениту
    vec3 horizonLin = pow(max(uSkyHorizon, vec3(0.001)), vec3(2.2));
    float dayness = clamp(sunDirSafe.y * 2.5 + 0.35, 0.0, 1.0);
    vec3 zenithLin = mix(vec3(0.004, 0.006, 0.022), vec3(0.055, 0.21, 0.62), dayness);
    vec3 groundLin = horizonLin * 0.42;

    vec3 skyCol = (up >= 0.0)
        ? mix(horizonLin, zenithLin, (up > 1e-5) ? pow(up, 0.52) : 0.0)
        : mix(horizonLin, groundLin, (-up > 1e-5) ? pow(-up, 0.65) : 0.0);

    // Атмосферное рассеяние Ми вокруг солнца и лёгкий лунный ореол ночью
    vec3 sunLin = pow(max(uSunColor, vec3(0.001)), vec3(2.2));
    float sunDot = max(dot(rd, sunDirSafe), 0.0);
    float sunHalo = (sunDot > 1e-4) ? (pow(sunDot, 12.0) * 0.32 + pow(sunDot, 96.0) * 0.85) : 0.0;
    float horPow = (1.0 - abs(up) > 1e-4) ? pow(1.0 - abs(up), 5.0) : 0.0;
    float sunRiseGlow = horPow * ((sunDot > 1e-4) ? pow(sunDot, 3.0) : 0.0) * 0.28 * dayness;

    float moonDot = max(dot(rd, -sunDirSafe), 0.0);
    float nightFactor = clamp(-sunDirSafe.y * 3.0, 0.0, 1.0);
    float moonHalo = (moonDot > 1e-4) ? (pow(moonDot, 16.0) * 0.14 * nightFactor) : 0.0;

    skyCol += sunLin * (sunHalo * max(uLightIntensity, 0.15) + sunRiseGlow);
    skyCol += vec3(0.18, 0.24, 0.45) * moonHalo;

    if (uNumCamMedia > 0) {
        vec3 invR = 1.0 / (rd + vec3(
            rd.x >= 0.0 ? 1e-9 : -1e-9,
            rd.y >= 0.0 ? 1e-9 : -1e-9,
            rd.z >= 0.0 ? 1e-9 : -1e-9
        ));
        float zFwd = max(dot(rd, normalize(uCamForward)), 0.001);
        float nearLimit = uNearClip + 0.012;
        vec3 ambLin = pow(max(uAmbientColor, vec3(0.001)), vec3(2.2));
        vec3 baseLight = max(ambLin * 0.55 + sunLin * max(uLightIntensity, 0.1) * 0.35, vec3(0.03));

        for (int k = 0; k < uNumCamMedia; k++) {
            float tEnter, tExit;
            if (!skyRayAABBExact(uCamPos, invR, uCamMedMin[k], uCamMedMax[k], tEnter, tExit)) {
                continue;
            }
            vec4 mc = uCamMedColor[k];
            float mAlpha = mc.a;
            float mDens = uCamMedParams[k].x;
            float effVol = clamp(mDens * mAlpha, 0.0, 0.98);
            vec3 medLin = clamp(pow(max(mc.rgb, vec3(0.001)), vec3(2.2)), vec3(0.005), vec3(1.0));

            if (tEnter <= 0.0 && tExit > 0.0) {
                if (mAlpha >= 0.99) {
                    if (zFwd * tExit < nearLimit) {
                        skyCol = medLin * max(ambLin + sunLin * max(uLightIntensity, 0.1) * 0.4, vec3(0.08));
                    }
                    continue;
                }
                if (effVol > 0.001 && uGlassQuality >= 1) {
                    vec3 medSigma = -log(medLin) * (0.35 + effVol * 0.9) + vec3(effVol * 0.25);
                    vec3 medBeer = exp(-medSigma * tExit);
                    float scatterAmt = 1.0 - exp(-effVol * 0.35 * tExit);
                    skyCol = skyCol * medBeer + medLin * baseLight * scatterAmt;
                }
                // Если выходная грань обрезана near_clip (при подплывании к поверхности снизу), закрываем полосу отсечения
                if (zFwd * tExit < nearLimit) {
                    vec3 normA = clamp(medLin / max(max(medLin.r, max(medLin.g, medLin.b)), 0.01), vec3(0.01), vec3(1.0));
                    vec3 gTint = mix(vec3(1.0), normA, clamp(mAlpha * 1.75, 0.0, 1.0));
                    float rimWeight = smoothstep(0.0, 0.02, tExit) * mAlpha * 0.65;
                    skyCol = skyCol * mix(vec3(1.0), gTint * (1.0 - rimWeight), 1.0) + medLin * baseLight * rimWeight;
                }
            } else if (tEnter > 0.0 && zFwd * tEnter < nearLimit) {
                if (mAlpha >= 0.99) {
                    skyCol = medLin * max(ambLin + sunLin * max(uLightIntensity, 0.1) * 0.4, vec3(0.08));
                } else {
                    vec3 normA = clamp(medLin / max(max(medLin.r, max(medLin.g, medLin.b)), 0.01), vec3(0.01), vec3(1.0));
                    vec3 gTint = mix(vec3(1.0), normA, clamp(mAlpha * 1.75, 0.0, 1.0));
                    float pathLen = max(0.0, tExit - tEnter);
                    vec3 beer = vec3(1.0);
                    float scAmt = 0.0;
                    if (effVol > 0.001 && uGlassQuality >= 1) {
                        vec3 medSigma = -log(medLin) * (0.35 + effVol * 0.9) + vec3(effVol * 0.25);
                        beer = exp(-medSigma * pathLen);
                        scAmt = 1.0 - exp(-effVol * 0.35 * pathLen);
                    }
                    skyCol = skyCol * gTint * (1.0 - mAlpha) * beer + medLin * baseLight * (mAlpha * 0.45 + scAmt);
                }
            }
        }
    }

    FragColor = vec4(skyCol, 1.0);
}
"#;

const BLOOM_PREFILTER_FRAG: &str = r#"#version 330 core
out vec4 FragColor;
in vec2 vUV;
uniform sampler2D uSrcTex;
uniform vec2 uTexelSize;

vec3 sanitizeHdr(vec3 c) {
    return vec3(
        (isnan(c.r) || isinf(c.r) || !(c.r >= 0.0 && c.r <= 65504.0)) ? 0.0 : c.r,
        (isnan(c.g) || isinf(c.g) || !(c.g >= 0.0 && c.g <= 65504.0)) ? 0.0 : c.g,
        (isnan(c.b) || isinf(c.b) || !(c.b >= 0.0 && c.b <= 65504.0)) ? 0.0 : c.b
    );
}

vec3 prefilter(vec3 c) {
    c = sanitizeHdr(c);
    float br = max(c.r, max(c.g, c.b));
    float threshold = 1.05;
    float knee = 0.45;
    float soft = clamp(br - threshold + knee, 0.0, 2.0 * knee);
    soft = (soft * soft) / (4.0 * knee + 0.0001);
    float contrib = max(soft, br - threshold) / max(br, 0.0001);
    return clamp(c * contrib, vec3(0.0), vec3(8.0));
}

void main() {
    vec2 d = uTexelSize * 0.5;
    vec3 c = sanitizeHdr(texture(uSrcTex, vUV + vec2(-d.x, -d.y)).rgb) * 0.25;
    c += sanitizeHdr(texture(uSrcTex, vUV + vec2( d.x, -d.y)).rgb) * 0.25;
    c += sanitizeHdr(texture(uSrcTex, vUV + vec2(-d.x,  d.y)).rgb) * 0.25;
    c += sanitizeHdr(texture(uSrcTex, vUV + vec2( d.x,  d.y)).rgb) * 0.25;
    FragColor = vec4(prefilter(c), 1.0);
}
"#;

const BLOOM_DOWNSAMPLE_FRAG: &str = r#"#version 330 core
out vec4 FragColor;
in vec2 vUV;
uniform sampler2D uSrcTex;
uniform vec2 uTexelSize;

void main() {
    vec2 o = uTexelSize;
    vec3 sum = texture(uSrcTex, vUV).rgb * 0.25;
    sum += texture(uSrcTex, vUV + vec2(-o.x, -o.y)).rgb * 0.125;
    sum += texture(uSrcTex, vUV + vec2( o.x, -o.y)).rgb * 0.125;
    sum += texture(uSrcTex, vUV + vec2(-o.x,  o.y)).rgb * 0.125;
    sum += texture(uSrcTex, vUV + vec2( o.x,  o.y)).rgb * 0.125;
    sum += texture(uSrcTex, vUV + vec2(-o.x * 2.0, 0.0)).rgb * 0.0625;
    sum += texture(uSrcTex, vUV + vec2( o.x * 2.0, 0.0)).rgb * 0.0625;
    sum += texture(uSrcTex, vUV + vec2(0.0, -o.y * 2.0)).rgb * 0.0625;
    sum += texture(uSrcTex, vUV + vec2(0.0,  o.y * 2.0)).rgb * 0.0625;
    FragColor = vec4(sum, 1.0);
}
"#;

const BLOOM_UPSAMPLE_FRAG: &str = r#"#version 330 core
out vec4 FragColor;
in vec2 vUV;
uniform sampler2D uSrcTex;
uniform vec2 uTexelSize;

void main() {
    vec2 o = uTexelSize * 1.1;
    vec3 sum = texture(uSrcTex, vUV).rgb * 0.25;
    sum += texture(uSrcTex, vUV + vec2(-o.x, 0.0)).rgb * 0.125;
    sum += texture(uSrcTex, vUV + vec2( o.x, 0.0)).rgb * 0.125;
    sum += texture(uSrcTex, vUV + vec2(0.0, -o.y)).rgb * 0.125;
    sum += texture(uSrcTex, vUV + vec2(0.0,  o.y)).rgb * 0.125;
    sum += texture(uSrcTex, vUV + vec2(-o.x, -o.y)).rgb * 0.0625;
    sum += texture(uSrcTex, vUV + vec2( o.x, -o.y)).rgb * 0.0625;
    sum += texture(uSrcTex, vUV + vec2(-o.x,  o.y)).rgb * 0.0625;
    sum += texture(uSrcTex, vUV + vec2( o.x,  o.y)).rgb * 0.0625;
    FragColor = vec4(sum, 1.0);
}
"#;

const COMPOSITE_FXAA_FRAG: &str = r#"#version 330 core
out vec4 FragColor;
in vec2 vUV;
uniform sampler2D uHdrTex;
uniform sampler2D uBloomTex;
uniform vec2 uInvScreenSize;
uniform int uIsCreative;
uniform float uBloomStrength;
uniform int uEnableFXAA;

// Khronos PBR Neutral Tone Mapper: сохраняет чистые оттенки R/G/B витражей и ламп без сдвигов цвета
vec3 pbrNeutralToneMap(vec3 color) {
    const float startCompression = 0.8 - 0.04;
    const float desaturation = 0.15;

    float x = min(color.r, min(color.g, color.b));
    float offset = x < 0.08 ? x - 6.25 * x * x : 0.04;
    color -= offset;

    float peak = max(color.r, max(color.g, color.b));
    if (peak < startCompression) return color;

    const float d = 1.0 - startCompression;
    float newPeak = 1.0 - d * d / (peak + d - startCompression);
    color *= newPeak / peak;

    float g = 1.0 - 1.0 / (desaturation * (peak - newPeak) + 1.0);
    return mix(color, vec3(newPeak), g);
}

vec3 sanitizeColor(vec3 c) {
    return vec3(
        (isnan(c.r) || isinf(c.r) || !(c.r >= 0.0 && c.r <= 65504.0)) ? 0.0 : c.r,
        (isnan(c.g) || isinf(c.g) || !(c.g >= 0.0 && c.g <= 65504.0)) ? 0.0 : c.g,
        (isnan(c.b) || isinf(c.b) || !(c.b >= 0.0 && c.b <= 65504.0)) ? 0.0 : c.b
    );
}

vec3 toneMapAndGamma(vec2 uv, vec3 bloom) {
    float bScale = ((uIsCreative == 1) ? 0.18 : 0.28) * uBloomStrength;
    vec3 hdr = sanitizeColor(texture(uHdrTex, uv).rgb) + sanitizeColor(bloom) * bScale;
    vec3 mapped = (uIsCreative == 1) ? (hdr / (1.0 + hdr * 0.15)) : pbrNeutralToneMap(hdr * 1.02);
    vec3 safeMapped = clamp(sanitizeColor(mapped), 0.0, 1.0);
    return vec3(
        (safeMapped.r > 1e-6) ? pow(safeMapped.r, 1.0 / 2.2) : 0.0,
        (safeMapped.g > 1e-6) ? pow(safeMapped.g, 1.0 / 2.2) : 0.0,
        (safeMapped.b > 1e-6) ? pow(safeMapped.b, 1.0 / 2.2) : 0.0
    );
}

float luma(vec3 c) {
    return dot(c, vec3(0.299, 0.587, 0.114));
}

void main() {
    vec3 bloom = (uBloomStrength > 0.005) ? texture(uBloomTex, vUV).rgb : vec3(0.0);
    vec3 rgbM = toneMapAndGamma(vUV, bloom);
    if (uEnableFXAA == 0) {
        FragColor = vec4(rgbM, 1.0);
        return;
    }

    vec2 px = uInvScreenSize;
    float lM  = luma(rgbM);
    float lN  = luma(toneMapAndGamma(vUV + vec2( 0.0, -px.y), bloom));
    float lS  = luma(toneMapAndGamma(vUV + vec2( 0.0,  px.y), bloom));
    float lW  = luma(toneMapAndGamma(vUV + vec2(-px.x,  0.0), bloom));
    float lE  = luma(toneMapAndGamma(vUV + vec2( px.x,  0.0), bloom));

    float lMin = min(lM, min(min(lN, lS), min(lW, lE)));
    float lMax = max(lM, max(max(lN, lS), max(lW, lE)));
    float range = lMax - lMin;

    if (range < max(0.0312, lMax * 0.09)) {
        FragColor = vec4(rgbM, 1.0);
        return;
    }

    float lNW = luma(toneMapAndGamma(vUV + vec2(-px.x, -px.y), bloom));
    float lNE = luma(toneMapAndGamma(vUV + vec2( px.x, -px.y), bloom));
    float lSW = luma(toneMapAndGamma(vUV + vec2(-px.x,  px.y), bloom));
    float lSE = luma(toneMapAndGamma(vUV + vec2( px.x,  px.y), bloom));

    float lNS = lN + lS;
    float lWE = lW + lE;
    float subpixRcpRange = 1.0 / range;
    float subpixNSWE = lNS + lWE;
    float edgeHorz1 = (-2.0 * lM) + lNS;
    float edgeVert1 = (-2.0 * lM) + lWE;
    float edgeHorz2 = (-2.0 * lE) + (lNE + lSE);
    float edgeVert2 = (-2.0 * lS) + (lSW + lSE);
    float edgeHorz3 = (-2.0 * lW) + (lNW + lSW);
    float edgeVert3 = (-2.0 * lN) + (lNW + lNE);

    float edgeHorz = abs(edgeHorz1) * 2.0 + abs(edgeHorz2) + abs(edgeHorz3);
    float edgeVert = abs(edgeVert1) * 2.0 + abs(edgeVert2) + abs(edgeVert3);
    bool isHorizontal = (edgeHorz >= edgeVert);

    float l1 = isHorizontal ? lN : lW;
    float l2 = isHorizontal ? lS : lE;
    float grad1 = l1 - lM;
    float grad2 = l2 - lM;
    bool is1Steepest = abs(grad1) >= abs(grad2);
    float gradientScaled = 0.25 * max(abs(grad1), abs(grad2));

    float stepLen = isHorizontal ? px.y : px.x;
    float lLocalAvg = 0.0;
    if (is1Steepest) {
        stepLen = -stepLen;
        lLocalAvg = 0.5 * (l1 + lM);
    } else {
        lLocalAvg = 0.5 * (l2 + lM);
    }

    vec2 curUV = vUV;
    if (isHorizontal) {
        curUV.y += stepLen * 0.5;
    } else {
        curUV.x += stepLen * 0.5;
    }

    vec2 offset = isHorizontal ? vec2(px.x, 0.0) : vec2(0.0, px.y);
    vec2 uv1 = curUV - offset;
    vec2 uv2 = curUV + offset;
    float lEnd1 = luma(toneMapAndGamma(uv1, bloom)) - lLocalAvg;
    float lEnd2 = luma(toneMapAndGamma(uv2, bloom)) - lLocalAvg;
    bool reached1 = abs(lEnd1) >= gradientScaled;
    bool reached2 = abs(lEnd2) >= gradientScaled;
    bool reachedBoth = reached1 && reached2;

    if (!reached1) uv1 -= offset;
    if (!reached2) uv2 += offset;
    if (!reachedBoth) {
        float steps[4] = float[4](1.5, 2.0, 2.5, 4.0);
        for (int i = 0; i < 4; i++) {
            if (!reached1) lEnd1 = luma(toneMapAndGamma(uv1, bloom)) - lLocalAvg;
            if (!reached2) lEnd2 = luma(toneMapAndGamma(uv2, bloom)) - lLocalAvg;
            reached1 = abs(lEnd1) >= gradientScaled;
            reached2 = abs(lEnd2) >= gradientScaled;
            reachedBoth = reached1 && reached2;
            if (!reached1) uv1 -= offset * steps[i];
            if (!reached2) uv2 += offset * steps[i];
            if (reachedBoth) break;
        }
    }

    float dist1 = isHorizontal ? (vUV.x - uv1.x) : (vUV.y - uv1.y);
    float dist2 = isHorizontal ? (uv2.x - vUV.x) : (uv2.y - vUV.y);
    bool isDir1 = dist1 < dist2;
    float distFinal = min(dist1, dist2);
    float edgeThickness = dist1 + dist2;
    float pixelOff = -distFinal / max(edgeThickness, 1e-5) + 0.5;

    bool isLumaCenterSmaller = lM < lLocalAvg;
    bool correctVar = ((isDir1 ? lEnd1 : lEnd2) < 0.0) != isLumaCenterSmaller;
    float finalOff = correctVar ? pixelOff : 0.0;

    float lumaAvg = (1.0 / 12.0) * (2.0 * subpixNSWE + lNW + lNE + lSW + lSE);
    float subpixOff1 = clamp(abs(lumaAvg - lM) * subpixRcpRange, 0.0, 1.0);
    float subpixOff2 = (-2.0 * subpixOff1 + 3.0) * subpixOff1 * subpixOff1;
    float subpixFinal = subpixOff2 * subpixOff2 * 0.50;
    finalOff = max(finalOff, subpixFinal);

    vec2 finalUV = vUV;
    if (isHorizontal) {
        finalUV.y += finalOff * stepLen;
    } else {
        finalUV.x += finalOff * stepLen;
    }

    FragColor = vec4(toneMapAndGamma(finalUV, bloom), 1.0);
}
"#;

const BLOOM_MIPS: usize = 5;

pub struct PostProcessPipeline {
    pub hdr_fbo: u32,
    pub hdr_tex: u32,
    pub hdr_rbo: u32,
    pub width: u32,
    pub height: u32,

    bloom_fbos: [u32; BLOOM_MIPS],
    bloom_texs: [u32; BLOOM_MIPS],
    bloom_sizes: [(u32, u32); BLOOM_MIPS],

    empty_vao: u32,
    pub sky_shader: Shader,
    prefilter_shader: Shader,
    downsample_shader: Shader,
    upsample_shader: Shader,
    composite_shader: Shader,
    initialized: bool,
}

impl PostProcessPipeline {
    pub fn new(win_w: u32, win_h: u32) -> Self {
        let sky_shader = Shader::from_source(SKY_DOME_VERT, SKY_DOME_FRAG)
            .expect("Failed to compile SkyDome shader");
        let prefilter_shader = Shader::from_source(FULLSCREEN_VERT, BLOOM_PREFILTER_FRAG)
            .expect("Failed to compile Bloom prefilter shader");
        let downsample_shader = Shader::from_source(FULLSCREEN_VERT, BLOOM_DOWNSAMPLE_FRAG)
            .expect("Failed to compile Bloom downsample shader");
        let upsample_shader = Shader::from_source(FULLSCREEN_VERT, BLOOM_UPSAMPLE_FRAG)
            .expect("Failed to compile Bloom upsample shader");
        let composite_shader = Shader::from_source(FULLSCREEN_VERT, COMPOSITE_FXAA_FRAG)
            .expect("Failed to compile Composite FXAA shader");

        let mut pp = Self {
            hdr_fbo: 0,
            hdr_tex: 0,
            hdr_rbo: 0,
            width: win_w.max(2),
            height: win_h.max(2),
            bloom_fbos: [0; BLOOM_MIPS],
            bloom_texs: [0; BLOOM_MIPS],
            bloom_sizes: [(1, 1); BLOOM_MIPS],
            empty_vao: 0,
            sky_shader,
            prefilter_shader,
            downsample_shader,
            upsample_shader,
            composite_shader,
            initialized: false,
        };
        pp.ensure_gl_resources();
        pp
    }

    fn ensure_gl_resources(&mut self) {
        if self.initialized || !gl::GenFramebuffers::is_loaded() {
            return;
        }
        unsafe {
            gl::GenVertexArrays(1, &mut self.empty_vao);
            gl::GenFramebuffers(1, &mut self.hdr_fbo);
            gl::GenTextures(1, &mut self.hdr_tex);
            gl::GenRenderbuffers(1, &mut self.hdr_rbo);

            gl::GenFramebuffers(BLOOM_MIPS as i32, self.bloom_fbos.as_mut_ptr());
            gl::GenTextures(BLOOM_MIPS as i32, self.bloom_texs.as_mut_ptr());
        }
        self.initialized = true;
        self.alloc_targets(self.width, self.height);
    }

    fn alloc_targets(&mut self, w: u32, h: u32) {
        if !self.initialized {
            return;
        }
        self.width = w.max(2);
        self.height = h.max(2);

        unsafe {
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.hdr_fbo);
            gl::BindTexture(gl::TEXTURE_2D, self.hdr_tex);
            gl::TexImage2D(
                gl::TEXTURE_2D,
                0,
                gl::RGBA16F as i32,
                self.width as i32,
                self.height as i32,
                0,
                gl::RGBA,
                gl::FLOAT,
                std::ptr::null(),
            );
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
            gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
            gl::FramebufferTexture2D(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                self.hdr_tex,
                0,
            );

            gl::BindRenderbuffer(gl::RENDERBUFFER, self.hdr_rbo);
            gl::RenderbufferStorage(
                gl::RENDERBUFFER,
                gl::DEPTH24_STENCIL8,
                self.width as i32,
                self.height as i32,
            );
            gl::FramebufferRenderbuffer(
                gl::FRAMEBUFFER,
                gl::DEPTH_STENCIL_ATTACHMENT,
                gl::RENDERBUFFER,
                self.hdr_rbo,
            );

            let mut bw = (self.width / 2).max(2);
            let mut bh = (self.height / 2).max(2);
            for i in 0..BLOOM_MIPS {
                self.bloom_sizes[i] = (bw, bh);
                gl::BindFramebuffer(gl::FRAMEBUFFER, self.bloom_fbos[i]);
                gl::BindTexture(gl::TEXTURE_2D, self.bloom_texs[i]);
                gl::TexImage2D(
                    gl::TEXTURE_2D,
                    0,
                    gl::RGBA16F as i32,
                    bw as i32,
                    bh as i32,
                    0,
                    gl::RGBA,
                    gl::FLOAT,
                    std::ptr::null(),
                );
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
                gl::FramebufferTexture2D(
                    gl::FRAMEBUFFER,
                    gl::COLOR_ATTACHMENT0,
                    gl::TEXTURE_2D,
                    self.bloom_texs[i],
                    0,
                );
                bw = (bw / 2).max(2);
                bh = (bh / 2).max(2);
            }

            gl::BindFramebuffer(gl::FRAMEBUFFER, 0);
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        let nw = w.max(2);
        let nh = h.max(2);
        if nw != self.width || nh != self.height {
            self.alloc_targets(nw, nh);
        }
    }

    pub fn bind_hdr(&self) {
        if !self.initialized {
            return;
        }
        unsafe {
            gl::BindFramebuffer(gl::FRAMEBUFFER, self.hdr_fbo);
            gl::Viewport(0, 0, self.width as i32, self.height as i32);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_sky_dome(
        &self,
        view: Mat4,
        proj: Mat4,
        cam_pos: Vec3,
        cam_forward: Vec3,
        near_clip: f32,
        sun_dir: Vec3,
        sky_horizon: Vec3,
        sun_color: Vec3,
        ambient_color: Vec3,
        light_intensity: f32,
        glass_quality: i32,
        num_cam_media: i32,
        cam_med_min: &[f32],
        cam_med_max: &[f32],
        cam_med_col: &[f32],
        cam_med_params: &[f32],
    ) {
        if !self.initialized {
            return;
        }
        let inv_vp = (proj * view).inverse();
        self.sky_shader.bind();
        self.sky_shader.set_mat4("uInvViewProj", &inv_vp);
        self.sky_shader.set_vec3("uCamPos", cam_pos);
        self.sky_shader.set_vec3("uCamForward", cam_forward);
        self.sky_shader.set_f32("uNearClip", near_clip);
        self.sky_shader.set_vec3("uSunDir", sun_dir);
        self.sky_shader.set_vec3("uSkyHorizon", sky_horizon);
        self.sky_shader.set_vec3("uSunColor", sun_color);
        self.sky_shader.set_vec3("uAmbientColor", ambient_color);
        self.sky_shader.set_f32("uLightIntensity", light_intensity);
        self.sky_shader.set_i32("uGlassQuality", glass_quality);
        self.sky_shader.set_i32("uNumCamMedia", num_cam_media);
        if num_cam_media > 0 {
            self.sky_shader.set_vec3_array("uCamMedMin", num_cam_media, cam_med_min);
            self.sky_shader.set_vec3_array("uCamMedMax", num_cam_media, cam_med_max);
            self.sky_shader.set_vec4_array("uCamMedColor", num_cam_media, cam_med_col);
            self.sky_shader.set_vec4_array("uCamMedParams", num_cam_media, cam_med_params);
        }

        unsafe {
            gl::Disable(gl::DEPTH_TEST);
            gl::DepthMask(gl::FALSE);
            gl::Disable(gl::CULL_FACE);
            gl::Disable(gl::BLEND);
            gl::BindVertexArray(self.empty_vao);
            gl::DrawArrays(gl::TRIANGLES, 0, 3);
            gl::BindVertexArray(0);
            gl::Enable(gl::CULL_FACE);
            gl::DepthMask(gl::TRUE);
            gl::Enable(gl::DEPTH_TEST);
        }
    }

    pub fn render_to_screen(
        &self,
        screen_w: u32,
        screen_h: u32,
        is_creative: bool,
        bloom_strength: f32,
        enable_fxaa: bool,
    ) {
        self.render_to_fbo(
            0,
            screen_w.max(2),
            screen_h.max(2),
            is_creative,
            bloom_strength,
            enable_fxaa,
        );
    }

    pub fn render_to_fbo(
        &self,
        target_fbo: u32,
        target_w: u32,
        target_h: u32,
        is_creative: bool,
        bloom_strength: f32,
        enable_fxaa: bool,
    ) {
        if !self.initialized {
            return;
        }
        let out_w = target_w.max(2);
        let out_h = target_h.max(2);
        unsafe {
            gl::Disable(gl::DEPTH_TEST);
            gl::DepthMask(gl::FALSE);
            gl::Disable(gl::CULL_FACE);
            gl::Disable(gl::BLEND);
            gl::BindVertexArray(self.empty_vao);

            if bloom_strength > 0.005 {
                // 1. Prefilter -> bloom mip 0
                let (bw0, bh0) = self.bloom_sizes[0];
                gl::BindFramebuffer(gl::FRAMEBUFFER, self.bloom_fbos[0]);
                gl::Viewport(0, 0, bw0 as i32, bh0 as i32);
                self.prefilter_shader.bind();
                gl::ActiveTexture(gl::TEXTURE0);
                gl::BindTexture(gl::TEXTURE_2D, self.hdr_tex);
                self.prefilter_shader.set_i32("uSrcTex", 0);
                self.prefilter_shader
                    .set_vec2("uTexelSize", glam::Vec2::new(1.0 / self.width as f32, 1.0 / self.height as f32));
                gl::DrawArrays(gl::TRIANGLES, 0, 3);

                // 2. Downsample chain (0 -> 1 -> 2 -> 3 -> 4)
                self.downsample_shader.bind();
                self.downsample_shader.set_i32("uSrcTex", 0);
                for i in 1..BLOOM_MIPS {
                    let (pw, ph) = self.bloom_sizes[i - 1];
                    let (cw, ch) = self.bloom_sizes[i];
                    gl::BindFramebuffer(gl::FRAMEBUFFER, self.bloom_fbos[i]);
                    gl::Viewport(0, 0, cw as i32, ch as i32);
                    gl::BindTexture(gl::TEXTURE_2D, self.bloom_texs[i - 1]);
                    self.downsample_shader
                        .set_vec2("uTexelSize", glam::Vec2::new(1.0 / pw as f32, 1.0 / ph as f32));
                    gl::DrawArrays(gl::TRIANGLES, 0, 3);
                }

                // 3. Upsample additive blend chain (4 -> 3 -> 2 -> 1 -> 0)
                gl::Enable(gl::BLEND);
                gl::BlendFunc(gl::ONE, gl::ONE);
                self.upsample_shader.bind();
                self.upsample_shader.set_i32("uSrcTex", 0);
                for i in (0..(BLOOM_MIPS - 1)).rev() {
                    let (sw, sh) = self.bloom_sizes[i + 1];
                    let (dw, dh) = self.bloom_sizes[i];
                    gl::BindFramebuffer(gl::FRAMEBUFFER, self.bloom_fbos[i]);
                    gl::Viewport(0, 0, dw as i32, dh as i32);
                    gl::BindTexture(gl::TEXTURE_2D, self.bloom_texs[i + 1]);
                    self.upsample_shader
                        .set_vec2("uTexelSize", glam::Vec2::new(1.0 / sw as f32, 1.0 / sh as f32));
                    gl::DrawArrays(gl::TRIANGLES, 0, 3);
                }
                gl::Disable(gl::BLEND);
            }

            // 4. Composite HDR + Bloom -> PBR Neutral Tone Mapping + FXAA + Gamma 2.2 -> Target FBO
            gl::BindFramebuffer(gl::FRAMEBUFFER, target_fbo);
            gl::Viewport(0, 0, out_w as i32, out_h as i32);
            self.composite_shader.bind();
            gl::ActiveTexture(gl::TEXTURE0);
            gl::BindTexture(gl::TEXTURE_2D, self.hdr_tex);
            gl::ActiveTexture(gl::TEXTURE1);
            gl::BindTexture(gl::TEXTURE_2D, self.bloom_texs[0]);
            self.composite_shader.set_i32("uHdrTex", 0);
            self.composite_shader.set_i32("uBloomTex", 1);
            self.composite_shader
                .set_vec2("uInvScreenSize", glam::Vec2::new(1.0 / self.width as f32, 1.0 / self.height as f32));
            self.composite_shader.set_i32("uIsCreative", if is_creative { 1 } else { 0 });
            self.composite_shader.set_f32("uBloomStrength", bloom_strength);
            self.composite_shader.set_i32("uEnableFXAA", if enable_fxaa { 1 } else { 0 });
            gl::DrawArrays(gl::TRIANGLES, 0, 3);

            gl::ActiveTexture(gl::TEXTURE0);
            gl::BindVertexArray(0);
            gl::Enable(gl::CULL_FACE);
            gl::DepthMask(gl::TRUE);
            gl::Enable(gl::DEPTH_TEST);
        }
    }

    pub fn delete(&mut self) {
        if self.initialized && gl::DeleteFramebuffers::is_loaded() {
            unsafe {
                gl::DeleteFramebuffers(1, &self.hdr_fbo);
                gl::DeleteTextures(1, &self.hdr_tex);
                gl::DeleteRenderbuffers(1, &self.hdr_rbo);
                gl::DeleteFramebuffers(BLOOM_MIPS as i32, self.bloom_fbos.as_ptr());
                gl::DeleteTextures(BLOOM_MIPS as i32, self.bloom_texs.as_ptr());
                gl::DeleteVertexArrays(1, &self.empty_vao);
            }
            self.initialized = false;
        }
        self.sky_shader.delete();
        self.prefilter_shader.delete();
        self.downsample_shader.delete();
        self.upsample_shader.delete();
        self.composite_shader.delete();
    }
}

impl Drop for PostProcessPipeline {
    fn drop(&mut self) {
        self.delete();
    }
}