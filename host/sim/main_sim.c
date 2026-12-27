// VR simulator for the PC: the Quest host's game loop (vr/) with a scripted headset and controllers, showing and
// saving both eyes. For testing without the headset.
// Usage: tatsim <root> [-script file] [-out dir] [-boot "a;b"] [-msaa N]
// Script lines "<frame> <command>" (any order; 72 frames per second):
//   head x y z yaw pitch      head pose (metres from the recentre point, degrees; yaw right, pitch down)
//   hand l|r x y z yaw pitch  controller pose
//   press|release l|r primary|secondary|stick|menu
//   trigger l|r v             grip l|r v           stick l|r x y
//   point u v                 aim the right hand at the UI panel (u right, v down, 0..1)
//   dev warp|give             with -boot testwarp: stand before the next interactable; get flashlight + Tattletail
//   recentre | shot | quit
// The boot text's lines are separated with ";".
#define SDL_MAIN_HANDLED
#include "../jg_core.h"
#include "../vr/gl_vr.h"
#include "../vr/vr_app.h"
#include "../vr/vr_shared.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <direct.h>
#endif

void plat_log(int level, const char* msg) {
    static const char* tag[] = { "ERROR", "warn", "info" };
    fprintf(stderr, "[%s] %s\n", tag[level < 0 || level > 2 ? 2 : level], msg);
    fflush(stderr);
}
static uint64_t fake_ns = 3600ull * 1000000000ull;
uint64_t plat_time_ns(void) { return fake_ns; }
void plat_random(uint8_t* out, uint32_t n) {
    static uint64_t s = 0x9E3779B97F4A7C15ull;
    for (uint32_t i = 0; i < n; i++) { s ^= s << 13; s ^= s >> 7; s ^= s << 17; out[i] = (uint8_t)s; }
}

static uint32_t crc_table[256];
static void crc_init(void) {
    for (uint32_t n = 0; n < 256; n++) {
        uint32_t c = n;
        for (int k = 0; k < 8; k++) c = (c & 1) ? 0xedb88320u ^ (c >> 1) : c >> 1;
        crc_table[n] = c;
    }
}
static uint32_t crc(uint32_t c, const uint8_t* b, size_t n) {
    c ^= 0xffffffffu;
    for (size_t i = 0; i < n; i++) c = crc_table[(c ^ b[i]) & 0xff] ^ (c >> 8);
    return c ^ 0xffffffffu;
}
static void be32(uint8_t* p, uint32_t v) { p[0] = v >> 24; p[1] = v >> 16; p[2] = v >> 8; p[3] = v; }
static void chunk(FILE* f, const char* type, const uint8_t* data, uint32_t len) {
    uint8_t h[8], t[4];
    be32(h, len);
    memcpy(h + 4, type, 4);
    fwrite(h, 1, 8, f);
    if (len) fwrite(data, 1, len, f);
    be32(t, crc(crc(0, (const uint8_t*)type, 4), data, len));
    fwrite(t, 1, 4, f);
}
// Stored-deflate PNG; rows bottom-up as GL reads them.
static int write_png(const char* path, const uint8_t* rgba, int w, int h) {
    FILE* f = fopen(path, "wb");
    if (!f) return 0;
    static const uint8_t sig[8] = { 137, 80, 78, 71, 13, 10, 26, 10 };
    fwrite(sig, 1, 8, f);
    uint8_t ihdr[13] = { 0 };
    be32(ihdr, (uint32_t)w);
    be32(ihdr + 4, (uint32_t)h);
    ihdr[8] = 8; ihdr[9] = 6;
    chunk(f, "IHDR", ihdr, 13);
    size_t row = (size_t)w * 4 + 1, raw_len = row * h;
    uint8_t* raw = (uint8_t*)malloc(raw_len);
    for (int y = 0; y < h; y++) {
        raw[y * row] = 0;
        memcpy(raw + y * row + 1, rgba + (size_t)(h - 1 - y) * w * 4, (size_t)w * 4);
    }
    uint8_t* z = (uint8_t*)malloc(2 + raw_len + (raw_len / 65535 + 1) * 5 + 4);
    size_t o = 0;
    z[o++] = 0x78; z[o++] = 0x01;
    uint32_t a = 1, b = 0;
    for (size_t p = 0; p < raw_len; p += 65535) {
        size_t n = raw_len - p < 65535 ? raw_len - p : 65535;
        z[o++] = (p + n >= raw_len) ? 1 : 0;
        z[o++] = n & 0xff; z[o++] = n >> 8; z[o++] = ~n & 0xff; z[o++] = (~n >> 8) & 0xff;
        memcpy(z + o, raw + p, n);
        o += n;
    }
    for (size_t p = 0; p < raw_len; p++) { a = (a + raw[p]) % 65521; b = (b + a) % 65521; }
    be32(z + o, (b << 16) | a);
    o += 4;
    chunk(f, "IDAT", z, (uint32_t)o);
    chunk(f, "IEND", NULL, 0);
    fclose(f);
    free(raw);
    free(z);
    return 1;
}

