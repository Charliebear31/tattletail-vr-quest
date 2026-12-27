// Stereo renderer: single-pass (GL_OVR_multiview2) drawing of the core's command list. Based on host/pc/gfx_gl.c.
// Target 0 = the eyes (two-layer HDR array), 2 = the flat menu/HUD layer, 3 = the full-view shade layer
// (fades, eyelids); off-screen targets (TV cameras, shadow atlas) are ordinary 2D textures.
#include "gl_vr.h"
#include "gfx_vr.h"
#include "../jg_core.h"
#include "../shaders.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "linear.h"

#define TEX_DATA 16u // host.rs: a picture of numbers (normal map, mask), not of colours
#ifndef GL_TEXTURE_SRGB_DECODE_EXT
#define GL_TEXTURE_SRGB_DECODE_EXT 0x8A48
#define GL_DECODE_EXT 0x8A49
#define GL_SKIP_DECODE_EXT 0x8A4A
#endif
#define GL_FB_SRGB 0x8DB9

#ifndef __ANDROID__
#define GL_VR_DEF(type, name) type jg_##name;
GL_VR_FUNCS(GL_VR_DEF)
#undef GL_VR_DEF
#endif

#define OP_STEREO_VIEW 7
#define OP_GRADE 8
#define SHADER_RIM 18u // NORMAL_EXTRUSION: only the use-highlight draws with it (core/src/engine/outline.rs)
#define SHADER_PORTAL 77
#define SHADER_SHARD 78
#define JG_BOUNCE "0.08" // strength of the bounced-light stand-in
#define JG_SUN_BOUNCE "0.08" // the same for the sun: without it walls facing away from it are black by day

static PFN_fbMultiview p_multiview;
static PFN_fbMultiviewMs p_multiview_ms;

typedef struct { GLuint vao, vbo, ibo; uint32_t nidx; int used; } Mesh;
typedef struct { GLuint tex, fbo, depth; int used, rt, w, h, half, srgb, raw, stale; } Tex; // raw: sampled without decoding
typedef struct {
    GLuint prog;
    int built;
    GLint proj, view, model, params, globals, cam;
    uint32_t tex_mask;                 // the texture units it reads
    uint32_t view_stamp, globals_stamp; // what its uniforms hold (gfx_frame sends them when they change)
    uint32_t colours;                  // linear versions: which u_params are colours
} Prog;

#define MAX_MESHES 65536
#define MAX_TEX 8192
static Mesh g_meshes[MAX_MESHES];
static Tex g_tex[MAX_TEX];
enum { V_FLAT, V_EYES, V_PICTURE };    // gamma, one view (menus, shadow maps); linear, both eyes; linear, one view
static Prog g_progs[JG_NUM_SHADERS][3];
static GLuint g_white;
static int g_w = 1280, g_h = 720;
static int g_eye_w, g_eye_h, g_msaa = 1;
static GLuint g_eye_tex, g_eye_depth, g_eye_fbo;
static GLuint g_layer_tex[2], g_layer_fbo[2], g_layer_depth; // targets 2 and 3
static GLuint g_grab_tex, g_grab_fbo, g_read_fbo;
static GLuint g_out_fbo, g_panel_tex;
static GLuint g_post_prog, g_quad_prog, g_shade_prog;
static GLint g_post_grade, g_post_vig, g_post_vigc, g_post_misc, g_post_tape, g_post_lens, g_post_vhs;
static GLuint g_lut;
static GLint g_quad_mvp, g_quad_color, g_quad_mode, g_quad_pts;
static GLint g_shade_linear;
static GLuint g_quad_vao, g_quad_vbo;
static GfxEye g_eyes[2];
static float g_grade[48]; // [20..23] bloom curve (t - knee, 2 knee, 0.25 / knee, t), [24] bloom intensity
// Bloom: the eyes' bright parts at a quarter, blurred at an eighth (as the flat game's post pass), two layers.
static GLuint g_bloom_tex[3], g_bloom_fbo, g_bright_prog, g_blur_prog;
static GLuint g_smear_tex[2][2], g_smear_fbo[2], g_smear_prog; // [n][0] the trail, [n][1] that frame's picture
static int g_smear_at, g_smear_live;
static GLint g_smear_p, g_smear_c, g_post_screen;
static GLint g_bright_curve, g_bright_texel, g_blur_step;
static int g_have_grade;
static uint32_t g_frame_count;

static void gl_log(const char* what) {
    GLenum e = glGetError();
    static int told;
    if (e && told++ < 30) { char m[96]; snprintf(m, sizeof(m), "GL error 0x%x after %s", e, what); plat_log(0, m); }
}

// ------------------------------------------------------------------ shaders

static const char* g_glsl_head;

static GLuint compile_parts(GLenum type, const char* const* parts, int n, const char* what) {
    GLuint s = glCreateShader(type);
    glShaderSource(s, n, parts, NULL);
    glCompileShader(s);
    GLint ok = 0;
    glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
    if (!ok) {
        char log[1536], m[1700];
        glGetShaderInfoLog(s, sizeof(log), NULL, log);
        snprintf(m, sizeof(m), "shader compile failed (%s):\n%s", what, log);
        plat_log(0, m);
        glDeleteShader(s);
        return 0;
    }
    return s;
}

static GLuint link_prog(GLuint vs, GLuint fs, const char* what) {
    if (!vs || !fs) return 0;
    GLuint p = glCreateProgram();
    glAttachShader(p, vs);
    glAttachShader(p, fs);
    glBindAttribLocation(p, 0, "a_pos");
    glBindAttribLocation(p, 1, "a_normal");
    glBindAttribLocation(p, 2, "a_uv");
    glBindAttribLocation(p, 3, "a_color");
    glLinkProgram(p);
    glDeleteShader(vs);
    glDeleteShader(fs);
    GLint ok = 0;
    glGetProgramiv(p, GL_LINK_STATUS, &ok);
    if (!ok) {
        char log[1536], m[1700];
        glGetProgramInfoLog(p, sizeof(log), NULL, log);
        snprintf(m, sizeof(m), "program link failed (%s):\n%s", what, log);
        plat_log(0, m);
        glDeleteProgram(p);
        return 0;
    }
    return p;
}

// Replaces every `from` in `src` (malloc'd result).
static char* replaced(const char* src, const char* from, const char* to) {
    size_t lf = strlen(from), lt = strlen(to), n = 0;
    for (const char* p = strstr(src, from); p; p = strstr(p + lf, from)) n++;
    char* out = (char*)malloc(strlen(src) + n * (lt + 1) + 1);
    char* o = out;
    const char* p;
    while ((p = strstr(src, from))) {
        memcpy(o, src, (size_t)(p - src));
        o += p - src;
        memcpy(o, to, lt);
        o += lt;
        src = p + lf;
    }
    strcpy(o, src);
    return out;
}

// Speed measurements on the headset (main_quest.c, file test_gfx): parts of the pixel shaders switched off.
char gfx_vr_test[128];
float gfx_vr_fovea = 8.0f; // foveate() strength

