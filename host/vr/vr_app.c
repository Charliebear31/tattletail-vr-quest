// The VR game loop shared by the Quest host and the PC simulator: recentring, controls, comfort options and the
// panels in the world.
//
// Controls (Touch): left stick walk (click or left grip: run), right stick turn; right trigger or A interact /
// confirm; B jump / back; shake the flashlight (or left trigger) to charge it; menu button pause; Y (or X) the
// VR options; in menus point with the right hand and pull the trigger.
#include "vr_app.h"
#include "vr_shared.h"
#include "font5x7.h"
#include "../jg_core.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define PI 3.14159265f
#define PANEL_W 640
#define PANEL_H 400
#define UI_WIDTH 2.9f // metres at 2 m: about one panel pixel per display pixel on Quest 2, so the HUD's small text stays sharp

typedef struct {
    int turn;       // 0 snap 45, 1 snap 30, 2 smooth
    int vignette;   // 1 = darken the edges while moving
    int move_head;  // 1 = walk where the head looks, 0 = where the body faces
    int height_cm;  // added to the eye height
} Settings;

static Settings g_set = { 2, 1, 1, 0 };
#define SMOOTH_TURN_DEG_S 200.0f
static char g_cfg[600];

static V3 g_neutral;          // tracking-space head position at the last recentre
static float g_yaw;           // tracking-space heading at the last recentre
static int g_recentred = 1;   // tell the core next tick
static int g_have_neutral;
static uint32_t g_camera;     // the core's camera counter
static uint32_t g_prev_buttons[2];
static int g_snap_armed = 1;
static float g_vignette;
static int g_menu_open, g_menu_row;
static int g_picture, g_picture_start;
static char g_picture_cfg[600];
static float g_ui_yaw;        // the main menu's heading in the world
static int g_ui_placed;
static int g_nav_armed = 1;
static uint32_t g_flags_prev;
static V3 g_hand_prev;
static V3 g_vel_prev;
static float g_shake_wait, g_shake_time;
static uint64_t g_tick_ns, g_render_ns;
static uint32_t g_time_frames;
static int g_touch_prev;

static GfxQuad g_quads[12];
static int g_nquads;
static V3 g_ui_corners[4];

// The picture choices: eye buffer size (of the recommended size), samples, how strongly the edges are foveated.
// The size and samples apply from the next start.
static const struct { const char* name; float scale; int msaa; float fovea; } k_pictures[] = {
    { "SMOOTH", 0.65f, 2, 8.0f }, { "SHARPER", 0.75f, 2, 4.0f }, { "SHARPEST - CHOPPY", 0.85f, 4, 2.0f },
};
#define PICTURES 3

static int saved_picture(const char* save_dir) {
    char path[600];
    snprintf(path, sizeof(path), "%s/picture.cfg", save_dir);
    int p = 0;
    FILE* f = fopen(path, "r");
    if (f) {
        if (fscanf(f, "%d", &p) != 1 || p < 0 || p >= PICTURES) p = 0;
        fclose(f);
    }
    return p;
}

void vr_app_picture(const char* save_dir, float* scale, int* msaa) {
    int p = saved_picture(save_dir);
    *scale = k_pictures[p].scale;
    *msaa = k_pictures[p].msaa;
    gfx_vr_fovea = k_pictures[p].fovea;
}

static void save_settings(void) {
    FILE* f = fopen(g_cfg, "w");
    if (!f) return;
    fprintf(f, "%d %d %d %d 2\n", g_set.turn, g_set.vignette, g_set.move_head, g_set.height_cm);
    fclose(f);
}

void vr_app_init(const char* save_dir) {
    snprintf(g_cfg, sizeof(g_cfg), "%s/vr.cfg", save_dir);
    snprintf(g_picture_cfg, sizeof(g_picture_cfg), "%s/picture.cfg", save_dir);
    g_picture = g_picture_start = saved_picture(save_dir);
    FILE* f = fopen(g_cfg, "r");
    if (f) {
        Settings s;
        int version = 1;
        if (fscanf(f, "%d %d %d %d %d", &s.turn, &s.vignette, &s.move_head, &s.height_cm, &version) >= 4 && s.turn >= 0 && s.turn <= 2) {
            // Files from before smooth turning became the default hold the old default, snap.
            if (version < 2) s.turn = 2;
            g_set = s;
        }
        fclose(f);
    }
}

