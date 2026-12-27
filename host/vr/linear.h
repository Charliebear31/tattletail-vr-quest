// Linear lighting. Tattletail is a linear colour space project (ProjectSettings m_ActiveColorSpace 1), while the
// shader library shared with the flat ports is written for gamma projects. Everything drawn into the eyes (and into
// camera pictures such as TV screens) is therefore shaded with these linear versions of the same shaders: pictures
// are decoded by the sampler (sRGB textures), colours of materials, lights and vertices are decoded here, the
// Standard lighting uses Unity's linear constants, and light adds up as light.
#pragma once
#include <math.h>

static float lin1(float c) {
    // Mathf.GammaToLinearSpace
    if (c <= 0.0f) return 0.0f;
    if (c == 1.0f) return 1.0f;
    if (c <= 0.04045f) return c / 12.92f;
    if (c < 1.0f) return powf((c + 0.055f) / 1.055f, 2.4f);
    return powf(c, 2.2f);
}
static void lin3(float* c) { c[0] = lin1(c[0]); c[1] = lin1(c[1]); c[2] = lin1(c[2]); }

// u_globals that hold colours: sun, ambient, fog, sky x2, probe, the pixel lights.
static const int k_lin_globals[] = { 1, 2, 3, 5, 6, 15, 17, 27, 34, 41, 48 };

// What differs between Unity's gamma and linear shading (UnityStandardBRDF / UnityStandardUtils / UnityCG).
static const char* const k_lin_fs[][2] = {
    { "return max(1.055 * exp2(log2(max(c, vec3(0.0))) * 0.416667) - 0.055, vec3(0.0));", "return max(c, vec3(0.0));" },
    { "sqrt(max(V * D * 3.141593, 1e-4)) * nl;", "max(V * D * 3.141593 * nl, 0.0);" },
    { "1.0 - 0.28 * a * pr;", "1.0 / (a * a + 1.0);" },
    { "vec3(0.220916)", "vec3(0.04)" },
    { "0.779084 - metallic * 0.779084", "0.96 - metallic * 0.96" },
    { "d * 2.0, detailMask", "d * 4.594794, detailMask" }, // unity_ColorSpaceDouble
};

// Which u_params of a shader are colours: the `#define _Name u_params[n]` lines the shader generator writes.
static uint32_t lin_params(int id, const char* vs, const char* fs) {
    if (id < 5) return 1u;                 // the engine's own: params[0] is the colour
    if (id == JG_SHADER_GHOST) return 0;   // already linear (vr_player.rs)
    if (id == JG_SHADER_UI_SDF) return 1u | 4u;
    if (id >= JG_SHADER_GLTF_LIT) return 1u;
    static const char* const names[] = { "_Color", "_FaceColor", "_OutlineColor", "_UnderlayColor", "_FogColor", "_EmissionColor",
                                         "_SpecColor", "_TintColor", "_FurColor", "_TopColor", "_BottomColor" };
    uint32_t mask = 0;
    for (int s = 0; s < 2; s++)
        for (unsigned k = 0; k < sizeof(names) / sizeof(names[0]); k++) {
            char d[64];
            snprintf(d, sizeof(d), "#define %s u_params[", names[k]);
            const char* p = strstr(s ? fs : vs, d);
            if (!p) continue;
            int n = atoi(p + strlen(d));
            const char* e = strchr(p + strlen(d), ']');
            if (e && e[1] == '\n' && n >= 0 && n < 16) mask |= 1u << n;
        }
    return mask;
}

// ------------------------------------------------------------------ ACES
// The game's grading profile uses the ACES tonemapper of Unity's post-processing stack v1 (ACES.cginc, the fitted
// RRT + ODT), baked like there into a table: here from log2 of the exposed colour to linear display colour.

typedef struct { float x, y, z; } C3;
static C3 mul3(const float m[9], C3 c) {
    C3 r = { m[0] * c.x + m[1] * c.y + m[2] * c.z, m[3] * c.x + m[4] * c.y + m[5] * c.z, m[6] * c.x + m[7] * c.y + m[8] * c.z };
    return r;
}
static float max2(float a, float b) { return a > b ? a : b; }
static float min2(float a, float b) { return a < b ? a : b; }