static GLuint build_shader(int id, GLenum type, int stereo, int linear) {
    const char* src = type == GL_VERTEX_SHADER ? jg_vs_source(id) : jg_fs_source(id);
#ifdef __ANDROID__
    if (type == GL_FRAGMENT_SHADER)
        src = replaced(src, "vec2 w0 = 0.5 * (0.5 - s) * (0.5 - s);",
                       "vec2 g0 = floor(t), fr = t - g0, gc = (g0 + 1.0) / size;\n"
                       "    vec4 lt = step(vec4(dist), textureGather(u_tex8, gc, 0) + textureGather(u_tex8, gc, 1) * k.y);\n"
                       "    return mix(mix(lt.w, lt.z, fr.x), mix(lt.x, lt.y, fr.x), fr.y);\n"
                       "    vec2 w0 = 0.5 * (0.5 - s) * (0.5 - s);");
#endif
    // Room reflections (render.rs probes): the Standard shader's flat reflection colour becomes the probe's room
    // picture (slot 11: six faces in 3 x 2), box projected, blurrier for rougher surfaces.
    if (type == GL_FRAGMENT_SHADER && strstr(src, "vec3 giSpec = _GLOSSYREFLECTIONS_OFF ? vec3(0.0) : u_globals[15].rgb;")) {
        src = replaced(src, "vec3 giSpec = _GLOSSYREFLECTIONS_OFF ? vec3(0.0) : u_globals[15].rgb;",
                       "vec3 giSpec = _GLOSSYREFLECTIONS_OFF ? vec3(0.0) : jg_refl(n, viewDir, smoothness);");
        src = replaced(src, "vec4 jg_std_finish(",
                       "uniform sampler2D u_tex11;\n"
                       "vec3 jg_refl(vec3 n, vec3 viewDir, float smoothness) {\n"
                       "    vec4 pp = u_globals[58];\n"
                       "    if (pp.w <= 0.0) return u_globals[15].rgb;\n"
                       "    vec3 d = reflect(-viewDir, n);\n"
                       "    if (u_globals[59].w > 0.5) {\n"
                       "        vec3 inv = 1.0 / d;\n"
                       "        vec3 t = max((u_globals[60].xyz - v_world) * inv, (u_globals[59].xyz - v_world) * inv);\n"
                       "        d = v_world + d * min(min(t.x, t.y), t.z) - pp.xyz;\n"
                       "    }\n"
                       "    vec3 a = abs(d);\n"
                       "    vec2 q; float face; float major;\n"
                       "    if (a.x >= a.y && a.x >= a.z) { major = a.x; face = d.x > 0.0 ? 0.0 : 1.0; q = vec2(d.x > 0.0 ? -d.z : d.z, d.y); }\n"
                       "    else if (a.y >= a.z) { major = a.y; face = d.y > 0.0 ? 2.0 : 3.0; q = vec2(d.x, d.y > 0.0 ? -d.z : d.z); }\n"
                       "    else { major = a.z; face = d.z > 0.0 ? 4.0 : 5.0; q = vec2(d.z > 0.0 ? d.x : -d.x, d.y); }\n"
                       "    float rough = 1.0 - smoothness;\n"
                       "    float lod = clamp(rough * (1.7 - 0.7 * rough) * 6.0 - 1.0, 0.0, 4.0);\n"
                       "    float m = 0.5 * exp2(ceil(lod)) / 64.0;\n"
                       "    vec2 uv = clamp(q / major * 0.5 + 0.5, m, 1.0 - m);\n"
                       "    vec2 at = vec2((mod(face, 3.0) + uv.x) / 3.0, ((face < 3.0 ? 1.0 : 0.0) + uv.y) * 0.5);\n"
                       "    return textureLod(u_tex11, at, lod).rgb * pp.w;\n"
                       "}\n"
                       "vec4 jg_std_finish(");
    }
    // The third and fourth pixel light (render.rs ObjLights), after the shader library's two; u_globals is longer for them.
    src = replaced(src, "u_globals[40];", "u_globals[61];");
    if (type == GL_FRAGMENT_SHADER) {
        // The PC game's bounced light (Enlighten realtime GI, indirect output 4; its ambient light is zero): each
        // lamp (not the flashlight and other beams) lights what is in its range a little from all sides.
        src = replaced(src, "vec3 jg_add_light(",
            "float jg_fill(vec4 lp, vec4 fwd, vec3 world) {\n"
            "    if (lp.w <= 0.0 || fwd.w > 0.0) return 0.0;\n"
            "    vec3 d = lp.xyz - world;\n"
            "    float w = clamp(1.0 - dot(d, d) * lp.w, 0.0, 1.0);\n"
            "    return w * w;\n"
            "}\n"
            "vec3 jg_bounce(vec3 world) {\n"
            "    return " JG_BOUNCE " * (u_globals[17].rgb * jg_fill(u_globals[16], u_globals[28], world)\n"
            "         + u_globals[34].rgb * jg_fill(u_globals[33], u_globals[35], world)\n"
            "         + u_globals[41].rgb * jg_fill(u_globals[40], u_globals[42], world)\n"
            "         + u_globals[48].rgb * jg_fill(u_globals[47], u_globals[49], world))\n"
            "         + " JG_SUN_BOUNCE " * u_globals[1].rgb;\n"
            "}\n"
            "vec3 jg_add_light(");
        src = replaced(src, "u_globals[38], u_globals[39]);\n}\n",
            "u_globals[38], u_globals[39])\n"
            "         + jg_add_light(diffColor, specColor, oneMinusReflectivity, smoothness, n, viewDir, world, u_globals[40], u_globals[41].rgb, u_globals[42], u_globals[43], u_globals[44], u_globals[45], u_globals[46])\n"
            "         + jg_add_light(diffColor, specColor, oneMinusReflectivity, smoothness, n, viewDir, world, u_globals[47], u_globals[48].rgb, u_globals[49], u_globals[50], u_globals[51], u_globals[52], u_globals[53])\n"
            "         + diffColor * jg_bounce(world);\n}\n");
        src = replaced(src, "u_globals[38], u_globals[39]);\n    return c;",
            "u_globals[38], u_globals[39]);\n"
            "    c += albedo * jg_lambert_light(n, world, u_globals[40], u_globals[41].rgb, u_globals[42], u_globals[43], u_globals[44], u_globals[45], u_globals[46]);\n"
            "    c += albedo * jg_lambert_light(n, world, u_globals[47], u_globals[48].rgb, u_globals[49], u_globals[50], u_globals[51], u_globals[52], u_globals[53]);\n"
            "    c += albedo * jg_bounce(world);\n"
            "    return c;");
    }
    if (type == GL_FRAGMENT_SHADER) {
        // Point lights with a pattern (core builtin.rs): fwd.w < 0; the cookie's alpha, one face for all six sides.
        src = replaced(src, "uniform sampler2D u_tex8;\n",
            "uniform sampler2D u_tex8;\n"
            "uniform sampler2D u_tex9;\n"
            "uniform sampler2D u_tex10;\n"
            "float jg_cookie(vec3 d, vec3 f, vec3 r, vec3 u) {\n"
            "    vec3 l = vec3(dot(d, r), dot(d, u), dot(d, f)), a = abs(l);\n"
            "    vec2 q = a.x >= a.y && a.x >= a.z ? l.zy / max(a.x, 1e-4) : a.y >= a.z ? l.xz / max(a.y, 1e-4) : l.xy / max(a.z, 1e-4);\n"
            "    return textureLod(u_tex9, vec2(q.x * 0.5 + 0.5, (q.y * 0.49 + 0.5) / 6.0), 0.0).a;\n"
            "}\n");
        src = replaced(src, "if (up.w > 0.0 && atten > 0.0) atten *=",
            "if (fwd.w < 0.0 && atten > 0.0) atten *= jg_cookie(-dl, fwd.xyz, right.xyz, up.xyz);\n"
            "    if (up.w > 0.0 && atten > 0.0) atten *=");
        // Spot lights with their own pattern (right.w 2: slot 10, 3: slot 9).
        src = replaced(src, "float r = right.w > 0.5 ?", "float r = right.w > 0.5 && right.w < 1.5 ?");
        src = replaced(src, "atten *= z > 0.0 ? beam : 0.0;",
            "if (right.w > 1.5) beam = length(q) < 1.0 ? (right.w < 2.5 ? textureLod(u_tex10, q * 0.5 + 0.5, 0.0).a\n"
            "            : textureLod(u_tex9, q * 0.5 + 0.5, 0.0).a) : 0.0;\n"
            "        atten *= z > 0.0 ? beam : 0.0;");
        // Sun shadows (core shadows.rs sun_uniforms): one 2048 map in the atlas at (0, 1024); [57].w is the strength.
        if (strstr(src, "uniform sampler2D u_tex8;\n")) {
            src = replaced(src, "uniform sampler2D u_tex8;\n",
                "uniform sampler2D u_tex8;\n"
                "float jg_sun(vec3 world) {\n"
                "    vec4 p = u_globals[54], f = u_globals[55], r = u_globals[56], u = u_globals[57];\n"
                "    if (u.w <= 0.0) return 1.0;\n"
                "    vec3 d = world - p.xyz;\n"
                "    vec2 q = vec2(dot(d, r.xyz), dot(d, u.xyz)) * f.w / max(dot(d, f.xyz), 0.0001);\n"
                "    if (max(abs(q.x), abs(q.y)) > 0.995) return 1.0;\n"
                "    float dist = (length(d) - 0.15) * sqrt(p.w);\n"
                "    vec2 uv = (q * 0.5 + 0.5) * (2048.0 / 3072.0), e = vec2(0.5 / 3072.0, 0.0), k = vec2(1.0, 1.0 / 255.0);\n"
                "    float lit = step(dist, dot(textureLod(u_tex8, uv + e.xx, 0.0).rg, k)) + step(dist, dot(textureLod(u_tex8, uv - e.xx, 0.0).rg, k))\n"
                "              + step(dist, dot(textureLod(u_tex8, uv + vec2(e.x, -e.x), 0.0).rg, k)) + step(dist, dot(textureLod(u_tex8, uv + vec2(-e.x, e.x), 0.0).rg, k));\n"
                "    return mix(1.0 - u.w, 1.0, lit * 0.25);\n"
                "}\n");
            src = replaced(src, "u_globals[1].rgb, jg_sh9(n) * occlusion", "u_globals[1].rgb * jg_sun(world), jg_sh9(n) * occlusion");
            src = replaced(src, "albedo * u_globals[1].rgb * max", "albedo * u_globals[1].rgb * jg_sun(world) * max");
            src = replaced(src, "u_globals[0].xyz, u_globals[1].rgb,\n", "u_globals[0].xyz, u_globals[1].rgb * jg_sun(v_world),\n");
            src = replaced(src, "u_globals[1].rgb * nl;", "u_globals[1].rgb * jg_sun(v_world) * nl;");
            src = replaced(src, "a.rgb * u_globals[1].rgb * (", "a.rgb * u_globals[1].rgb * jg_sun(v_world) * (");
        }
        // Lamp shadows (core shadows.rs): the atlas holds a block per light; up.w is 2 * block + strength.
        src = replaced(src, "mix(1.0 - up.w, 1.0, jg_shadow(", "mix(1.0 - mod(up.w, 2.0), 1.0, jg_shadow(");
        src = replaced(src, "vec2 size = vec2(1536.0, 1024.0);",
            "float sl = floor(up.w * 0.5);\n"
            "    vec2 so = vec2(0.0), sb = vec2(1536.0, 1024.0);\n"
            "    if (sl >= 5.0) { float n = sl - 5.0; so = vec2(mod(n, 4.0) * 768.0, 1024.0 + floor(n * 0.25) * 512.0); sb = vec2(768.0, 512.0); }\n"
            "    else if (sl >= 1.0) { float n = sl - 1.0; so = vec2(1536.0 + mod(n, 2.0) * 768.0, floor(n * 0.5) * 512.0); sb = vec2(768.0, 512.0); }\n"
            "    vec2 size = vec2(3072.0);\n"
            "    uv = vec2(so.x + uv.x * sb.x, size.y - so.y - sb.y + uv.y * sb.y) / size;");
    }
    if (linear && type == GL_FRAGMENT_SHADER)
        for (unsigned k = 0; k < sizeof(k_lin_fs) / sizeof(k_lin_fs[0]); k++) src = replaced(src, k_lin_fs[k][0], k_lin_fs[k][1]);
    if (linear && type == GL_VERTEX_SHADER && id != JG_SHADER_GHOST) {
        src = replaced(src, "v_color = a_color", "v_color = jg_vl(a_color)");
        src = replaced(src, "in vec3 a_pos;", "in vec3 a_pos;\nvec4 jg_vl(vec4 c) { vec3 s = max(c.rgb, vec3(0.0)); return vec4(mix(s / 12.92, pow((s + 0.055) / 1.055, vec3(2.4)), step(0.04045, s)), c.a); }\n");
    }
    // A blended material may boost its alpha past 1 (the toy's hair): keep the blend in range.
    if (type == GL_FRAGMENT_SHADER) src = replaced(src, "outA = alpha;", "outA = clamp(alpha, 0.0, 1.0);");
    if (type == GL_FRAGMENT_SHADER && gfx_vr_test[0]) {
        if (strstr(gfx_vr_test, "noshadow")) src = replaced(src, "up.w > 0.0 && atten > 0.0", "false");
        if (strstr(gfx_vr_test, "nopoint")) src = replaced(src, "if (lp.w <= 0.0) return", "if (true) return");
        if (strstr(gfx_vr_test, "nofog")) src = replaced(src, "if (u_globals[22].w < 0.5) return c;", "return c;");
    }
    char what[48];
    snprintf(what, sizeof(what), "shader %d %s %s", id, type == GL_VERTEX_SHADER ? "vs" : "fs", stereo ? "stereo" : "mono");
    if (!stereo) {
        const char* parts[2] = { g_glsl_head, src };
        return compile_parts(type, parts, 2, what);
    }
    char* a = replaced(src, "uniform mat4 u_proj;", "uniform mat4 u_proj_s[2];\n#define u_proj u_proj_s[gl_ViewID_OVR]\n");
    char* b = replaced(a, "uniform mat4 u_view;", "uniform mat4 u_view_s[2];\n#define u_view u_view_s[gl_ViewID_OVR]\n");
    free(a);
    // The kaleidoscope shaders sample a copy of the eyes: one layer per eye.
    if ((id == SHADER_PORTAL || id == SHADER_SHARD) && type == GL_FRAGMENT_SHADER) {
        char* c = replaced(b, "uniform sampler2D u_tex0;", "uniform highp sampler2DArray u_tex0;\n");
        free(b);
        b = replaced(c, "texture(u_tex0, ", "jg_eye(u_tex0, ");
        free(c);
        c = replaced(b, "texture(Refraction, ", "jg_eye(Refraction, ");
        free(b);
        b = replaced(c, "void main()", "vec4 jg_eye(highp sampler2DArray t, vec2 uv) { return texture(t, vec3(uv, float(gl_ViewID_OVR))); }\nvoid main()");
        free(c);
    }
    // #extension must come before any declaration, the precision lines included.
    const char* head = g_glsl_head;
    const char* nl = strchr(head, '\n') + 1;
    char version[32];
    snprintf(version, sizeof(version), "%.*s", (int)(nl - head), head);
    const char* parts5[5] = { version, "#extension GL_OVR_multiview2 : require\n", nl,
        type == GL_VERTEX_SHADER ? "layout(num_views = 2) in;\n" : "", b };
    GLuint s = compile_parts(type, parts5, 5, what);
    free(b);
    return s;
}

static Prog* get_prog(int i, int variant) {
    Prog* p = &g_progs[i][variant];
    int stereo = variant == V_EYES, linear = variant != V_FLAT;
    if (p->built) return p;
    p->built = 1;
    if (!jg_vs_source(i) || !jg_fs_source(i)) return p;
    char what[32];
    snprintf(what, sizeof(what), "%d %s", i, stereo ? "stereo" : "mono");
    p->prog = link_prog(build_shader(i, GL_VERTEX_SHADER, stereo, linear), build_shader(i, GL_FRAGMENT_SHADER, stereo, linear), what);
    if (!p->prog) return p;
    p->colours = linear ? lin_params(i, jg_vs_source(i), jg_fs_source(i)) : 0;
    p->proj = glGetUniformLocation(p->prog, stereo ? "u_proj_s" : "u_proj");
    p->view = glGetUniformLocation(p->prog, stereo ? "u_view_s" : "u_view");
    p->model = glGetUniformLocation(p->prog, "u_model");
    p->params = glGetUniformLocation(p->prog, "u_params");
    p->globals = glGetUniformLocation(p->prog, "u_globals");
    p->cam = glGetUniformLocation(p->prog, "u_cam");
    char n[16];
    glUseProgram(p->prog);
    for (int t = 0; t < JG_MAX_TEX; t++) {
        snprintf(n, sizeof(n), "u_tex%d", t);
        GLint l = glGetUniformLocation(p->prog, n);
        if (l >= 0) { glUniform1i(l, t); p->tex_mask |= 1u << t; }
    }
    return p;
}