void vr_app_recentre(void) { g_have_neutral = 0; }
void vr_app_panel_corners(V3 out[4]) { memcpy(out, g_ui_corners, sizeof(g_ui_corners)); }

// ------------------------------------------------------------------ the options panel

static void fill(uint8_t* img, int x, int y, int w, int h, uint32_t rgba) {
    for (int j = y; j < y + h && j < PANEL_H; j++)
        for (int i = x; i < x + w && i < PANEL_W; i++) {
            // Rows bottom-first, as textures are.
            uint8_t* p = img + ((PANEL_H - 1 - j) * PANEL_W + i) * 4;
            p[0] = rgba >> 24; p[1] = rgba >> 16; p[2] = rgba >> 8; p[3] = rgba;
        }
}

static void text(uint8_t* img, int x, int y, int k, const char* s, uint32_t rgba) {
    for (; *s; s++, x += 6 * k) {
        for (size_t g = 0; g < sizeof(k_font) / sizeof(k_font[0]); g++) {
            if (k_font[g].c != *s) continue;
            for (int r = 0; r < 7; r++)
                for (int c = 0; c < 5; c++)
                    if (k_font[g].r[r] & (16 >> c)) fill(img, x + c * k, y + r * k, k, k, rgba);
        }
    }
}

enum { ROW_PICTURE, ROW_TURN, ROW_VIGNETTE, ROW_MOVE, ROW_HEIGHT, ROW_RECENTRE, ROW_CLOSE, ROW_COUNT };
#define ROW_STEP 40


static void draw_menu(void) {
    static uint8_t img[PANEL_W * PANEL_H * 4];
    static const char* const turns[] = { "SNAP 45", "SNAP 30", "SMOOTH" };
    char row[ROW_COUNT][40];
    snprintf(row[ROW_PICTURE], 40, "PICTURE: %s%s", k_pictures[g_picture].name, g_picture != g_picture_start ? " (RESTART)" : "");
    snprintf(row[ROW_TURN], 40, "TURNING: %s", turns[g_set.turn]);
    snprintf(row[ROW_VIGNETTE], 40, "COMFORT EDGES: %s", g_set.vignette ? "ON" : "OFF");
    snprintf(row[ROW_MOVE], 40, "WALK: %s", g_set.move_head ? "WHERE YOU LOOK" : "BODY");
    snprintf(row[ROW_HEIGHT], 40, "HEIGHT: %s%d CM", g_set.height_cm > 0 ? "+" : "", g_set.height_cm);
    snprintf(row[ROW_RECENTRE], 40, "RECENTRE VIEW");
    snprintf(row[ROW_CLOSE], 40, "CLOSE");
    fill(img, 0, 0, PANEL_W, PANEL_H, 0x101018e6);
    text(img, 40, 26, 5, "VR OPTIONS", 0xffd85aff);
    for (int i = 0; i < ROW_COUNT; i++) {
        if (i == g_menu_row) fill(img, 24, 84 + i * ROW_STEP, PANEL_W - 48, 34, 0x50406080);
        text(img, 40, 90 + i * ROW_STEP, 3, row[i], i == g_menu_row ? 0xffffffff : 0xb0b0c0ff);
    }
    text(img, 40, 374, 2, "STICK: CHOOSE   A OR TRIGGER: CHANGE   Y: CLOSE", 0x808090ff);
    gfx_vr_panel_image(PANEL_W, PANEL_H, img);
}

static void menu_change(int dir) {
    switch (g_menu_row) {
    case ROW_PICTURE: {
        g_picture = (g_picture + (dir < 0 ? PICTURES - 1 : 1)) % PICTURES;
        FILE* f = fopen(g_picture_cfg, "w");
        if (f) { fprintf(f, "%d\n", g_picture); fclose(f); }
        break;
    }
    case ROW_TURN: g_set.turn = (g_set.turn + (dir < 0 ? 2 : 1)) % 3; break;
    case ROW_VIGNETTE: g_set.vignette = !g_set.vignette; break;
    case ROW_MOVE: g_set.move_head = !g_set.move_head; break;
    case ROW_HEIGHT:
        g_set.height_cm += dir < 0 ? -5 : 5;
        if (g_set.height_cm > 50) g_set.height_cm = -30;
        if (g_set.height_cm < -30) g_set.height_cm = 50;
        break;
    case ROW_RECENTRE: vr_app_recentre(); break;
    case ROW_CLOSE: g_menu_open = 0; break;
    }
    save_settings();
    draw_menu();
}