static C3 aces_tonemap(C3 rgb) {
    static const float to_ap0[9] = { 0.4397010f, 0.3829780f, 0.1773350f, 0.0897923f, 0.8134230f, 0.0967616f, 0.0175440f, 0.1115440f, 0.8707040f };
    static const float ap0_ap1[9] = { 1.4514393161f, -0.2365107469f, -0.2149285693f, -0.0765537734f, 1.1762296998f, -0.0996759264f, 0.0083161484f, -0.0060324498f, 0.9977163014f };
    static const float ap1_xyz[9] = { 0.6624541811f, 0.1340042065f, 0.1561876870f, 0.2722287168f, 0.6740817658f, 0.0536895174f, -0.0055746495f, 0.0040607335f, 1.0103391003f };
    static const float xyz_ap1[9] = { 1.6410233797f, -0.3248032942f, -0.2364246952f, -0.6636628587f, 1.6153315917f, 0.0167563477f, 0.0117218943f, -0.0082844420f, 0.9883948585f };
    static const float d60_d65[9] = { 0.98722400f, -0.00611327f, 0.0159533f, -0.00759836f, 1.00186000f, 0.0053302f, 0.00307257f, -0.00509595f, 1.0816800f };
    static const float xyz_709[9] = { 3.2409699419f, -1.5373831776f, -0.4986107603f, -0.9692436363f, 1.8759675015f, 0.0415550574f, 0.0556300797f, -0.2039769589f, 1.0569715142f };
    C3 a = mul3(to_ap0, rgb);
    // Glow
    float hi = max2(a.x, max2(a.y, a.z)), lo = min2(a.x, min2(a.y, a.z));
    float sat = (max2(hi, 1e-4f) - max2(lo, 1e-4f)) / max2(hi, 1e-2f);
    float chroma = sqrtf(max2(a.z * (a.z - a.y) + a.y * (a.y - a.x) + a.x * (a.x - a.z), 0.0f));
    float yc = (a.z + a.y + a.x + 1.75f * chroma) / 3.0f;
    float q = (sat - 0.4f) / 0.2f;
    float t = max2(1.0f - fabsf(q * 0.5f), 0.0f);
    float s = (1.0f + (q < 0.0f ? -1.0f : 1.0f) * (1.0f - t * t)) * 0.5f;
    float gain = 0.05f * s, mid = 0.08f;
    float glow = yc <= 2.0f / 3.0f * mid ? gain : yc >= 2.0f * mid ? 0.0f : gain * (mid / yc - 0.5f);
    a.x *= 1.0f + glow; a.y *= 1.0f + glow; a.z *= 1.0f + glow;
    // Red modifier
    float hue = 0.0f;
    if (!(a.x == a.y && a.y == a.z)) hue = 57.29577951f * atan2f(sqrtf(3.0f) * (a.y - a.z), 2.0f * a.x - a.y - a.z);
    if (hue < -180.0f) hue += 360.0f; else if (hue > 180.0f) hue -= 360.0f;
    float w = 1.0f - fabsf(2.0f * hue / 135.0f);
    w = w < 0.0f ? 0.0f : w;
    w = w * w * (3.0f - 2.0f * w);
    a.x += w * w * sat * (0.03f - a.x) * (1.0f - 0.82f);
    // RRT, ODT (fit)
    C3 c = mul3(ap0_ap1, a);
    c.x = max2(c.x, 0.0f); c.y = max2(c.y, 0.0f); c.z = max2(c.z, 0.0f);
    float y = 0.2722287168f * c.x + 0.6740817658f * c.y + 0.0536895174f * c.z;
    float* v = &c.x;
    for (int i = 0; i < 3; i++) {
        float x = y + (v[i] - y) * 0.96f;
        v[i] = (x * (278.5085f * x + 10.7772f)) / (x * (293.6045f * x + 88.7122f) + 80.6889f);
    }
    // Dark to dim surround
    C3 xyz = mul3(ap1_xyz, c);
    float sum = max2(xyz.x + xyz.y + xyz.z, 1e-4f), cx = xyz.x / sum, cy = max2(xyz.y / sum, 1e-4f);
    float yy = powf(max2(xyz.y, 0.0f), 0.9811f);
    xyz.x = yy / cy * cx; xyz.z = yy / cy * (1.0f - cx - cy); xyz.y = yy;
    c = mul3(xyz_ap1, xyz);
    y = 0.2722287168f * c.x + 0.6740817658f * c.y + 0.0536895174f * c.z;
    for (int i = 0; i < 3; i++) v[i] = y + (v[i] - y) * 0.93f;
    c = mul3(xyz_709, mul3(d60_d65, mul3(ap1_xyz, c)));
    for (int i = 0; i < 3; i++) v[i] = v[i] < 0.0f ? 0.0f : v[i] > 1.0f ? 1.0f : v[i];
    return c;
}

// Shader side: vec3 u = (log2(c + 0.001) + 9.9657843) / 16.0, texel centres of a LUT_N cube.
#define LUT_N 40
static GLuint aces_lut(void) {
    float* px = (float*)malloc(sizeof(float) * 4 * LUT_N * LUT_N * LUT_N);
    float in[LUT_N];
    for (int i = 0; i < LUT_N; i++) in[i] = max2(exp2f((float)i / (LUT_N - 1) * 16.0f - 9.9657843f) - 0.001f, 0.0f);
    float* o = px;
    for (int b = 0; b < LUT_N; b++)
        for (int g = 0; g < LUT_N; g++)
            for (int r = 0; r < LUT_N; r++) {
                C3 c = { in[r], in[g], in[b] };
                c = aces_tonemap(c);
                *o++ = c.x; *o++ = c.y; *o++ = c.z; *o++ = 1.0f;
            }
    GLuint t;
    glGenTextures(1, &t);
    glBindTexture(GL_TEXTURE_3D, t);
    glTexImage3D(GL_TEXTURE_3D, 0, GL_RGBA16F, LUT_N, LUT_N, LUT_N, 0, GL_RGBA, GL_FLOAT, px);
    glTexParameteri(GL_TEXTURE_3D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_3D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_3D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_3D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_3D, GL_TEXTURE_WRAP_R, GL_CLAMP_TO_EDGE);
    glBindTexture(GL_TEXTURE_3D, 0);
    free(px);
    return t;
}