// The host's own passes (always stereo).
static GLuint own_prog(const char* vs, const char* fs, const char* what) {
    const char* head = g_glsl_head;
    const char* nl = strchr(head, '\n') + 1;
    char version[32];
    snprintf(version, sizeof(version), "%.*s", (int)(nl - head), head);
    const char* v[5] = { version, "#extension GL_OVR_multiview2 : require\n", nl, "layout(num_views = 2) in;\n", vs };
    const char* f[4] = { version, "#extension GL_OVR_multiview2 : require\n", nl, fs };
    return link_prog(compile_parts(GL_VERTEX_SHADER, v, 5, what), compile_parts(GL_FRAGMENT_SHADER, f, 4, what), what);
}

#define SRGB_DECODE \
    "vec3 jg_to_linear(vec3 s) { return mix(s / 12.92, pow((s + 0.055) / 1.055, vec3(2.4)), step(0.04045, s)); }\n"

static const char* const k_post_vs =
    "out vec2 v_uv;\n"
    "void main() {\n"
    "  vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);\n"
    "  v_uv = p;\n"
    "  gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);\n"
    "}\n";

// The PostProcessing stack's grade (glsl/82_post_uber.glsl) without chromatic aberration and lens dirt, with a
// gentler vignette and grain: what is comfortable in a headset. u_grade = exposure, tonemap, grain, grain luma;
// u_misc = linear output, comfort vignette, time.
static const char* const k_post_fs =
    "uniform highp sampler2DArray u_eyes;\n"
    "uniform highp sampler2DArray u_bloom;\n"
    "uniform highp sampler3D u_lut;\n"
    "uniform sampler2D u_dirt;\n"
    "uniform vec4 u_grade, u_vig, u_vigc, u_misc, u_lens;\n" // u_lens: colour fringes, lens dirt
    "uniform vec4 u_tape[2];\n" // the VHS colour signal: 1 + gamma (0 = off), Y I Q scale; I Q offset, noise, bleed
    "uniform sampler2D u_noise;\n"
    "uniform vec4 u_vhs[3];\n" // noise strength, lines, float speed, jitter H; jitter V, its speed, stretch, noise power; time, vignette, speed, has noise
    "uniform vec4 u_screen;\n" // fisheye bend, smear on
    "uniform highp sampler2DArray u_smear;\n"
    "in vec2 v_uv;\n"
    "out vec4 o_color;\n"
    "vec3 jg_curve(vec3 x) {\n"
    "  const float a = 0.2, b = 0.29, c = 0.24, d = 0.272, e = 0.02, f = 0.3;\n"
    "  return ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f;\n"
    "}\n"
    "float jg_hash(vec2 p) {\n"
    "  vec3 q = fract(vec3(p.xyx) * 0.1031);\n"
    "  q += dot(q, q.yzx + 33.33);\n"
    "  return fract((q.x + q.y) * q.z);\n"
    "}\n"
    "vec3 jg_grade(vec3 c) {\n" // exposure and the game's tonemapper, as its post-processing did before the tape
    "  c *= u_grade.x;\n"
    "  if (u_grade.y > 0.5 && u_grade.y < 1.5) {\n"
    "    vec3 u = (log2(max(c, vec3(0.0)) + 0.001) + 9.9657843) / 16.0;\n"
    "    c = texture(u_lut, clamp(u, 0.0, 1.0) * (39.0 / 40.0) + 0.0125).rgb;\n"
    "  } else if (u_grade.y > 1.5) {\n"
    "    vec3 ws = vec3(1.0) / jg_curve(vec3(5.3));\n"
    "    c = jg_curve(c * ws) * ws;\n"
    "  }\n"
    "  return clamp(c, 0.0, 1.0);\n"
    "}\n"
    // postVHSPro_First: a band of repeated lines that wanders up the picture.
    "float jg_stretch(float y, float tm, float at, float k, float L) {\n"
    "  float f = fract(tm);\n"
    "  float a = cos(y * 6.283185 * (1.0 - f) * 2.0 + 3.141593 - tm) * 0.5 + 0.5;\n"
    "  float b = max(cos(y * 6.283185 * f + tm) * 0.5 + 0.5, 0.5);\n"
    "  float n = floor(b * a * k);\n"
    "  if (n < 1.0) return y;\n"
    "  float q = 1.0 - fract(at);\n"
    "  float p = q * L - fract(q * L);\n"
    "  if (y < p / L && y > (p - n) / L) {\n"
    "    float r = fract(p / n), s = L / n;\n"
    "    return floor(y * s + 1.0 - r) / s + r / s;\n"
    "  }\n"
    "  return y;\n"
    "}\n"
    "void main() {\n"
    "  float eye = float(gl_ViewID_OVR);\n"
    "  vec2 bent = v_uv;\n"
    "  float inside = 1.0;\n"
    "  if (u_screen.x > 0.0) {\n" // VHS_FISHEYE_ON: the curve of the tube
    "    vec2 p = v_uv - 0.5;\n"
    "    bent = 0.5 + p * (1.0 + u_screen.x * p.x * p.x * p.y * p.y);\n"
    "    vec2 in2 = step(vec2(0.0), bent) * step(bent, vec2(1.0));\n"
    "    inside = in2.x * in2.y;\n"
    "  }\n"
    "  vec2 uv = bent;\n"
    "  float t = u_vhs[2].x, lines = u_vhs[0].y;\n"
    "  if (u_tape[0].x > 0.0 && lines > 0.0) {\n"
    "    if (u_vhs[0].z > 0.0) uv.y = -floor(-uv.y * lines + fract(t * u_vhs[0].z)) / lines;\n"
    "    if (u_vhs[0].w > 0.0 && mod(uv.y * lines, 2.0) < 1.0) uv.x += sin(t * 13000.0) * u_vhs[0].w / (lines * 1.78);\n"
    "    if (u_vhs[1].z > 0.0) {\n"
    "      uv.y = jg_stretch(uv.y, floor(t * 2.0) * 0.5, t * 0.5, 15.0, lines);\n"
    "      uv.y = jg_stretch(uv.y, floor(t * 2.4) * 0.5, t * 0.45 + 0.5, 8.0, lines);\n"
    "      uv.y = jg_stretch(uv.y, floor(t) * 0.5, t * -0.35 + 0.25, 11.0, lines);\n"
    "    }\n"
    "  }\n"
    "  vec3 c = texture(u_eyes, vec3(uv, eye)).rgb;\n"
    "  if (u_lens.x > 0.0) {\n"
    "    vec2 k = 2.0 * v_uv - 1.0;\n"
    "    k *= -dot(k, k) * u_lens.x;\n"
    "    c.g = texture(u_eyes, vec3(v_uv + k * 0.5, eye)).g;\n"
    "    c.b = texture(u_eyes, vec3(v_uv + k, eye)).b;\n"
    "  }\n"
    "  if (u_misc.w > 0.0) {\n"
    "    vec3 b = texture(u_bloom, vec3(bent, eye)).rgb * u_misc.w;\n"
    "    c += b;\n"
    "    if (u_lens.y > 0.0) c += b * texture(u_dirt, v_uv).rgb * u_lens.y;\n"
    "  }\n"
    "  vec2 d = abs(v_uv - 0.5) * (u_vig.x * 0.45);\n"
    "  d = pow(clamp(d, 0.0, 1.0), vec2(max(u_vig.z, 0.001)));\n"
    "  float vf = pow(clamp(1.0 - dot(d, d), 0.0, 1.0), max(u_vig.y, 0.001));\n"
    "  c *= mix(u_vigc.rgb, vec3(1.0), vf);\n"
    "  c = jg_grade(c);\n"
    "  if (u_grade.z > 0.0) {\n"
    "    vec3 g = vec3(jg_hash(gl_FragCoord.xy + u_misc.z * 431.0)) - 0.5;\n"
    "    float lum = mix(1.0, 1.0 - sqrt(clamp(dot(c, vec3(0.2126, 0.7152, 0.0722)), 0.0, 1.0)), u_grade.w);\n"
    "    c += c * g * (0.15 * u_grade.z) * lum;\n"
    "  }\n"
    "  if (u_tape[0].x > 0.0) {\n"
    // Signal = (Y, I, Q).
    "    const vec3 kY = vec3(0.2989, 0.587, 0.114), kI = vec3(0.5959, -0.2744, -0.3216), kQ = vec3(0.2115, -0.5229, 0.3114);\n"
    "    vec3 q = vec3(dot(c, kY), dot(c, kI), dot(c, kQ));\n"
    "    float off_i = 0.0, off_q = 0.0;\n"
    "    if (u_vhs[1].x > 0.0) {\n" // jitter of the colour signal, line by line (VHS_JITTER_V_ON)
    "      float jt = u_vhs[1].y * t, y = -floor(lines * -uv.y) / lines, amount = u_vhs[1].x * 0.0001;\n"
    "      float base = sin(jg_hash(vec2(jt * 0.2, y) * 91.7)) * amount;\n"
    "      off_i = jg_hash(vec2(jt * 0.03, y * 0.42) * 91.7) * 0.001 + base;\n"
    "      off_q = jg_hash(vec2(jt * 0.004, y * 0.002) * 91.7) * 0.004 + amount * sin(jt * 9.0);\n"
    "      q.y = dot(jg_grade(texture(u_eyes, vec3(uv.x + off_i, uv.y, eye)).rgb), kI);\n"
    "      q.z = dot(jg_grade(texture(u_eyes, vec3(uv.x + off_q, uv.y, eye)).rgb), kQ);\n"
    "    }\n"
    // Colour smears to the right of what it belongs to, as on tape: a small offset, the same in both eyes.
    "    if (u_tape[1].w > 0.0) {\n"
    "      vec2 s = vec2(0.0);\n"
    "      for (int k = 1; k <= 4; k++) {\n"
    "        vec3 b = jg_grade(texture(u_eyes, vec3(uv.x - float(k) * 0.0025, uv.y, eye)).rgb);\n"
    "        s += vec2(dot(b, kI), dot(b, kQ));\n"
    "      }\n"
    "      q.yz = mix(q.yz, s * 0.25, 0.6);\n"
    "    }\n"
    "    if (u_vhs[2].w > 0.0) {\n" // tape streaks, grain and line noise from the game's noise pass
    "      vec4 n0 = texture(u_noise, uv);\n"
    "      q.x += n0.z;\n"
    "      float dx = 1.0 / float(textureSize(u_noise, 0).x), keep = 1.0 - clamp(q.x, 0.0, 1.0);\n"
    "      if (u_vhs[0].x > 0.0) {\n"
    "        keep *= 1.0 - n0.x * u_vhs[0].x;\n"
    "        for (int i = 0; i < 10; i++) {\n"
    "          vec4 n = textureLod(u_noise, vec2(uv.x - dx * float(i), uv.y), 0.0);\n"
    "          float len = (1.0 - n.a) * 10.0;\n"
    "          if (n.x > 0.8 && len >= float(i) && len > 0.0) keep *= 1.0 - (1.0 - float(i) / len) * u_vhs[0].x;\n"
    "        }\n"
    "      }\n"
    "      q.x = 1.0 - keep;\n"
    "    }\n"
    "    if (u_tape[1].z > 0.0) {\n" // colour noise of the signal (VHS_YIQNOISE_ON)
    "      vec2 p = uv * vec2(lines * 1.78, lines) + fract(t) * 70.0;\n"
    "      vec2 h = vec2(jg_hash(p), jg_hash(p + 37.0));\n"
    "      vec2 n = (pow(h, vec2(1.0 / max((1.0 - u_vhs[1].w) * 10.0, 0.01))) * 2.0 - 1.0) * u_tape[1].z;\n"
    "      q.yz += n * q.x;\n"
    "    }\n"
    "    q = q * u_tape[0].yzw + vec3(u_vigc.w, u_tape[1].xy);\n"
    "    c = vec3(q.x + 0.956 * q.y + 0.621 * q.z, q.x - 0.272 * q.y - 0.6474 * q.z, q.x - 1.106 * q.y + 1.7046 * q.z);\n"
    "    c = pow(clamp(c, 0.0, 1.0), vec3(u_tape[0].x - 1.0));\n"
    "    if (u_vhs[2].y > 0.0) {\n" // the tape's own breathing vignette
    "      vec2 e = v_uv * (1.0 - v_uv);\n"
    "      c *= mix(1.0, clamp(pow(e.x * e.y * 16.0, 0.5), 0.0, 1.0), u_vhs[2].y * (0.85 + 0.15 * sin(t * u_vhs[2].z)));\n"
    "    }\n"
    "  }\n"
    "  float r = length(v_uv - 0.5) * 2.0;\n"
    "  c *= 1.0 - u_misc.y * smoothstep(0.55, 0.95, r);\n"
    "  c = max(c, vec3(0.0));\n"
    "  if (u_misc.x < 0.5) c = mix(c * 12.92, 1.055 * pow(c, vec3(0.4166667)) - 0.055, step(0.0031308, c));\n"
    "  if (u_screen.y > 0.0) {\n" // the tape's smear, screened over the picture
    "    vec3 s = texture(u_smear, vec3(bent, eye)).rgb;\n"
    "    if (u_misc.x > 0.5) s = pow(s, vec3(2.2));\n"
    "    c = 1.0 - (1.0 - c) * (1.0 - s);\n"
    "  }\n"
    "  c *= inside;\n"
    "  o_color = vec4(c, 1.0);\n"
    "}\n";

