// Shared with core/src/engine/vr.rs (same layouts). Poses are in the engine's space (left-handed: x right, y up,
// z forward), relative to the player's neutral eye point facing the recentred forward direction.
#pragma once
#include <stdint.h>

#define JG_VR_ENABLED 1u
#define JG_VR_RECENTERED 2u
#define JG_VR_GAMEPLAY 1u
#define JG_VR_HOVER 2u
#define JG_VR_FLASHLIGHT 4u
#define JG_VR_TATTLETAIL 8u
#define JG_VR_OPTIONS 16u  // requests, cleared by reading them
#define JG_VR_RECENTRE 32u
#define JG_VR_LOADING 64u
#define JG_VR_MENU 128u
#define JG_VR_CARD 256u

typedef struct {
    uint32_t valid;
    float grip_pos[3], grip_rot[4];
    float aim_pos[3], aim_rot[4];
    float trigger, grip;
} JgVrHand;

typedef struct {
    uint32_t flags;
    float head_pos[3], head_rot[4];
    JgVrHand hand[2]; // left, right
    float turn_deg;
    float cull_x, cull_y;
} JgVrInput;

typedef struct {
    uint32_t flags;
    uint32_t camera;
} JgVrOut;

// jg_core.c
void jg_core_vr_in(const JgVrInput* in);
void jg_core_vr_out(JgVrOut* out);
