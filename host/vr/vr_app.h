// The VR game loop shared by the Quest host (quest/main_quest.c) and the PC simulator (sim/main_sim.c):
// recentring, controls, comfort, panels. All poses given here are in the engine's space (left-handed: x right,
// y up, z forward; from OpenXR: position (x, y, -z), rotation (-x, -y, z, w)).
#pragma once
#include "gfx_vr.h"

enum { HB_PRIMARY = 1, HB_SECONDARY = 2, HB_STICK = 4, HB_MENU = 8 }; // A/X, B/Y, stick click, menu button

typedef struct {
    int valid;
    V3 grip_p; Q4 grip_q;
    V3 aim_p; Q4 aim_q;
    float trigger, grip;
    float sx, sy;         // thumbstick, y up/forward
    uint32_t buttons;     // HB_*
} VrHandState;

typedef struct {
    int head_valid;
    V3 head_p; Q4 head_q; // tracking space
    GfxEye eye[2];        // relative to the head
    VrHandState hand[2];  // left, right
    float dt;             // seconds this frame
    uint32_t dev_buttons; // extra JG_BTN_* bits (the simulator's test hooks)
} VrFrame;

typedef struct { float amplitude[2]; float seconds[2]; } VrHaptics;

// save_dir: where vr.cfg (the comfort settings) lives.
void vr_app_init(const char* save_dir);
// Ticks and draws one frame into the eye buffers (the core must be started). Returns 0 to quit.
int vr_app_frame(const VrFrame* in, VrHaptics* out);
// Resolves the frame into the output layers (gfx_vr_resolve with this frame's panels).
void vr_app_resolve(uint32_t out_tex, int srgb_out);
void vr_app_recentre(void);
// The saved picture setting: eye buffer scale and samples (and sets gfx_vr_fovea).
void vr_app_picture(const char* save_dir, float* scale, int* msaa);
// Where the time went since the last call: ms a frame for the game's logic, building the draw list, and the GL
// calls (CPU side); draws a frame.
void vr_app_times(float ms[3], float* draws);
// Instead of vr_app_frame while the game cannot run: a panel with these lines (upper case, font5x7.h).
void vr_app_message(const VrFrame* in, const char* const* lines, int n);
// Where the UI panel is this frame (head space), for scripted pointing in the simulator.
// The first-launch screens, instead of vr_app_frame: page 0 asks the player to confirm they own the game, page 1 names
// the folder (made by the app) to put the game files in. Returns 1 when page 0 is confirmed, 2 to quit.
int vr_app_setup(const VrFrame* in, int page, const char* folder);
void vr_app_panel_corners(V3 out[4]);