// postVHSPro_Third: what moved since the last frame leaves a coloured trail that fades and spreads sideways.
// Out: the trail, and this frame's picture for the next one to compare with.
static const char* const k_smear_fs =
    "uniform highp sampler2DArray u_eyes;\n"
    "uniform highp sampler2DArray u_trail;\n"
    "uniform highp sampler2DArray u_last;\n"
    "uniform vec4 u_smear_p, u_smear_c;\n" // amount, fade, threshold, exposure; colour, texel width
    "in vec2 v_uv;\n"
    "layout(location = 0) out vec4 o_trail;\n"
    "layout(location = 1) out vec4 o_now;\n"
    "void main() {\n"
    "  float eye = float(gl_ViewID_OVR);\n"
    "  vec3 now = pow(clamp(texture(u_eyes, vec3(v_uv, eye)).rgb * u_smear_p.w, 0.0, 1.0), vec3(0.4545));\n"
    "  vec3 last = texture(u_last, vec3(v_uv, eye)).rgb;\n"
    "  float d = abs(dot(last - now, vec3(1.0))) * 0.333333;\n"
    "  if (d < u_smear_p.z) d = 0.0;\n"
    "  vec3 dx = vec3(u_smear_c.w, 0.0, 0.0);\n"
    "  vec3 t = texture(u_trail, vec3(v_uv, eye)).rgb + texture(u_trail, vec3(v_uv, eye) - dx).rgb + texture(u_trail, vec3(v_uv, eye) + dx).rgb;\n"
    "  vec3 a = 1.0 - d * now * u_smear_p.x, b = 1.0 - t * 0.333333 * u_smear_p.y;\n"
    "  o_trail = vec4((1.0 - a * b) * u_smear_c.rgb, 1.0);\n"
    "  o_now = vec4(now, 1.0);\n"
    "}\n";

// The bloom passes (glsl/80 and 81 of the flat port).
static const char* const k_bright_fs =
    "uniform highp sampler2DArray u_eyes;\n"
    "uniform vec4 u_curve;\n"
    "uniform vec2 u_texel;\n"
    "in vec2 v_uv;\n"
    "out vec4 o_color;\n"
    "vec3 at(vec2 o) { return texture(u_eyes, vec3(v_uv + o * u_texel, float(gl_ViewID_OVR))).rgb; }\n"
    "void main() {\n"
    "  vec3 c = (at(vec2(-1.0, -1.0)) + at(vec2(1.0, -1.0)) + at(vec2(-1.0, 1.0)) + at(vec2(1.0, 1.0))) * 0.25;\n"
    "  float br = max(c.r, max(c.g, c.b));\n"
    "  float rq = clamp(br - u_curve.x, 0.0, u_curve.y);\n"
    "  rq = u_curve.z * rq * rq;\n"
    "  o_color = vec4(c * (max(rq, br - u_curve.w) / max(br, 0.00001)), 1.0);\n"
    "}\n";

static const char* const k_blur_fs =
    "uniform highp sampler2DArray u_eyes;\n"
    "uniform vec2 u_step;\n"
    "in vec2 v_uv;\n"
    "out vec4 o_color;\n"
    "vec3 at(float o) { return texture(u_eyes, vec3(v_uv + u_step * o, float(gl_ViewID_OVR))).rgb; }\n"
    "void main() {\n"
    "  vec3 c = at(0.0) * 0.227027 + (at(1.384615) + at(-1.384615)) * 0.316216 + (at(3.230769) + at(-3.230769)) * 0.070270;\n"
    "  o_color = vec4(c, 1.0);\n"
    "}\n";

static const char* const k_quad_vs =
    "uniform mat4 u_mvp[2];\n"
    "uniform vec4 u_pts[4];\n"
    "out vec2 v_uv;\n"
    "void main() {\n"
    "  int i = gl_VertexID == 0 ? 0 : gl_VertexID == 1 ? 1 : gl_VertexID == 2 ? 3 : 2;\n"
    "  v_uv = vec2(i == 1 || i == 2 ? 1.0 : 0.0, i < 2 ? 1.0 : 0.0);\n"
    "  gl_Position = u_mvp[gl_ViewID_OVR] * vec4(u_pts[i].xyz, 1.0);\n"
    "}\n";

// Panel pictures are premultiplied gamma colour.
static const char* const k_quad_fs =
    "uniform sampler2D u_tex;\n"
    "uniform vec4 u_color;\n"
    SRGB_DECODE
    "uniform vec4 u_mode;\n" // x: textured, y: linear output
    "in vec2 v_uv;\n"
    "out vec4 o_color;\n"
    "void main() {\n"
    "  vec4 c = u_mode.x > 0.5 ? texture(u_tex, v_uv) * u_color : vec4(u_color.rgb * u_color.a, u_color.a);\n"
    "  if (u_mode.z > 0.0) c.rgb = min(c.rgb * 1.8, vec3(c.a));\n" // text and HUD: brighter, to read in the headset
    "  if (u_mode.y > 0.5 && c.a > 0.0) c.rgb = jg_to_linear(max(c.rgb / c.a, vec3(0.0))) * c.a;\n"
    "  if (u_mode.z > 0.0) {\n"
    "    vec3 h = textureLod(u_tex, v_uv, 3.0).rgb * 0.6 + textureLod(u_tex, v_uv, 4.5).rgb;\n"
    "    if (u_mode.y > 0.5) h = pow(max(h, vec3(0.0)), vec3(1.6));\n"
    "    c.rgb += h * u_mode.z * 1.3;\n"
    "  }\n"
    "  o_color = c;\n"
    "}\n";

static const char* const k_shade_fs =
    "uniform sampler2D u_tex;\n"
    SRGB_DECODE
    "uniform float u_linear;\n"
    "in vec2 v_uv;\n"
    "out vec4 o_color;\n"
    "void main() {\n"
    "  vec4 c = texture(u_tex, v_uv);\n"
    "  if (u_linear > 0.5 && c.a > 0.0) c.rgb = jg_to_linear(max(c.rgb / c.a, vec3(0.0))) * c.a;\n"
    "  o_color = c;\n"
    "}\n";

// ------------------------------------------------------------------ setup

static GLuint tex2d(GLint ifmt, int w, int h, GLenum fmt, GLenum type, const void* data) {
    GLuint t;
    glGenTextures(1, &t);
    glBindTexture(GL_TEXTURE_2D, t);
    glTexImage2D(GL_TEXTURE_2D, 0, ifmt, w, h, 0, fmt, type, data);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    return t;
}

static GLuint tex_array(GLint ifmt, int w, int h, GLenum fmt, GLenum type) {
    GLuint t;
    glGenTextures(1, &t);
    glBindTexture(GL_TEXTURE_2D_ARRAY, t);
    glTexImage3D(GL_TEXTURE_2D_ARRAY, 0, ifmt, w, h, 2, 0, fmt, type, NULL);
    glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    return t;
}

static int has_ext(const char* name) {
#ifdef __ANDROID__
    const char* all = (const char*)glGetString(GL_EXTENSIONS);
    return all && strstr(all, name) != NULL;
#else
    return SDL_GL_ExtensionSupported(name);
#endif
}

// Fixed foveated rendering: the GPU shades fewer pixels towards the edges of each eye, where the lenses blur them
// anyway. `gain` sets how fast the detail falls off (0 = off).
static void foveate(GLuint tex, float gain) {
#ifdef __ANDROID__
    typedef void (*Params)(GLuint, GLuint, GLuint, GLfloat, GLfloat, GLfloat, GLfloat, GLfloat);
    Params set = (Params)eglGetProcAddress("glTextureFoveationParametersQCOM");
    if (gain <= 0 || !set || !has_ext("GL_QCOM_texture_foveated")) return;
    glBindTexture(GL_TEXTURE_2D_ARRAY, tex);
    glTexParameteri(GL_TEXTURE_2D_ARRAY, 0x8BFB /* TEXTURE_FOVEATED_FEATURE_BITS_QCOM */, 1 | 2 /* enable, scaled bins */);
    for (GLuint eye = 0; eye < 2; eye++) set(tex, eye, 0, 0.0f, 0.0f, gain, gain, 2.0f);
    glBindTexture(GL_TEXTURE_2D_ARRAY, 0);
#else
    (void)tex; (void)gain;
#endif
}