// ------------------------------------------------------------------ panels in the world

// A panel `w` x `h` metres, `dist` straight ahead of the eyes and `drop` below them: its corners in head space, so
// it stays put in the view however the head turns.
static void panel_corners(float dist, float drop, float w, float h, V3 out[4]) {
    float x = w * 0.5f, y = h * 0.5f;
    out[0] = v3(-x, y - drop, dist);
    out[1] = v3(x, y - drop, dist);
    out[2] = v3(x, -y - drop, dist);
    out[3] = v3(-x, -y - drop, dist);
}
// Stands a panel made by panel_corners in the world, at heading `yaw` in front of the recentre point.
static void stand_in_world(V3 c[4], float yaw, V3 head_p, Q4 head_q) {
    Q4 q = qyaw(yaw), inv = qconj(head_q);
    for (int i = 0; i < 4; i++) c[i] = qrot(inv, v3sub(qrot(q, c[i]), head_p));
}

static void add_quad(int tex, const V3 p[4], float r, float g, float b, float a) {
    if (g_nquads >= 12) return;
    GfxQuad* q = &g_quads[g_nquads++];
    q->tex = tex;
    memcpy(q->p, p, sizeof(q->p));
    q->color[0] = r; q->color[1] = g; q->color[2] = b; q->color[3] = a;
}

// A thin ribbon from a to b (head space), facing the head.
static void add_beam(V3 a, V3 b, float width, float r, float g, float bl, float al) {
    V3 side = v3mul(v3norm(v3cross(v3sub(b, a), v3mul(a, -1.0f))), width * 0.5f);
    V3 p[4] = { v3sub(b, side), v3add(b, side), v3add(a, side), v3sub(a, side) };
    add_quad(GFX_QUAD_SOLID, p, r, g, bl, al);
}

// Where the ray (o, d) crosses the panel: u, v in 0..1 (v down) and the distance.
static int hit_panel(const V3 c[4], V3 o, V3 d, float* u, float* v, float* t) {
    V3 ex = v3sub(c[1], c[0]), ey = v3sub(c[3], c[0]);
    V3 n = v3cross(ex, ey);
    float den = v3dot(n, d);
    if (fabsf(den) < 1e-6f) return 0;
    float k = v3dot(n, v3sub(c[0], o)) / den;
    if (k <= 0) return 0;
    V3 p = v3sub(v3add(o, v3mul(d, k)), c[0]);
    *u = v3dot(p, ex) / v3dot(ex, ex);
    *v = v3dot(p, ey) / v3dot(ey, ey);
    *t = k;
    return *u >= 0 && *u <= 1 && *v >= 0 && *v <= 1;
}

static float wrap_angle(float a) {
    while (a > PI) a -= 2 * PI;
    while (a < -PI) a += 2 * PI;
    return a;
}

// ------------------------------------------------------------------ the frame

