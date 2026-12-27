// The stereo renderer (gfx_vr.c): runs the core's command list into a two-layer eye buffer, then resolves it
// (colour grade) into the output and draws the host's panels on top. The core's gfx_* calls are in jg_core.h.
#pragma once
#include <stdint.h>
#include "vmath.h"

typedef struct {
    V3 pos;       // eye position relative to the head, engine space
    Q4 rot;       // eye rotation relative to the head
    float tl, tr, tu, td; // tangents of the view edges (tl, td negative)
} GfxEye;

// What the host draws over the world, in head space (engine convention: +z forward).
typedef struct {
    int tex;              // GFX_QUAD_*
    V3 p[4];              // top-left, top-right, bottom-right, bottom-left
    float color[4];
} GfxQuad;
enum { GFX_QUAD_UI = 0, GFX_QUAD_PANEL = 1, GFX_QUAD_SOLID = 2 };

// eye_w x eye_h per eye; msaa 1 = off.
int gfx_vr_init(int game_w, int game_h, int eye_w, int eye_h, int msaa);
void gfx_vr_set_eyes(const GfxEye eyes[2]);
// The host's own panel picture (RGBA8, premultiplied), for GFX_QUAD_PANEL.
extern float gfx_vr_fovea; // edge detail fall-off (0 = none)
void gfx_vr_panel_image(int w, int h, const uint8_t* rgba);
// Start of a frame, before jg_core_render.
void gfx_vr_begin(void);
// Black eyes and empty layers: for the screens drawn while the game is not running.
void gfx_vr_blank(void);
uint64_t plat_time_ns_real(void); // the host's real clock (the simulator's game clock is a fake one)
void gfx_vr_times(uint64_t* gl_ns, uint32_t* draws); // since the last call
// Resolves the eyes into `out_tex` (a 2-layer array of eye_w x eye_h). srgb_out: the target encodes to sRGB
// itself (the output colours are linear). vignette: extra comfort vignette 0..1 (while moving).
void gfx_vr_resolve(uint32_t out_tex, int srgb_out, const GfxQuad* quads, int nquads, float vignette);
int gfx_vr_eye_width(void);
int gfx_vr_eye_height(void);