int gfx_vr_init(int game_w, int game_h, int eye_w, int eye_h, int msaa) {
    g_w = game_w;
    g_h = game_h;
    g_eye_w = eye_w;
    g_eye_h = eye_h;
#ifdef __ANDROID__
    p_multiview = (PFN_fbMultiview)eglGetProcAddress("glFramebufferTextureMultiviewOVR");
    p_multiview_ms = (PFN_fbMultiviewMs)eglGetProcAddress("glFramebufferTextureMultisampleMultiviewOVR");
    g_glsl_head = "#version 320 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n";
#else
#define GL_VR_LOAD(type, name) jg_##name = (type)SDL_GL_GetProcAddress(#name);
    GL_VR_FUNCS(GL_VR_LOAD)
#undef GL_VR_LOAD
    p_multiview = (PFN_fbMultiview)SDL_GL_GetProcAddress("glFramebufferTextureMultiviewOVR");
    p_multiview_ms = (PFN_fbMultiviewMs)SDL_GL_GetProcAddress("glFramebufferTextureMultisampleMultiviewOVR");
    // The Quest's shader dialect where the driver takes it (so a PC run finds ES errors); else desktop GLSL.
    g_glsl_head = getenv("JG_GLSL_DESKTOP") ? "#version 330 core\nprecision highp float;\n" : "#version 310 es\nprecision highp float;\nprecision highp int;\nprecision highp sampler2D;\n";
#endif
    if (!has_ext("GL_OVR_multiview2") || !p_multiview) { plat_log(0, "GL_OVR_multiview2 is missing: cannot render in stereo"); return 0; }
    if (!has_ext("GL_EXT_texture_sRGB_decode")) plat_log(0, "GL_EXT_texture_sRGB_decode is missing: menu colours will be off");
    if (!p_multiview_ms || !has_ext("GL_OVR_multiview_multisampled_render_to_texture")) msaa = 1;
    g_msaa = msaa;

    uint32_t white = 0xffffffffu;
    g_white = tex2d(GL_RGBA8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, &white);
    // Eyes: HDR colour (additive lights over 1) + depth/stencil, two layers.
    g_eye_tex = tex_array(GL_R11F_G11F_B10F, eye_w, eye_h, GL_RGB, GL_UNSIGNED_INT_10F_11F_11F_REV);
    foveate(g_eye_tex, strstr(gfx_vr_test, "nofovea") ? 0.0f : strstr(gfx_vr_test, "fovea8") ? 8.0f : gfx_vr_fovea);
    g_eye_depth = tex_array(GL_DEPTH24_STENCIL8, eye_w, eye_h, GL_DEPTH_STENCIL, GL_UNSIGNED_INT_24_8);
    glGenFramebuffers(1, &g_eye_fbo);
    glBindFramebuffer(GL_FRAMEBUFFER, g_eye_fbo);
    if (g_msaa > 1) {
        p_multiview_ms(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, g_eye_tex, 0, g_msaa, 0, 2);
        p_multiview_ms(GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, g_eye_depth, 0, g_msaa, 0, 2);
    } else {
        p_multiview(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, g_eye_tex, 0, 0, 2);
        p_multiview(GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, g_eye_depth, 0, 0, 2);
    }
    if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) { plat_log(0, "eye framebuffer incomplete"); return 0; }

    glGenRenderbuffers(1, &g_layer_depth);
    glBindRenderbuffer(GL_RENDERBUFFER, g_layer_depth);
    glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH24_STENCIL8, g_w, g_h);
    for (int i = 0; i < 2; i++) {
        g_layer_tex[i] = tex2d(GL_RGBA8, g_w, g_h, GL_RGBA, GL_UNSIGNED_BYTE, NULL);
        if (i == 0) glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR_MIPMAP_LINEAR);
        glGenFramebuffers(1, &g_layer_fbo[i]);
        glBindFramebuffer(GL_FRAMEBUFFER, g_layer_fbo[i]);
        glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, g_layer_tex[i], 0);
        glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, GL_RENDERBUFFER, g_layer_depth);
    }
    g_grab_tex = tex_array(GL_R11F_G11F_B10F, eye_w, eye_h, GL_RGB, GL_UNSIGNED_INT_10F_11F_11F_REV);
    glGenFramebuffers(1, &g_grab_fbo);
    glGenFramebuffers(1, &g_read_fbo);
    glGenFramebuffers(1, &g_out_fbo);
    g_panel_tex = tex2d(GL_RGBA8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, &white);

    for (int i = 0; i < 3; i++) {
        int d = i == 0 ? 4 : 8;
        g_bloom_tex[i] = tex_array(GL_R11F_G11F_B10F, eye_w / d, eye_h / d, GL_RGB, GL_UNSIGNED_INT_10F_11F_11F_REV);
    }
    glGenFramebuffers(1, &g_bloom_fbo);
    g_bright_prog = own_prog(k_post_vs, k_bright_fs, "bright");
    g_blur_prog = own_prog(k_post_vs, k_blur_fs, "blur");
    if (!g_bright_prog || !g_blur_prog) return 0;
    g_bright_curve = glGetUniformLocation(g_bright_prog, "u_curve");
    g_bright_texel = glGetUniformLocation(g_bright_prog, "u_texel");
    g_blur_step = glGetUniformLocation(g_blur_prog, "u_step");
    for (int i = 0; i < 2; i++) {
        glGenFramebuffers(1, &g_smear_fbo[i]);
        glBindFramebuffer(GL_FRAMEBUFFER, g_smear_fbo[i]);
        for (int k = 0; k < 2; k++) {
            g_smear_tex[i][k] = tex_array(GL_RGBA8, eye_w / 2, eye_h / 2, GL_RGBA, GL_UNSIGNED_BYTE);
            p_multiview(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0 + k, g_smear_tex[i][k], 0, 0, 2);
        }
        static const GLenum both[2] = { GL_COLOR_ATTACHMENT0, GL_COLOR_ATTACHMENT1 };
        glDrawBuffers(2, both);
    }
    g_smear_prog = own_prog(k_post_vs, k_smear_fs, "smear");
    if (!g_smear_prog) return 0;
    glUseProgram(g_smear_prog);
    glUniform1i(glGetUniformLocation(g_smear_prog, "u_trail"), 1);
    glUniform1i(glGetUniformLocation(g_smear_prog, "u_last"), 2);
    g_smear_p = glGetUniformLocation(g_smear_prog, "u_smear_p");
    g_smear_c = glGetUniformLocation(g_smear_prog, "u_smear_c");
    g_post_prog = own_prog(k_post_vs, k_post_fs, "post");
    g_quad_prog = own_prog(k_quad_vs, k_quad_fs, "quad");
    g_shade_prog = own_prog(k_post_vs, k_shade_fs, "shade");
    if (!g_post_prog || !g_quad_prog || !g_shade_prog) return 0;
    glUseProgram(g_post_prog);
    glUniform1i(glGetUniformLocation(g_post_prog, "u_bloom"), 1);
    glUniform1i(glGetUniformLocation(g_post_prog, "u_dirt"), 2);
    glUniform1i(glGetUniformLocation(g_post_prog, "u_lut"), 3);
    g_post_lens = glGetUniformLocation(g_post_prog, "u_lens");
    g_post_vhs = glGetUniformLocation(g_post_prog, "u_vhs");
    glUniform1i(glGetUniformLocation(g_post_prog, "u_smear"), 6);
    g_post_screen = glGetUniformLocation(g_post_prog, "u_screen");
    glUniform1i(glGetUniformLocation(g_post_prog, "u_noise"), 4);
    g_lut = aces_lut();
    g_post_grade = glGetUniformLocation(g_post_prog, "u_grade");
    g_post_vig = glGetUniformLocation(g_post_prog, "u_vig");
    g_post_vigc = glGetUniformLocation(g_post_prog, "u_vigc");
    g_post_misc = glGetUniformLocation(g_post_prog, "u_misc");
    g_post_tape = glGetUniformLocation(g_post_prog, "u_tape");
    g_quad_mvp = glGetUniformLocation(g_quad_prog, "u_mvp");
    g_quad_color = glGetUniformLocation(g_quad_prog, "u_color");
    g_quad_mode = glGetUniformLocation(g_quad_prog, "u_mode");
    g_quad_pts = glGetUniformLocation(g_quad_prog, "u_pts");
    g_shade_linear = glGetUniformLocation(g_shade_prog, "u_linear");
    glGenVertexArrays(1, &g_quad_vao);
    (void)g_quad_vbo;
    // Every program now, so none is built (and hitches) in the middle of the game.
    for (int i = 0; i < JG_NUM_SHADERS; i++) { get_prog(i, V_FLAT); get_prog(i, V_EYES); get_prog(i, V_PICTURE); }
    char m[128];
    snprintf(m, sizeof(m), "VR renderer: eyes %dx%d, msaa %d", eye_w, eye_h, g_msaa);
    plat_log(2, m);
    gl_log("init");
    return 1;
}

int gfx_vr_eye_width(void) { return g_eye_w; }
int gfx_vr_eye_height(void) { return g_eye_h; }
void gfx_vr_set_eyes(const GfxEye eyes[2]) { memcpy(g_eyes, eyes, sizeof(g_eyes)); }
void gfx_vr_panel_image(int w, int h, const uint8_t* rgba) {
    glBindTexture(GL_TEXTURE_2D, g_panel_tex);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, rgba);
}

// ------------------------------------------------------------------ core's resources

uint32_t gfx_mesh_create(const JgVertex* v, uint32_t nverts, const uint32_t* idx, uint32_t nidx) {
    static uint32_t next = 1;
    uint32_t id = 0;
    for (uint32_t k = 0; k < MAX_MESHES - 1; k++) {
        uint32_t i = 1 + (next - 1 + k) % (MAX_MESHES - 1);
        if (!g_meshes[i].used) { id = i; next = i + 1; break; }
    }
    if (!id) return 0;
    Mesh* m = &g_meshes[id];
    glGenVertexArrays(1, &m->vao);
    glBindVertexArray(m->vao);
    glGenBuffers(1, &m->vbo);
    glBindBuffer(GL_ARRAY_BUFFER, m->vbo);
    glBufferData(GL_ARRAY_BUFFER, (GLsizeiptr)nverts * sizeof(JgVertex), v, GL_STATIC_DRAW);
    glGenBuffers(1, &m->ibo);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, m->ibo);
    glBufferData(GL_ELEMENT_ARRAY_BUFFER, (GLsizeiptr)nidx * 4, idx, GL_STATIC_DRAW);
    glEnableVertexAttribArray(0);
    glVertexAttribPointer(0, 3, GL_FLOAT, GL_FALSE, sizeof(JgVertex), (void*)0);
    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 3, GL_FLOAT, GL_FALSE, sizeof(JgVertex), (void*)12);
    glEnableVertexAttribArray(2);
    glVertexAttribPointer(2, 2, GL_FLOAT, GL_FALSE, sizeof(JgVertex), (void*)24);
    glEnableVertexAttribArray(3);
    glVertexAttribPointer(3, 4, GL_FLOAT, GL_FALSE, sizeof(JgVertex), (void*)32);
    glBindVertexArray(0);
    m->nidx = nidx;
    m->used = 1;
    return id;
}

uint32_t gfx_mesh_update(uint32_t id, const JgVertex* v, uint32_t nverts, const uint32_t* idx, uint32_t nidx) {
    if (id == 0 || id >= MAX_MESHES || !g_meshes[id].used) return gfx_mesh_create(v, nverts, idx, nidx);
    // Respecified buffers (the driver orphans the old storage); nidx 0 = vertices only, indices kept.
    Mesh* m = &g_meshes[id];
    int keep_idx = nidx == 0 && nverts > 0;
    glBindVertexArray(0);
    glBindBuffer(GL_ARRAY_BUFFER, m->vbo);
    glBufferData(GL_ARRAY_BUFFER, (GLsizeiptr)nverts * sizeof(JgVertex), v, GL_STREAM_DRAW);
    if (!keep_idx) {
        glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, m->ibo);
        glBufferData(GL_ELEMENT_ARRAY_BUFFER, (GLsizeiptr)nidx * 4, idx, GL_STREAM_DRAW);
        glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, 0);
        m->nidx = nidx;
    }
    glBindBuffer(GL_ARRAY_BUFFER, 0);
    return id;
}

void gfx_mesh_free(uint32_t id) {
    if (id == 0 || id >= MAX_MESHES || !g_meshes[id].used) return;
    Mesh* m = &g_meshes[id];
    glDeleteBuffers(1, &m->vbo);
    glDeleteBuffers(1, &m->ibo);
    glDeleteVertexArrays(1, &m->vao);
    memset(m, 0, sizeof(*m));
}

static uint32_t free_tex(void) {
    for (uint32_t i = 1; i < MAX_TEX; i++) if (!g_tex[i].used) return i;
    return 0;
}