int vr_app_frame(const VrFrame* in, VrHaptics* hap) {
    memset(hap, 0, sizeof(*hap));
    float dt = in->dt > 0.1f ? 0.1f : in->dt;
    JgVrOut core;
    jg_core_vr_out(&core);
    int gameplay = (core.flags & JG_VR_GAMEPLAY) != 0;

    // Another camera (a scene change, a cinematic): face it the way the player is facing now.
    if (core.camera != g_camera) { g_camera = core.camera; g_have_neutral = 0; }
    if (!g_have_neutral && in->head_valid) {
        g_neutral = in->head_p;
        g_yaw = qheading(in->head_q);
        g_have_neutral = 1;
        g_recentred = 1;
        g_ui_placed = 0;
    }
    Q4 unyaw = qyaw(-g_yaw);
    V3 head_p = qrot(unyaw, v3sub(in->head_p, g_neutral));
    Q4 head_q = qmul(unyaw, in->head_q);
    head_p.y += g_set.height_cm * 0.01f;

    const VrHandState* L = &in->hand[0];
    const VrHandState* R = &in->hand[1];
    uint32_t down[2] = { L->buttons & ~g_prev_buttons[0], R->buttons & ~g_prev_buttons[1] };
    g_prev_buttons[0] = L->buttons;
    g_prev_buttons[1] = R->buttons;
    static int trig_was;
    int trig = R->trigger > (trig_was ? 0.35f : 0.6f);
    int trig_down = trig && !trig_was;
    trig_was = trig;
    // A pull keeps the meaning it began with (use / menu click) until it is let go: using something takes the
    // player's input away for a moment, and a trigger still held must not count as a second pull after it.
    static int trig_use;
    if (trig_down) trig_use = gameplay && !g_menu_open;

    if (core.flags & JG_VR_RECENTRE) vr_app_recentre();
    if ((down[0] & (HB_SECONDARY | HB_PRIMARY)) || ((core.flags & JG_VR_OPTIONS) && !g_menu_open)) {
        g_menu_open = !g_menu_open;
        g_menu_row = 0;
        if (g_menu_open) draw_menu();
    }

    JgVrInput vin;
    memset(&vin, 0, sizeof(vin));
    vin.flags = JG_VR_ENABLED | (g_recentred ? JG_VR_RECENTERED : 0);
    g_recentred = 0;
    memcpy(vin.head_pos, &head_p, 12);
    memcpy(vin.head_rot, &head_q, 16);
    V3 hp[2], ap[2];
    Q4 aq[2];
    for (int i = 0; i < 2; i++) {
        const VrHandState* h = &in->hand[i];
        V3 off = v3(0, g_set.height_cm * 0.01f, 0);
        hp[i] = v3add(qrot(unyaw, v3sub(h->grip_p, g_neutral)), off);
        ap[i] = v3add(qrot(unyaw, v3sub(h->aim_p, g_neutral)), off);
        aq[i] = qmul(unyaw, h->aim_q);
        Q4 gq = qmul(unyaw, h->grip_q);
        vin.hand[i].valid = h->valid && !g_menu_open;
        memcpy(vin.hand[i].grip_pos, &hp[i], 12);
        memcpy(vin.hand[i].grip_rot, &gq, 16);
        memcpy(vin.hand[i].aim_pos, &ap[i], 12);
        memcpy(vin.hand[i].aim_rot, &aq[i], 16);
        vin.hand[i].trigger = h->trigger;
        vin.hand[i].grip = h->grip;
    }
    // Culling: a symmetric view wide enough for both eyes.
    for (int e = 0; e < 2; e++) {
        float x = fmaxf(fabsf(in->eye[e].tl), fabsf(in->eye[e].tr)), y = fmaxf(fabsf(in->eye[e].td), fabsf(in->eye[e].tu));
        vin.cull_x = fmaxf(vin.cull_x, x * 1.05f);
        vin.cull_y = fmaxf(vin.cull_y, y * 1.05f);
    }

    JgInput pad;
    memset(&pad, 0, sizeof(pad));
    pad.buttons = in->dev_buttons;
    float move = 0, turning = 0;
    int pointing = g_menu_open || !gameplay;
    if (g_menu_open) {
        if (L->sy > 0.6f || L->sy < -0.6f || L->sx > 0.6f || L->sx < -0.6f) {
            if (g_nav_armed) {
                if (L->sy > 0.6f) g_menu_row = (g_menu_row + ROW_COUNT - 1) % ROW_COUNT;
                else if (L->sy < -0.6f) g_menu_row = (g_menu_row + 1) % ROW_COUNT;
                else menu_change(L->sx > 0 ? 1 : -1);
                draw_menu();
            }
            g_nav_armed = 0;
        } else g_nav_armed = 1;
        if ((down[1] & HB_PRIMARY) || trig_down) menu_change(1);
        if (down[1] & HB_SECONDARY) g_menu_open = 0;
    } else {
        float lx = fabsf(L->sx) > 0.15f ? L->sx : 0, ly = fabsf(L->sy) > 0.15f ? L->sy : 0;
        if (gameplay && g_set.move_head) {
            float h = qheading(head_q);
            pad.lx = lx * cosf(h) + ly * sinf(h);
            pad.ly = -lx * sinf(h) + ly * cosf(h);
        } else { pad.lx = lx; pad.ly = ly; }
        move = fminf(1.0f, sqrtf(lx * lx + ly * ly));
        if (gameplay) {
            if (g_set.turn == 2) {
                if (fabsf(R->sx) > 0.2f) { vin.turn_deg = R->sx * SMOOTH_TURN_DEG_S * dt; turning = fabsf(R->sx); }
            } else {
                if (fabsf(R->sx) > 0.6f && g_snap_armed) {
                    vin.turn_deg = (R->sx > 0 ? 1 : -1) * (g_set.turn == 0 ? 45.0f : 30.0f);
                    g_snap_armed = 0;
                } else if (fabsf(R->sx) < 0.3f) g_snap_armed = 1;
            }
            if (R->buttons & HB_PRIMARY) pad.buttons |= JG_BTN_A;
        } else {
            if (R->buttons & HB_PRIMARY) pad.buttons |= JG_BTN_A;
        }
        if (trig && trig_use) pad.buttons |= JG_BTN_ZR;
        if (R->buttons & HB_SECONDARY) pad.buttons |= JG_BTN_B;
        if ((L->buttons & HB_STICK) || L->grip > 0.6f) pad.buttons |= JG_BTN_STICKL;
        if (L->buttons & HB_MENU) pad.buttons |= JG_BTN_PLUS;
        if (L->trigger > 0.6f) pad.buttons |= JG_BTN_ZL;
    }

    // Shaking the flashlight: the hand reversing fast charges it, as the shake button does.
    if (R->valid && dt > 0) {
        V3 vel = v3mul(v3sub(hp[1], g_hand_prev), 1.0f / dt);
        float speed = v3len(vel);
        g_shake_wait -= dt;
        g_shake_time -= dt;
        if (speed > 0.9f && speed < 12.0f) {
            if (g_shake_time > 0 && v3dot(vel, g_vel_prev) < -0.3f * speed * v3len(g_vel_prev) && g_shake_wait <= 0 && (core.flags & JG_VR_FLASHLIGHT)) {
                pad.buttons |= JG_BTN_ZL;
                g_shake_wait = 0.22f;
                hap->amplitude[1] = 0.5f;
                hap->seconds[1] = 0.04f;
            }
            g_vel_prev = vel;
            g_shake_time = 0.25f;
        }
    }
    g_hand_prev = hp[1];
    if ((core.flags & JG_VR_HOVER) && !(g_flags_prev & JG_VR_HOVER)) { hap->amplitude[1] = 0.25f; hap->seconds[1] = 0.03f; }
    g_flags_prev = core.flags;

    // The main menu stands still in the world, to be looked around at; in a level the HUD is locked to the view.
    int world = (core.flags & JG_VR_MENU) != 0;
    if (!world) g_ui_placed = 0;
    else if (!g_ui_placed) { g_ui_yaw = qheading(head_q); g_ui_placed = 1; }
    panel_corners(2.0f, 0.05f, UI_WIDTH, UI_WIDTH * 9.0f / 16.0f, g_ui_corners);
    if (world) stand_in_world(g_ui_corners, g_ui_yaw, head_p, head_q);
    g_nquads = 0;
    float one = 1.0f;
    add_quad(GFX_QUAD_UI, g_ui_corners, one, one, one, one);
    V3 menu_corners[4];
    if (g_menu_open) {
        panel_corners(1.4f, 0.08f, 1.0f, 1.0f * PANEL_H / PANEL_W, menu_corners);
        if (world) stand_in_world(menu_corners, g_ui_yaw, head_p, head_q);
        add_quad(GFX_QUAD_PANEL, menu_corners, one, one, one, one);
    }

    // Pointing at menus: the right hand is the mouse.
    int touch = 0;
    if (pointing && R->valid && !(core.flags & JG_VR_LOADING) && (g_menu_open || !(core.flags & JG_VR_CARD))) {
        Q4 inv = qconj(head_q);
        V3 o = qrot(inv, v3sub(ap[1], head_p));
        V3 d = qrot(qmul(inv, aq[1]), v3(0, 0, 1));
        float u, v, t = 1.5f;
        const V3* target = g_menu_open ? menu_corners : g_ui_corners;
        int on = hit_panel(target, o, d, &u, &v, &t);
        V3 end = v3add(o, v3mul(d, on ? t : 1.5f));
        add_beam(o, end, 0.004f, 0.6f, 0.8f, 1.0f, 0.55f);
        if (on) {
            V3 dx = qrot(inv, v3(0.008f, 0, 0)), dy = qrot(inv, v3(0, 0.008f, 0));
            V3 dot[4] = { v3add(v3sub(end, dx), dy), v3add(v3add(end, dx), dy), v3sub(v3add(end, dx), dy), v3sub(v3sub(end, dx), dy) };
            add_quad(GFX_QUAD_SOLID, dot, 1.0f, 0.95f, 0.7f, 0.95f);
            if (g_menu_open) {
                int row = ((int)(v * PANEL_H) - 84) / ROW_STEP;
                if (v * PANEL_H >= 84 && row < ROW_COUNT && row != g_menu_row) { g_menu_row = row; draw_menu(); }
            } else {
                pad.tx = u * 854.0f;
                pad.ty = v * 480.0f;
                touch = trig && !trig_use;
                pad.touch = touch;
            }
        } else if (trig && !trig_use && !g_menu_open && !g_touch_prev) {
            pad.buttons |= JG_BTN_ZR; // a click that hits nothing: closes the game's click-anywhere messages
        }
    }
    // A release keeps the last position, so the click lands where the press was.
    static float last_tx, last_ty;
    if (touch) { last_tx = pad.tx; last_ty = pad.ty; }
    else if (g_touch_prev) { pad.tx = last_tx; pad.ty = last_ty; }
    g_touch_prev = touch;

    // Comfort: darker edges while the stick moves the view.
    float want = g_set.vignette && gameplay ? fminf(1.0f, move + turning) * 0.85f : 0.0f;
    g_vignette += (want - g_vignette) * fminf(1.0f, dt * 8.0f);

    gfx_vr_set_eyes(in->eye);
    jg_core_vr_in(&vin);
    JgExtInput ext;
    memset(&ext, 0, sizeof(ext));
    ext.cursor[0] = ext.cursor[1] = -1.0f;
    if (!g_menu_open && !gameplay && pad.tx + pad.ty > 0) { ext.cursor[0] = pad.tx; ext.cursor[1] = pad.ty; }
    jg_core_ext_input(&ext);
    // The options panel holds the game still.
    uint64_t t0 = plat_time_ns_real();
    int go = jg_core_tick(g_menu_open ? 0.0 : (double)dt, &pad);
    uint64_t t1 = plat_time_ns_real();
    gfx_vr_begin();
    jg_core_render();
    g_tick_ns += t1 - t0;
    g_render_ns += plat_time_ns_real() - t1;
    g_time_frames++;
    return go;
}