typedef struct { int frame; char cmd[16], a[16], b[16]; float v[5]; } Line;
static int cmp_line(const void* x, const void* y) {
    const Line* a = x;
    const Line* b = y;
    return a->frame != b->frame ? a->frame - b->frame : 0;
}

// yaw right, pitch down, in the engine's space.
static Q4 look(float yaw, float pitch) {
    float d = 3.14159265f / 180.0f;
    Q4 p = q4(sinf(pitch * d * 0.5f), 0, 0, cosf(pitch * d * 0.5f));
    return qmul(qyaw(yaw * d), p);
}

static uint32_t button(const char* n) {
    return !strcmp(n, "primary") ? HB_PRIMARY : !strcmp(n, "secondary") ? HB_SECONDARY : !strcmp(n, "stick") ? HB_STICK : !strcmp(n, "menu") ? HB_MENU : 0;
}

uint64_t plat_time_ns_real(void) { return (uint64_t)((double)SDL_GetPerformanceCounter() * 1e9 / (double)SDL_GetPerformanceFrequency()); }

int main(int argc, char** argv) {
    if (argc < 2) { fprintf(stderr, "usage: tatsim <root> [-script file] [-out dir] [-boot lines] [-msaa n]\n"); return 2; }
    const char* root = argv[1];
    const char* script_path = NULL;
    const char* out = "out";
    int msaa = 1, eye_w = 720; // half the Quest's recommended size
    for (int i = 2; i < argc; i++) {
        if (!strcmp(argv[i], "-script") && i + 1 < argc) script_path = argv[++i];
        else if (!strcmp(argv[i], "-out") && i + 1 < argc) out = argv[++i];
        else if (!strcmp(argv[i], "-msaa") && i + 1 < argc) msaa = atoi(argv[++i]);
        else if (!strcmp(argv[i], "-eye") && i + 1 < argc) eye_w = atoi(argv[++i]);
        else if (!strcmp(argv[i], "-boot") && i + 1 < argc) {
            char kv[256];
            snprintf(kv, sizeof(kv), "JG_BOOT=%s", argv[++i]);
            jg_core_set_env(kv);
        }
    }
    static Line lines[4096];
    int nlines = 0;
    if (script_path) {
        FILE* f = fopen(script_path, "r");
        if (!f) { fprintf(stderr, "cannot open %s\n", script_path); return 2; }
        char s[256];
        while (nlines < 4096 && fgets(s, sizeof(s), f)) {
            Line l = { 0 };
            int at = 0;
            if (s[0] == '#' || sscanf(s, "%d %15s%n", &l.frame, l.cmd, &at) < 2) continue;
            const char* r = s + at;
            if (!strcmp(l.cmd, "head")) sscanf(r, "%f %f %f %f %f", &l.v[0], &l.v[1], &l.v[2], &l.v[3], &l.v[4]);
            else if (!strcmp(l.cmd, "hand")) sscanf(r, "%15s %f %f %f %f %f", l.a, &l.v[0], &l.v[1], &l.v[2], &l.v[3], &l.v[4]);
            else if (!strcmp(l.cmd, "press") || !strcmp(l.cmd, "release")) sscanf(r, "%15s %15s", l.a, l.b);
            else if (!strcmp(l.cmd, "trigger") || !strcmp(l.cmd, "grip")) sscanf(r, "%15s %f", l.a, &l.v[0]);
            else if (!strcmp(l.cmd, "stick")) sscanf(r, "%15s %f %f", l.a, &l.v[0], &l.v[1]);
            else if (!strcmp(l.cmd, "dev") || !strcmp(l.cmd, "swing")) sscanf(r, "%15s", l.a);
            else if (!strcmp(l.cmd, "point")) sscanf(r, "%f %f", &l.v[0], &l.v[1]);
            else if (!strcmp(l.cmd, "setup")) sscanf(r, "%15s", l.a);
            lines[nlines++] = l;
        }
        fclose(f);
        // Stable order for lines of one frame.
        for (int i = 1; i < nlines; i++)
            for (int j = i; j > 0 && cmp_line(&lines[j - 1], &lines[j]) > 0; j--) { Line t = lines[j]; lines[j] = lines[j - 1]; lines[j - 1] = t; }
    }
    crc_init();
#ifdef _WIN32
    _mkdir(out);
#endif
    SDL_SetMainReady();
    if (SDL_Init(SDL_INIT_VIDEO | SDL_INIT_AUDIO) != 0) { fprintf(stderr, "SDL_Init: %s\n", SDL_GetError()); return 1; }
    SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, 4);
    SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, 5);
    SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_CORE);
    const int EW = eye_w, EH = eye_w * 11 / 10;
    SDL_Window* win = SDL_CreateWindow("Tattletail VR (both eyes)", SDL_WINDOWPOS_CENTERED, SDL_WINDOWPOS_CENTERED, EW * 2, EH, SDL_WINDOW_OPENGL | SDL_WINDOW_SHOWN);
    if (!win || !SDL_GL_CreateContext(win)) { fprintf(stderr, "window: %s\n", SDL_GetError()); return 1; }
    SDL_GL_SetSwapInterval(0);
    if (!gfx_vr_init(1280, 720, EW, EH, msaa)) return 1;

    GLuint out_tex, read_fbo;
    glGenTextures(1, &out_tex);
    glBindTexture(GL_TEXTURE_2D_ARRAY, out_tex);
    glTexImage3D(GL_TEXTURE_2D_ARRAY, 0, GL_RGBA8, EW, EH, 2, 0, GL_RGBA, GL_UNSIGNED_BYTE, NULL);
    glTexParameteri(GL_TEXTURE_2D_ARRAY, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glGenFramebuffers(1, &read_fbo);

    SDL_AudioSpec want = { 0 }, have;
    want.freq = 48000; want.format = AUDIO_S16SYS; want.channels = 2; want.samples = 1024;
    SDL_AudioDeviceID dev = SDL_OpenAudioDevice(NULL, 0, &want, &have, 0);
    static int16_t abuf[1024 * 2];

    jg_core_set_save_root(out);
    // As the headset does from brightness.txt (tools/make-data.ps1).
    if (getenv("JG_BRIGHTNESS")) { static char bv[64]; snprintf(bv, sizeof(bv), "JG_BRIGHTNESS=%s", getenv("JG_BRIGHTNESS")); jg_core_set_env(bv); }
    if (jg_core_init(root) != 0 || jg_core_start(1280, 720) == 0) { fprintf(stderr, "core failed to start\n"); return 1; }
    vr_app_init(out);
    if (dev) SDL_PauseAudioDevice(dev, 0);

    VrFrame in;
    memset(&in, 0, sizeof(in));
    in.head_valid = 1;
    in.head_q = qid();
    in.head_p = v3(0, 1.6f, 0);
    float d = 3.14159265f / 180.0f;
    for (int e = 0; e < 2; e++) {
        in.eye[e].pos = v3(e ? 0.0315f : -0.0315f, 0, 0);
        in.eye[e].rot = qid();
        in.eye[e].tl = tanf(-(e ? 42.0f : 50.0f) * d);
        in.eye[e].tr = tanf((e ? 50.0f : 42.0f) * d);
        in.eye[e].tu = tanf(47.0f * d);
        in.eye[e].td = tanf(-49.0f * d);
    }
    for (int i = 0; i < 2; i++) {
        in.hand[i].valid = 1;
        in.hand[i].grip_q = in.hand[i].aim_q = qid();
        in.hand[i].grip_p = in.hand[i].aim_p = v3(i ? 0.2f : -0.2f, 1.3f, 0.3f);
    }
    int next = 0, shot_n = 0, quit = 0;
    // seek: the right hand looks around until something is in reach; the script's clock waits.
    // swing: the right hand shakes (the flashlight's charging) until "swing 0".
    int seek = -1, paused = 0, swing = 0, setup = -1;
    V3 swing_at = { 0 };
    uint8_t* px = malloc((size_t)EW * 2 * EH * 4);
    uint8_t* one = malloc((size_t)EW * EH * 4);
    uint64_t audio_frac = 0;
    for (int frame = 0; !quit && frame < 2000000; frame++) {
        SDL_Event ev;
        while (SDL_PollEvent(&ev)) if (ev.type == SDL_QUIT) quit = 1;
        int want_shot = 0;
        uint32_t dev_btn = 0;
        for (; next < nlines && seek < 0 && lines[next].frame <= frame - paused; next++) {
            const Line* l = &lines[next];
            int h = l->a[0] == 'r';
            if (!strcmp(l->cmd, "head")) { in.head_p = v3(l->v[0], 1.6f + l->v[1], l->v[2]); in.head_q = look(l->v[3], l->v[4]); }
            else if (!strcmp(l->cmd, "hand")) {
                in.hand[h].grip_p = in.hand[h].aim_p = v3(l->v[0], 1.6f + l->v[1], l->v[2]);
                in.hand[h].grip_q = in.hand[h].aim_q = look(l->v[3], l->v[4]);
            }
            else if (!strcmp(l->cmd, "press")) in.hand[h].buttons |= button(l->b);
            else if (!strcmp(l->cmd, "release")) in.hand[h].buttons &= ~button(l->b);
            else if (!strcmp(l->cmd, "trigger")) in.hand[h].trigger = l->v[0];
            else if (!strcmp(l->cmd, "grip")) in.hand[h].grip = l->v[0];
            else if (!strcmp(l->cmd, "stick")) { in.hand[h].sx = l->v[0]; in.hand[h].sy = l->v[1]; }
            else if (!strcmp(l->cmd, "point")) {
                V3 c[4];
                vr_app_panel_corners(c); // head space
                V3 top = v3add(c[0], v3mul(v3sub(c[1], c[0]), l->v[0]));
                V3 p = v3add(top, v3mul(v3sub(c[3], c[0]), l->v[1]));
                // Into tracking space, then aim from the hand.
                V3 world = v3add(in.head_p, qrot(in.head_q, p));
                V3 dir = v3norm(v3sub(world, in.hand[1].aim_p));
                in.hand[1].aim_q = in.hand[1].grip_q = look(atan2f(dir.x, dir.z) / d, -asinf(dir.y) / d);
            }
            else if (!strcmp(l->cmd, "dev")) dev_btn = !strcmp(l->a, "warp") ? JG_BTN_MINUS : !strcmp(l->a, "give") ? JG_BTN_STICKR : !strcmp(l->a, "flip") ? JG_BTN_STICKL : 0;
            else if (!strcmp(l->cmd, "recentre")) vr_app_recentre();
            else if (!strcmp(l->cmd, "setup")) setup = atoi(l->a); // a first-launch page instead of the game; -1: the game
            else if (!strcmp(l->cmd, "seek")) seek = 0;
            else if (!strcmp(l->cmd, "swing")) { swing = l->a[0] != '0'; swing_at = in.hand[1].grip_p; }
            else if (!strcmp(l->cmd, "shot")) want_shot = 1;
            else if (!strcmp(l->cmd, "quit")) quit = 1;
        }
        if (seek >= 0) {
            // Three frames a direction: 19 x 15 directions, from straight ahead outwards and down.
            int k = seek / 3, ky = k % 19, kp = k / 19;
            float yaw = (float)((ky + 1) / 2) * 6.0f * (ky & 1 ? 1.0f : -1.0f);
            in.hand[1].grip_q = in.hand[1].aim_q = look(yaw, (float)kp * 6.0f - 12.0f);
            seek++;
            paused++;
        }
        if (swing) in.hand[1].grip_p = in.hand[1].aim_p = v3add(swing_at, v3(0, 0.09f * sinf((float)frame * 0.55f), 0));
        in.dt = 1.0f / 72.0f;
        in.dev_buttons = dev_btn;
        fake_ns += 1000000000ull / 72;
        VrHaptics hap = { 0 };
        uint64_t t0 = SDL_GetPerformanceCounter();
        if (setup >= 0) vr_app_setup(&in, setup, setup == 2 ? "/sdcard/Android/data/com.tatport.tattletail/files" : "/sdcard/Tattletail");
        else if (!vr_app_frame(&in, &hap)) quit = 1;
        if (seek >= 0 && (hap.amplitude[1] > 0 || seek > 3 * 19 * 15)) {
            fprintf(stderr, "[info] seek %s after %d frames\n", hap.amplitude[1] > 0 ? "found something" : "FOUND NOTHING", seek);
            seek = -1;
        }
        vr_app_resolve(out_tex, 0);
        uint64_t t1 = SDL_GetPerformanceCounter();
        if (jg_core_dead()) { fprintf(stderr, "core died at frame %d\n", frame); quit = 1; }
        static double sum;
        static int n;
        sum += (double)(t1 - t0) * 1000.0 / SDL_GetPerformanceFrequency();
        if (++n == 144) {
            float ms[3], draws;
            vr_app_times(ms, &draws);
            fprintf(stderr, "[info] sim frame %d: %.2f ms per frame (logic %.2f, draw list %.2f, GL %.2f, %.0f draws)\n", frame, sum / n, ms[0], ms[1], ms[2], draws);
            sum = 0; n = 0;
        }
        // Both eyes side by side into the window (and a file for shots).
        if (want_shot || frame % 4 == 0) {
            for (int e = 0; e < 2; e++) {
                glBindFramebuffer(GL_READ_FRAMEBUFFER, read_fbo);
                glFramebufferTextureLayer(GL_READ_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, out_tex, 0, e);
                glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);
                glDisable(GL_SCISSOR_TEST);
                glBlitFramebuffer(0, 0, EW, EH, e * EW, 0, e * EW + EW, EH, GL_COLOR_BUFFER_BIT, GL_NEAREST);
                if (want_shot) {
                    glReadBuffer(GL_COLOR_ATTACHMENT0);
                    glReadPixels(0, 0, EW, EH, GL_RGBA, GL_UNSIGNED_BYTE, one);
                    for (int y = 0; y < EH; y++) memcpy(px + ((size_t)y * EW * 2 + e * EW) * 4, one + (size_t)y * EW * 4, (size_t)EW * 4);
                }
            }
            if (want_shot) {
                for (size_t i = 3; i < (size_t)EW * 2 * EH * 4; i += 4) px[i] = 255;
                char p[600];
                snprintf(p, sizeof(p), "%s/shot_%02d_f%05d.png", out, shot_n++, frame);
                if (write_png(p, px, EW * 2, EH)) fprintf(stderr, "shot %s\n", p);
            }
            SDL_GL_SwapWindow(win);
        }
        // 48000 / 72 audio frames per video frame.
        audio_frac += 48000;
        uint32_t na = (uint32_t)(audio_frac / 72);
        audio_frac %= 72;
        jg_core_audio(abuf, na);
        if (dev && SDL_GetQueuedAudioSize(dev) < 48000 * 4) SDL_QueueAudio(dev, abuf, na * 4);
    }
    jg_core_quit();
    return 0;
}