// Whether the bound texture is decoded from sRGB when read (menus are mixed in gamma space, the world in linear).
static void decode(Tex* t, int raw) {
    if (!t->srgb || t->raw == raw) return;
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_SRGB_DECODE_EXT, raw ? GL_SKIP_DECODE_EXT : GL_DECODE_EXT);
    t->raw = raw;
}
// Whether a write into an sRGB camera picture encodes (always so in ES unless told otherwise, never in desktop GL).
static void fb_encode(int on) {
#ifdef __ANDROID__
    static int now = 1;
#else
    static int now = 0;
#endif
    if (on == now) return;
    now = on;
    if (on) glEnable(GL_FB_SRGB); else glDisable(GL_FB_SRGB);
}

uint32_t gfx_tex_create(uint32_t w, uint32_t h, const uint8_t* rgba, uint32_t mips, uint32_t clamp) {
    uint32_t id = free_tex();
    if (!id) return 0;
    Tex* t = &g_tex[id];
    memset(t, 0, sizeof(*t));
    glActiveTexture(GL_TEXTURE0);
    glGenTextures(1, &t->tex);
    glBindTexture(GL_TEXTURE_2D, t->tex);
    t->srgb = !(clamp & TEX_DATA);
    glTexImage2D(GL_TEXTURE_2D, 0, t->srgb ? GL_SRGB8_ALPHA8 : GL_RGBA8, (GLsizei)w, (GLsizei)h, 0, GL_RGBA, GL_UNSIGNED_BYTE, rgba);
    if (mips) glGenerateMipmap(GL_TEXTURE_2D);
    int point = (clamp & JG_TEX_POINT) != 0;
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, point ? (mips ? GL_NEAREST_MIPMAP_NEAREST : GL_NEAREST) : (mips ? GL_LINEAR_MIPMAP_LINEAR : GL_LINEAR));
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, point ? GL_NEAREST : GL_LINEAR);
    // Floors and walls are seen at a slant: without this they blur a few steps ahead.
    if (mips && !point) glTexParameterf(GL_TEXTURE_2D, 0x84FE /* TEXTURE_MAX_ANISOTROPY_EXT */, 4.0f);
    GLint wrap = (clamp & JG_TEX_CLAMP) ? GL_CLAMP_TO_EDGE : GL_REPEAT;
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, wrap);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, wrap);
    t->w = (int)w;
    t->h = (int)h;
    t->used = 1;
    return id;
}

void gfx_tex_free(uint32_t id) {
    if (id == 0 || id >= MAX_TEX || !g_tex[id].used) return;
    if (g_tex[id].fbo) glDeleteFramebuffers(1, &g_tex[id].fbo);
    if (g_tex[id].depth) glDeleteRenderbuffers(1, &g_tex[id].depth);
    glDeleteTextures(1, &g_tex[id].tex);
    memset(&g_tex[id], 0, sizeof(Tex));
}

static void tex_params(uint32_t flags) {
    int point = (flags & JG_TEX_POINT) != 0;
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, point ? GL_NEAREST : GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, point ? GL_NEAREST : GL_LINEAR);
    GLint wrap = (flags & JG_TEX_CLAMP) ? GL_CLAMP_TO_EDGE : GL_REPEAT;
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, wrap);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, wrap);
}

uint32_t gfx_rt_create(uint32_t w, uint32_t h, uint32_t flags) {
    if (w == 0) w = 1;
    if (h == 0) h = 1;
    if (w > 4096 || h > 4096) return 0;
    uint32_t id = free_tex();
    if (!id) return 0;
    Tex* t = &g_tex[id];
    memset(t, 0, sizeof(*t));
    glActiveTexture(GL_TEXTURE0);
    glGenTextures(1, &t->tex);
    glBindTexture(GL_TEXTURE_2D, t->tex);
    if (flags & JG_RT_HALF) glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA16F, (GLsizei)w, (GLsizei)h, 0, GL_RGBA, GL_HALF_FLOAT, NULL);
    else {
        t->srgb = !(flags & JG_TEX_POINT); // the shadow atlas (point sampled) holds distances
        glTexImage2D(GL_TEXTURE_2D, 0, t->srgb ? GL_SRGB8_ALPHA8 : GL_RGBA8, (GLsizei)w, (GLsizei)h, 0, GL_RGBA, GL_UNSIGNED_BYTE, NULL);
    }
    tex_params(flags);
    glGenFramebuffers(1, &t->fbo);
    glBindFramebuffer(GL_FRAMEBUFFER, t->fbo);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, t->tex, 0);
    if (flags & JG_RT_DEPTH) {
        glGenRenderbuffers(1, &t->depth);
        glBindRenderbuffer(GL_RENDERBUFFER, t->depth);
        glRenderbufferStorage(GL_RENDERBUFFER, GL_DEPTH24_STENCIL8, (GLsizei)w, (GLsizei)h);
        glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_DEPTH_STENCIL_ATTACHMENT, GL_RENDERBUFFER, t->depth);
        glBindRenderbuffer(GL_RENDERBUFFER, 0);
    }
    t->used = 1;
    t->rt = 1;
    t->w = (int)w;
    t->h = (int)h;
    if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) {
        plat_log(0, "gfx_rt_create: framebuffer incomplete");
        gfx_tex_free(id);
        return 0;
    }
    glDisable(GL_SCISSOR_TEST);
    glViewport(0, 0, (GLsizei)w, (GLsizei)h);
    glClearColor(0, 0, 0, 0);
    glDepthMask(GL_TRUE);
    glClearDepthf(1.0f);
    glClear(GL_COLOR_BUFFER_BIT | ((flags & JG_RT_DEPTH) ? GL_DEPTH_BUFFER_BIT | GL_STENCIL_BUFFER_BIT : 0));
    return id;
}

void gfx_tex_flags(uint32_t id, uint32_t flags) {
    if (id == 0 || id >= MAX_TEX || !g_tex[id].used) return;
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_2D, g_tex[id].tex);
    tex_params(flags);
}

int gfx_rt_read(uint32_t id, uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint8_t* out) {
    // The eyes cannot be read back; render targets can.
    if (!id || id >= MAX_TEX || !g_tex[id].used || !g_tex[id].rt) return 0;
    Tex* t = &g_tex[id];
    if (!w || !h || x >= (uint32_t)t->w || y >= (uint32_t)t->h || w > t->w - x || h > t->h - y) return 0;
    glBindFramebuffer(GL_FRAMEBUFFER, t->fbo);
    glPixelStorei(GL_PACK_ALIGNMENT, 1);
    glReadPixels((GLint)x, (GLint)y, (GLsizei)w, (GLsizei)h, GL_RGBA, GL_UNSIGNED_BYTE, out);
    return 1;
}

void gfx_reset(void) {
    for (uint32_t i = 1; i < MAX_MESHES; i++) gfx_mesh_free(i);
    for (uint32_t i = 1; i < MAX_TEX; i++) gfx_tex_free(i);
}

// ------------------------------------------------------------------ the command list

static float f(uint32_t w) { float r; memcpy(&r, &w, 4); return r; }

static void set_rect(uint32_t x, uint32_t y, uint32_t w, uint32_t h, uint32_t tw, uint32_t th) {
    if (w == 0 || h == 0 || x >= tw || y >= th || (x == 0 && y == 0 && w >= tw && h >= th)) {
        glViewport(0, 0, (GLsizei)tw, (GLsizei)th);
        glDisable(GL_SCISSOR_TEST);
    } else {
        if (w > tw - x) w = tw - x;
        if (h > th - y) h = th - y;
        GLint gy = (GLint)th - (GLint)y - (GLint)h;
        glViewport((GLint)x, gy, (GLsizei)w, (GLsizei)h);
        glScissor((GLint)x, gy, (GLsizei)w, (GLsizei)h);
        glEnable(GL_SCISSOR_TEST);
    }
}

// Copies the eyes drawn so far, for the shaders that bend the picture behind them.
static void grab_eyes(void) {
    for (int e = 0; e < 2; e++) {
        glBindFramebuffer(GL_READ_FRAMEBUFFER, g_read_fbo);
        glFramebufferTextureLayer(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, g_eye_tex, 0, e);
        glBindFramebuffer(GL_DRAW_FRAMEBUFFER, g_grab_fbo);
        glFramebufferTextureLayer(GL_DRAW_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, g_grab_tex, 0, e);
        glDisable(GL_SCISSOR_TEST);
        glBlitFramebuffer(0, 0, g_eye_w, g_eye_h, 0, 0, g_eye_w, g_eye_h, GL_COLOR_BUFFER_BIT, GL_NEAREST);
    }
    glBindFramebuffer(GL_FRAMEBUFFER, g_eye_fbo);
}

enum { T_EYES, T_LAYER, T_RT, T_NONE };