void vr_app_times(float ms[3], float* draws) {
    uint64_t gl;
    uint32_t n;
    gfx_vr_times(&gl, &n);
    float k = 1.0f / (float)(g_time_frames ? g_time_frames : 1);
    ms[0] = (float)g_tick_ns * 1e-6f * k;
    ms[1] = (float)(g_render_ns - gl) * 1e-6f * k;
    ms[2] = (float)gl * 1e-6f * k;
    *draws = (float)n * k;
    g_tick_ns = g_render_ns = 0;
    g_time_frames = 0;
}

// The message panel stands in front of the player, the world black around it.
static void show_message_panel(const VrFrame* in) {
    if (!g_have_neutral) { g_neutral = in->head_p; g_yaw = qheading(in->head_q); g_have_neutral = 1; }
    V3 c[4];
    panel_corners(1.6f, 0.05f, 1.6f, 1.6f * PANEL_H / PANEL_W, c);
    Q4 unyaw = qyaw(-g_yaw); // the own-game page is a menu too
    stand_in_world(c, 0, qrot(unyaw, v3sub(in->head_p, g_neutral)), qmul(unyaw, in->head_q));
    g_nquads = 0;
    add_quad(GFX_QUAD_PANEL, c, 1, 1, 1, 1);
    g_vignette = 0;
    gfx_vr_set_eyes(in->eye);
    gfx_vr_begin();
    gfx_vr_blank();
}