static uint64_t g_gl_ns;
static uint32_t g_draws;
void gfx_vr_times(uint64_t* gl_ns, uint32_t* draws) { *gl_ns = g_gl_ns; *draws = g_draws; g_gl_ns = 0; g_draws = 0; }
static void run_frame(const uint32_t* c, uint32_t n);
void gfx_frame(const uint32_t* c, uint32_t n) {
    uint64_t t0 = plat_time_ns_real();
    run_frame(c, n);
#ifdef __ANDROID__
    fb_encode(1); // the headset's picture is sRGB
#else
    fb_encode(0);
#endif
    glBindVertexArray(0);
    glActiveTexture(GL_TEXTURE0);
    g_gl_ns += plat_time_ns_real() - t0;
}
static void run_frame(const uint32_t* c, uint32_t n) {
    // Views: mono (proj, view) or, for the eyes, one pair per eye.
    static float proj[16], view[16], cam[4], globals[JG_NUM_GLOBALS * 4], globals_lin[JG_NUM_GLOBALS * 4];
    float eproj[32], eview[32];
    int stereo_view = 0, grabbed = 0;
    int target = T_EYES, picture = 0; // picture: the target is an sRGB camera picture
    uint32_t i = 0;
    // GL calls are what a mobile driver spends its time on: only what changed since the last draw is sent.
    static uint32_t view_stamp = 1, globals_stamp = 1;
    GLuint cur_prog = 0, cur_vao = 0, cur_tex[JG_MAX_TEX] = { 0 };
    uint32_t cur_state = ~0u;
    view_stamp++;
    glBindFramebuffer(GL_FRAMEBUFFER, g_eye_fbo);
    glViewport(0, 0, g_eye_w, g_eye_h);
    glDisable(GL_SCISSOR_TEST);
    while (i < n) {
        uint32_t op = c[i++];
        if (op == JG_OP_END) break;
        switch (op) {
        case JG_OP_VIEW:
            if (i + 36 > n) return;
            for (int k = 0; k < 16; k++) proj[k] = f(c[i + k]);
            for (int k = 0; k < 16; k++) view[k] = f(c[i + 16 + k]);
            for (int k = 0; k < 4; k++) cam[k] = f(c[i + 32 + k]);
            stereo_view = 0;
            view_stamp++;
            i += 36;
            break;
        case OP_STEREO_VIEW: {
            if (i + 22 > n) return;
            M4 center;
            for (int k = 0; k < 16; k++) center.m[k] = f(c[i + k]);
            float zn = f(c[i + 16]), zf = f(c[i + 17]);
            for (int k = 0; k < 4; k++) cam[k] = f(c[i + 18 + k]);
            for (int e = 0; e < 2; e++) {
                M4 v = m4mul(m4view(g_eyes[e].pos, g_eyes[e].rot), center);
                M4 p = m4proj(g_eyes[e].tl, g_eyes[e].tr, g_eyes[e].tu, g_eyes[e].td, zn, zf);
                memcpy(eview + 16 * e, v.m, 64);
                memcpy(eproj + 16 * e, p.m, 64);
            }
            stereo_view = 1;
            view_stamp++;
            i += 22;
            break;
        }
        case OP_GRADE:
            if (i + 48 > n) return;
            for (int k = 0; k < 48; k++) g_grade[k] = f(c[i + k]);
            g_have_grade = 1;
            i += 48;
            break;
        case JG_OP_CLEAR: {
            if (i + 5 > n) return;
            uint32_t fl = c[i + 4];
            if (target != T_NONE) {
                float cc[3] = { f(c[i]), f(c[i + 1]), f(c[i + 2]) };
                if (target == T_EYES || picture) lin3(cc);
                if (picture) fb_encode(1);
                glClearColor(cc[0], cc[1], cc[2], f(c[i + 3]));
                glDepthMask(GL_TRUE);
                cur_state = ~0u;
                glClear(((fl & 1) ? GL_COLOR_BUFFER_BIT : 0) | ((fl & 2) ? GL_DEPTH_BUFFER_BIT | GL_STENCIL_BUFFER_BIT : 0));
            }
            i += 5;
            break;
        }
        case JG_OP_GLOBALS: {
            uint32_t cnt = c[i++];
            if (i + cnt * 4 > n || cnt > JG_NUM_GLOBALS) return;
            for (uint32_t k = 0; k < cnt * 4; k++) globals[k] = f(c[i + k]);
            memcpy(globals_lin, globals, sizeof(globals));
            for (unsigned k = 0; k < sizeof(k_lin_globals) / sizeof(k_lin_globals[0]); k++) lin3(globals_lin + k_lin_globals[k] * 4);
            globals_stamp++;
            i += cnt * 4;
            break;
        }
        case JG_OP_TARGET: {
            if (i + 5 > n) return;
            uint32_t screen = c[i];
            picture = 0;
            if (screen == 2 || screen == 3) {
                target = T_LAYER;
                glBindFramebuffer(GL_FRAMEBUFFER, g_layer_fbo[screen - 2]);
                set_rect(c[i + 1], c[i + 2], c[i + 3], c[i + 4], (uint32_t)g_w, (uint32_t)g_h);
            } else {
                // Rects are in game-screen pixels; the eyes always take the whole picture.
                target = T_EYES;
                glBindFramebuffer(GL_FRAMEBUFFER, g_eye_fbo);
                glViewport(0, 0, g_eye_w, g_eye_h);
                glDisable(GL_SCISSOR_TEST);
            }
            i += 5;
            break;
        }
        case JG_OP_RTARGET: {
            if (i + 5 > n) return;
            uint32_t id = c[i];
            picture = id < MAX_TEX && g_tex[id].srgb;
            if (id && id < MAX_TEX && g_tex[id].used && g_tex[id].rt) {
                target = T_RT;
                glBindFramebuffer(GL_FRAMEBUFFER, g_tex[id].fbo);
                g_tex[id].stale = 1;
                cur_tex[11] = 0;
                set_rect(c[i + 1], c[i + 2], c[i + 3], c[i + 4], (uint32_t)g_tex[id].w, (uint32_t)g_tex[id].h);
            } else {
                target = T_NONE;
            }
            i += 5;
            break;
        }
        case JG_OP_DRAW: {
            if (i + 16 > n) return;
            uint32_t mesh = c[i], shader = c[i + 1], state = c[i + 2];
            float model[12];
            for (int k = 0; k < 12; k++) model[k] = f(c[i + 3 + k]);
            uint32_t np = c[i + 15];
            i += 16;
            if (np > JG_MAX_PARAMS || i + np * 4 + 1 > n) return;
            float params[JG_MAX_PARAMS * 4];
            for (uint32_t k = 0; k < np * 4; k++) params[k] = f(c[i + k]);
            i += np * 4;
            uint32_t nt = c[i++];
            if (nt > JG_MAX_TEX || i + nt > n) return;
            uint32_t tex[JG_MAX_TEX] = { 0 };
            for (uint32_t k = 0; k < nt; k++) tex[k] = c[i + k];
            i += nt;
            if (target == T_NONE || mesh == 0 || mesh >= MAX_MESHES || !g_meshes[mesh].used || shader >= JG_NUM_SHADERS) break;
            int stereo = target == T_EYES;
            int bends = stereo && (shader == SHADER_PORTAL || shader == SHADER_SHARD);
            if (bends && !grabbed) {
                grab_eyes();
                grabbed = 1;
                cur_prog = cur_vao = 0;
                cur_state = ~0u;
                memset(cur_tex, 0, sizeof(cur_tex));
            }
            g_draws++;
            // Image effects (80-95) work on gamma pictures, as in the flat ports.
            int variant = stereo ? V_EYES : target == T_RT && picture && !(shader >= 80 && shader < 96) ? V_PICTURE : V_FLAT;
            if (target == T_RT && picture) fb_encode(variant == V_PICTURE);
            Prog* p = &g_progs[shader][variant];
            if (!p->built) { p = get_prog((int)shader, variant); cur_prog = 0; }
            if (!p->prog) break;
            if (cur_prog != p->prog) { glUseProgram(p->prog); cur_prog = p->prog; }
            if (p->view_stamp == view_stamp) {
            } else if (!stereo) {
                glUniformMatrix4fv(p->proj, 1, GL_FALSE, proj);
                glUniformMatrix4fv(p->view, 1, GL_FALSE, view);
            } else if (stereo_view) {
                glUniformMatrix4fv(p->proj, 2, GL_FALSE, eproj);
                glUniformMatrix4fv(p->view, 2, GL_FALSE, eview);
            } else {
                // A flat quad into the eyes (viewport clears, blits): the same for both.
                memcpy(eproj, proj, 64);
                memcpy(eproj + 16, proj, 64);
                memcpy(eview, view, 64);
                memcpy(eview + 16, view, 64);
                glUniformMatrix4fv(p->proj, 2, GL_FALSE, eproj);
                glUniformMatrix4fv(p->view, 2, GL_FALSE, eview);
            }
            if (p->view_stamp != view_stamp) { glUniform4fv(p->cam, 1, cam); p->view_stamp = view_stamp; }
            glUniform4fv(p->model, 3, model);
            for (uint32_t k = 0; k < np; k++) if (p->colours >> k & 1) lin3(params + k * 4);
            if (np) glUniform4fv(p->params, (GLsizei)np, params);
            if (p->globals_stamp != globals_stamp) {
                glUniform4fv(p->globals, JG_NUM_GLOBALS, variant == V_FLAT ? globals : globals_lin);
                p->globals_stamp = globals_stamp;
            }
            for (int t = 0; t < JG_MAX_TEX; t++) {
                if (!(p->tex_mask >> t & 1)) continue;
                uint32_t id = tex[t];
                Tex* tx = (id && id < MAX_TEX && g_tex[id].used) ? &g_tex[id] : NULL;
                GLuint want = tx ? tx->tex : g_white;
                int turn = tx && tx->srgb && tx->raw != (variant == V_FLAT);
                if (cur_tex[t] == want && !turn && !(t == 11 && tx && tx->stale)) continue;
                glActiveTexture(GL_TEXTURE0 + t);
                glBindTexture(GL_TEXTURE_2D, want);
                if (turn) decode(tx, variant == V_FLAT);
                if (t == 11 && tx && tx->stale) { // a room picture that was drawn into: its blurred levels
                    tx->stale = 0;
                    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR_MIPMAP_LINEAR);
                    glGenerateMipmap(GL_TEXTURE_2D);
                }
                cur_tex[t] = want;
            }
            if (bends) {
                glActiveTexture(GL_TEXTURE0);
                glBindTexture(GL_TEXTURE_2D_ARRAY, g_grab_tex);
            }
            uint32_t state_key = state | (uint32_t)target << 28;
            if (state_key != cur_state) {
            cur_state = state_key;
            if (state & JG_STATE_CULL_NONE) glDisable(GL_CULL_FACE);
            else {
                glEnable(GL_CULL_FACE);
                glFrontFace(GL_CW);
                glCullFace((state & JG_STATE_CULL_FRONT) ? GL_FRONT : GL_BACK);
            }
            if (state & JG_STATE_DEPTH_ALWAYS) { glEnable(GL_DEPTH_TEST); glDepthFunc(GL_ALWAYS); }
            else if (state & JG_STATE_NO_DEPTH_TEST) glDisable(GL_DEPTH_TEST);
            else { glEnable(GL_DEPTH_TEST); glDepthFunc(GL_LEQUAL); }
            glDepthMask((state & JG_STATE_NO_DEPTH_WRITE) ? GL_FALSE : GL_TRUE);
            GLenum src = 0, dst = 0;
            if (state & JG_STATE_BLEND_ALPHA) { src = GL_SRC_ALPHA; dst = GL_ONE_MINUS_SRC_ALPHA; }
            else if (state & (JG_STATE_BLEND_ADD | JG_STATE_BLEND_SUB)) { src = GL_SRC_ALPHA; dst = GL_ONE; }
            else if (state & JG_STATE_BLEND_ONE_ONE) { src = GL_ONE; dst = GL_ONE; }
            else if (state & JG_STATE_BLEND_PREMUL) { src = GL_ONE; dst = GL_ONE_MINUS_SRC_ALPHA; }
            else if (state & JG_STATE_BLEND_DSTCOLOR_ONE) { src = GL_DST_COLOR; dst = GL_ONE; }
            else if (state & JG_STATE_BLEND_MUL) { src = GL_DST_COLOR; dst = GL_ZERO; }
            else if (state & JG_STATE_BLEND_SOFT_ADD) { src = GL_ONE; dst = GL_ONE_MINUS_SRC_COLOR; }
            if (target == T_LAYER) {
                // The flat layers end up premultiplied, with a true coverage alpha.
                glEnable(GL_BLEND);
                glBlendFuncSeparate(src ? src : GL_ONE, src ? dst : GL_ZERO, GL_ONE, src ? GL_ONE_MINUS_SRC_ALPHA : GL_ZERO);
            } else if (src) {
                glEnable(GL_BLEND);
                glBlendFunc(src, dst);
            } else {
                glDisable(GL_BLEND);
            }
            glBlendEquation((state & JG_STATE_BLEND_SUB) ? GL_FUNC_REVERSE_SUBTRACT : GL_FUNC_ADD);
            }
            if (g_meshes[mesh].nidx == 0) break;
            if (cur_vao != g_meshes[mesh].vao) { cur_vao = g_meshes[mesh].vao; glBindVertexArray(cur_vao); }
            if (shader == JG_SHADER_GHOST && np >= 2) {
                // Depth first, so one finger does not show through another; the room still shows through the hand.
                params[4] = 1;
                glUniform4fv(p->params, (GLsizei)np, params);
                glColorMask(0, 0, 0, 0);
                glDepthMask(GL_TRUE);
                glDrawElements(GL_TRIANGLES, (GLsizei)g_meshes[mesh].nidx, GL_UNSIGNED_INT, 0);
                glColorMask(1, 1, 1, 1);
                glDepthMask(GL_FALSE);
                params[4] = 0;
                glUniform4fv(p->params, (GLsizei)np, params);
                cur_state = ~0u;
            }
            if (shader == SHADER_RIM && stereo && np >= 2) {
                // The use-highlight: a rim around the silhouette only, as the game's own highlight. The object's
                // shape goes into the stencil first (a new value for each), then the grown shape is drawn outside it.
                static uint8_t ref;
                if (++ref == 0) ref = 1;
                float width = params[4];
                params[4] = 0;
                glUniform4fv(p->params, (GLsizei)np, params);
                glDisable(GL_CULL_FACE);
                glEnable(GL_STENCIL_TEST);
                glStencilFunc(GL_ALWAYS, ref, 0xff);
                glStencilOp(GL_KEEP, GL_REPLACE, GL_REPLACE);
                glColorMask(0, 0, 0, 0);
                glDepthMask(GL_FALSE);
                glDrawElements(GL_TRIANGLES, (GLsizei)g_meshes[mesh].nidx, GL_UNSIGNED_INT, 0);
                glColorMask(1, 1, 1, 1);
                params[4] = width;
                glUniform4fv(p->params, (GLsizei)np, params);
                glStencilFunc(GL_NOTEQUAL, ref, 0xff);
                glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);
                glDrawElements(GL_TRIANGLES, (GLsizei)g_meshes[mesh].nidx, GL_UNSIGNED_INT, 0);
                glDisable(GL_STENCIL_TEST);
                cur_state = ~0u;
                break;
            }
            glDrawElements(GL_TRIANGLES, (GLsizei)g_meshes[mesh].nidx, GL_UNSIGNED_INT, 0);
            break;
        }
        default: {
            char m[64];
            snprintf(m, sizeof(m), "gfx_frame: bad op %u at %u", op, i - 1);
            plat_log(0, m);
            return;
        }
        }
    }
}

// ------------------------------------------------------------------ resolve

void gfx_vr_begin(void) { g_have_grade = 0; g_frame_count++; }

void gfx_vr_blank(void) {
    glDisable(GL_SCISSOR_TEST);
    glColorMask(1, 1, 1, 1);
    glBindFramebuffer(GL_FRAMEBUFFER, g_eye_fbo);
    glClearColor(0, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glClearColor(0, 0, 0, 0);
    for (int i = 0; i < 2; i++) {
        glBindFramebuffer(GL_FRAMEBUFFER, g_layer_fbo[i]);
        glClear(GL_COLOR_BUFFER_BIT);
    }
    glBindFramebuffer(GL_FRAMEBUFFER, 0);
}

// Into bloom texture `to`, at 1/d of the eyes.
static void bloom_pass(int to, int d, GLuint from) {
    p_multiview(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, g_bloom_tex[to], 0, 0, 2);
    glViewport(0, 0, g_eye_w / d, g_eye_h / d);
    glBindTexture(GL_TEXTURE_2D_ARRAY, from);
    glDrawArrays(GL_TRIANGLES, 0, 3);
}
static void make_bloom(const float* g) {
    glBindFramebuffer(GL_FRAMEBUFFER, g_bloom_fbo);
    glDisable(GL_SCISSOR_TEST);
    glDisable(GL_DEPTH_TEST);
    glDisable(GL_CULL_FACE);
    glDisable(GL_BLEND);
    glDepthMask(GL_FALSE);
    glBindVertexArray(g_quad_vao);
    glActiveTexture(GL_TEXTURE0);
    glUseProgram(g_bright_prog);
    glUniform4fv(g_bright_curve, 1, g + 20);
    glUniform2f(g_bright_texel, 1.0f / (float)g_eye_w, 1.0f / (float)g_eye_h);
    bloom_pass(0, 4, g_eye_tex);
    glUseProgram(g_blur_prog);
    for (int i = 0; i < 2; i++) {
        float k = 8.0f * (float)(i + 1);
        glUniform2f(g_blur_step, k / (float)g_eye_w, 0.0f);
        bloom_pass(1, 8, g_bloom_tex[i == 0 ? 0 : 2]);
        glUniform2f(g_blur_step, 0.0f, k / (float)g_eye_h);
        bloom_pass(2, 8, g_bloom_tex[1]);
    }
}

// The smear's own pass, at half size, before the picture is put together.
static void make_smear(const float* g) {
    int to = g_smear_at ^ 1, from = g_smear_at;
    glDisable(GL_SCISSOR_TEST);
    glDisable(GL_DEPTH_TEST);
    glDisable(GL_CULL_FACE);
    glDisable(GL_BLEND);
    glDepthMask(GL_FALSE);
    glBindVertexArray(g_quad_vao);
    if (!g_smear_live) { // just switched on: no trail left over from another time
        glBindFramebuffer(GL_FRAMEBUFFER, g_smear_fbo[from]);
        glClearColor(0, 0, 0, 0);
        glClear(GL_COLOR_BUFFER_BIT);
        g_smear_live = 1;
    }
    glBindFramebuffer(GL_FRAMEBUFFER, g_smear_fbo[to]);
    glViewport(0, 0, g_eye_w / 2, g_eye_h / 2);
    glUseProgram(g_smear_prog);
    float p[4] = { g[41], g[42], g[43], g[0] };
    float col[4] = { g[44], g[45], g[46], 2.0f / (float)g_eye_w };
    glUniform4fv(g_smear_p, 1, p);
    glUniform4fv(g_smear_c, 1, col);
    glActiveTexture(GL_TEXTURE2);
    glBindTexture(GL_TEXTURE_2D_ARRAY, g_smear_tex[from][1]);
    glActiveTexture(GL_TEXTURE1);
    glBindTexture(GL_TEXTURE_2D_ARRAY, g_smear_tex[from][0]);
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_2D_ARRAY, g_eye_tex);
    glDrawArrays(GL_TRIANGLES, 0, 3);
    g_smear_at = to;
}

void gfx_vr_resolve(uint32_t out_tex, int srgb_out, const GfxQuad* quads, int nquads, float vignette) {
    float bloom = g_have_grade ? g_grade[24] : 0.0f;
    if (bloom > 0.0f) make_bloom(g_grade);
    if (g_have_grade && g_grade[41] > 0.0f) make_smear(g_grade);
    else g_smear_live = 0;
    glBindTexture(GL_TEXTURE_2D, g_layer_tex[0]);
    glGenerateMipmap(GL_TEXTURE_2D);
    glBindFramebuffer(GL_FRAMEBUFFER, g_out_fbo);
    p_multiview(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, out_tex, 0, 0, 2);
    glViewport(0, 0, g_eye_w, g_eye_h);
    glDisable(GL_SCISSOR_TEST);
    glDisable(GL_DEPTH_TEST);
    glDisable(GL_CULL_FACE);
    glDisable(GL_BLEND);
    glBlendEquation(GL_FUNC_ADD);
    glDepthMask(GL_FALSE);
    glBindVertexArray(g_quad_vao);

    static const float flat[20] = { 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1 };
    const float* g = g_have_grade ? g_grade : flat;
    glUseProgram(g_post_prog);
    glUniform4fv(g_post_grade, 1, g);
    glUniform4fv(g_post_vig, 1, g + 4);
    glUniform4fv(g_post_vigc, 1, g + 8);
    glUniform4fv(g_post_tape, 2, g + 12);
    float misc[4] = { (float)srgb_out, vignette, (float)(g_frame_count % 64) * 0.618034f, bloom };
    glUniform4fv(g_post_misc, 1, misc);
    uint32_t dirt = g_have_grade ? (uint32_t)g_grade[27] : 0;
    float lens[4] = { g_have_grade ? g_grade[25] : 0.0f, dirt && dirt < MAX_TEX && g_tex[dirt].used ? g_grade[26] : 0.0f, 0, 0 };
    glUniform4fv(g_post_lens, 1, lens);
    float vhs[12] = { 0 };
    uint32_t noise = g_have_grade ? (uint32_t)g_grade[28] : 0;
    if (noise >= MAX_TEX || !g_tex[noise].used) noise = 0;
    if (g_have_grade) {
        for (int k = 0; k < 11; k++) vhs[k] = g_grade[29 + k]; // strength .. vignette speed (host.rs OP_GRADE)
        vhs[11] = noise ? 1.0f : 0.0f;
    }
    glUniform4fv(g_post_vhs, 3, vhs);
    float screen[4] = { g_have_grade ? g_grade[40] : 0.0f, g_smear_live ? 1.0f : 0.0f, 0, 0 };
    glUniform4fv(g_post_screen, 1, screen);
    glActiveTexture(GL_TEXTURE6);
    glBindTexture(GL_TEXTURE_2D_ARRAY, g_smear_tex[g_smear_at][0]);
#ifndef __ANDROID__
    { // the simulator notes which screen effects are on, whenever that changes (tools: per-level check)
        static int was = -1;
        int now = !g_have_grade ? 0 : (1 | (g_grade[1] > 0 ? 2 : 0) | (g_grade[2] > 0 ? 4 : 0) | (g_grade[4] > 0 ? 8 : 0) | (g_grade[24] > 0 ? 16 : 0) | (g_grade[25] > 0 ? 32 : 0) |
                                       (g_grade[26] > 0 && g_grade[27] > 0 ? 64 : 0) | (g_grade[12] > 0 ? 128 : 0) | (noise ? 256 : 0) |
                                       (g_grade[40] > 0 ? 512 : 0) | (g_grade[41] > 0 ? 1024 : 0));
        if (now != was) {
            was = now;
            char m[280];
            snprintf(m, sizeof(m), "effects: exposure %.1f tonemap %d grain %d vignette %d bloom %d fringes %d dirt %d tape %d tapenoise %d curve %d smear %d", g_have_grade ? g_grade[0] : 1.0f,
                     !!(now & 2), !!(now & 4), !!(now & 8), !!(now & 16), !!(now & 32), !!(now & 64), !!(now & 128), !!(now & 256), !!(now & 512), !!(now & 1024));
            plat_log(2, m);
        }
    }
#endif
    glActiveTexture(GL_TEXTURE4);
    glBindTexture(GL_TEXTURE_2D, noise ? g_tex[noise].tex : g_white);
    glActiveTexture(GL_TEXTURE3);
    glBindTexture(GL_TEXTURE_3D, g_lut);
    glActiveTexture(GL_TEXTURE2);
    glBindTexture(GL_TEXTURE_2D, lens[1] > 0.0f ? g_tex[dirt].tex : g_white);
    if (lens[1] > 0.0f) decode(&g_tex[dirt], 0);
    glActiveTexture(GL_TEXTURE1);
    glBindTexture(GL_TEXTURE_2D_ARRAY, g_bloom_tex[2]);
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_2D_ARRAY, g_eye_tex);
    glDrawArrays(GL_TRIANGLES, 0, 3);

    // The full-view shade (fades, eyelids), premultiplied.
    glEnable(GL_BLEND);
    glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA);
    glUseProgram(g_shade_prog);
    glUniform1f(g_shade_linear, (float)srgb_out);
    glBindTexture(GL_TEXTURE_2D, g_layer_tex[1]);
    glDrawArrays(GL_TRIANGLES, 0, 3);

    // Panels in the world.
    glUseProgram(g_quad_prog);
    float mvp[32];
    for (int e = 0; e < 2; e++) {
        M4 m = m4mul(m4proj(g_eyes[e].tl, g_eyes[e].tr, g_eyes[e].tu, g_eyes[e].td, 0.02f, 100.0f), m4view(g_eyes[e].pos, g_eyes[e].rot));
        memcpy(mvp + 16 * e, m.m, 64);
    }
    glUniformMatrix4fv(g_quad_mvp, 2, GL_FALSE, mvp);
    for (int q = 0; q < nquads; q++) {
        float pts[16];
        for (int k = 0; k < 4; k++) { pts[k * 4] = quads[q].p[k].x; pts[k * 4 + 1] = quads[q].p[k].y; pts[k * 4 + 2] = quads[q].p[k].z; pts[k * 4 + 3] = 1; }
        float mode[4] = { quads[q].tex != GFX_QUAD_SOLID ? 1.0f : 0.0f, (float)srgb_out, quads[q].tex == GFX_QUAD_UI ? 0.75f : 0.0f, 0 };
        glUniform4fv(g_quad_pts, 4, pts);
        glUniform4fv(g_quad_color, 1, quads[q].color);
        glUniform4fv(g_quad_mode, 1, mode);
        glBindTexture(GL_TEXTURE_2D, quads[q].tex == GFX_QUAD_UI ? g_layer_tex[0] : quads[q].tex == GFX_QUAD_PANEL ? g_panel_tex : g_white);
        glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    }
    glBindVertexArray(0);
    glBindFramebuffer(GL_FRAMEBUFFER, 0);
    gl_log("resolve");
}