static uint8_t g_msg_img[PANEL_W * PANEL_H * 4];
static char g_msg_key[600]; // what the panel shows now

static int new_message(const char* key) {
    if (!strncmp(g_msg_key, key, sizeof(g_msg_key) - 1)) return 0;
    snprintf(g_msg_key, sizeof(g_msg_key), "%s", key);
    fill(g_msg_img, 0, 0, PANEL_W, PANEL_H, 0x181828ff);
    return 1;
}

void vr_app_message(const VrFrame* in, const char* const* lines, int n) {
    if (new_message(lines[0])) {
        for (int i = 0; i < n; i++) text(g_msg_img, 30, 30 + i * 34, i == 0 ? 4 : 2, lines[i], i == 0 ? 0xffd85aff : 0xffffffff);
        gfx_vr_panel_image(PANEL_W, PANEL_H, g_msg_img);
    }
    show_message_panel(in);
}

int vr_app_setup(const VrFrame* in, int page, const char* folder) {
    // A button counts when it goes down, not while it is still held from before.
    static int held_yes = 1, held_no = 1;
    const VrHandState* r = &in->hand[1];
    int yes = r->trigger > 0.6f || (r->buttons & HB_PRIMARY) || (in->hand[0].buttons & HB_PRIMARY);
    int no = (r->buttons & HB_SECONDARY) || (in->hand[0].buttons & HB_SECONDARY);
    int act = page == 0 ? (yes && !held_yes ? 1 : no && !held_no ? 2 : 0) : 0;
    held_yes = yes;
    held_no = no;

    char key[600];
    snprintf(key, sizeof(key), "setup %d %s", page, folder);
    if (new_message(key)) {
        uint8_t* img = g_msg_img;
        const uint32_t white = 0xffffffff, gold = 0xffd85aff, grey = 0xa8a8c0ff;
        if (page == 0) {
            text(img, 30, 34, 5, "TATTLETAIL VR", gold);
            text(img, 30, 112, 3, "YOU NEED TO OWN", white);
            text(img, 30, 142, 3, "TATTLETAIL TO PLAY.", white);
            text(img, 30, 196, 2, "THIS APP HAS NO GAME IN IT. IT PLAYS THE FILES", grey);
            text(img, 30, 222, 2, "FROM YOUR OWN COPY OF THE PC GAME.", grey);
            fill(img, 30, 264, PANEL_W - 60, 62, 0x6a4a90ff);
            text(img, 92, 274, 3, "I OWN THE GAME", white);
            text(img, 92, 306, 2, "PULL THE RIGHT TRIGGER OR PRESS A", white);
            text(img, 30, 354, 2, "PRESS B TO QUIT", grey);
        } else {
            // The shared folder, or the app's own one (long: two lines).
            int shared = !strncmp(folder, "/sdcard/Tattletail", 18);
            text(img, 30, 26, 4, "PUT YOUR GAME HERE", gold);
            text(img, 30, 84, 2, "A FOLDER WAS MADE ON THIS HEADSET:", white);
            if (shared) text(img, 30, 114, 3, "INTERNAL STORAGE/TATTLETAIL", gold);
            else {
                text(img, 30, 114, 2, "INTERNAL STORAGE/ANDROID/DATA/", gold);
                text(img, 30, 134, 2, "COM.TATPORT.TATTLETAIL/FILES", gold);
            }
            text(img, 30, 174, 2, "CONNECT THE HEADSET TO YOUR PC AND COPY THE", white);
            text(img, 30, 198, 2, "DATA FOLDER MADE FROM YOUR OWN TATTLETAIL", white);
            text(img, 30, 222, 2, "INTO IT, SO THAT IT HOLDS:", white);
            text(img, 60, 256, 2, "DATA/TAT.PAK", gold);
            text(img, 60, 280, 2, "DATA/FONTS", gold);
            text(img, 30, 326, 2, "THE GAME STARTS BY ITSELF WHEN THE FILES", grey);
            text(img, 30, 350, 2, "ARE THERE.", grey);
        }
        gfx_vr_panel_image(PANEL_W, PANEL_H, img);
    }
    show_message_panel(in);
    return act;
}
void vr_app_resolve(uint32_t out_tex, int srgb_out) { gfx_vr_resolve(out_tex, srgb_out, g_quads, g_nquads, g_vignette); }
