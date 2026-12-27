// Small vector / matrix helpers (column-major 4x4, quaternions xyzw).
#pragma once
#include <math.h>
#include <string.h>

typedef struct { float x, y, z; } V3;
typedef struct { float x, y, z, w; } Q4;
typedef struct { float m[16]; } M4;

static inline V3 v3(float x, float y, float z) { V3 v = { x, y, z }; return v; }
static inline V3 v3add(V3 a, V3 b) { return v3(a.x + b.x, a.y + b.y, a.z + b.z); }
static inline V3 v3sub(V3 a, V3 b) { return v3(a.x - b.x, a.y - b.y, a.z - b.z); }
static inline V3 v3mul(V3 a, float k) { return v3(a.x * k, a.y * k, a.z * k); }
static inline float v3dot(V3 a, V3 b) { return a.x * b.x + a.y * b.y + a.z * b.z; }
static inline float v3len(V3 a) { return sqrtf(v3dot(a, a)); }
static inline V3 v3norm(V3 a) { float l = v3len(a); return l > 1e-6f ? v3mul(a, 1.0f / l) : v3(0, 0, 0); }
static inline V3 v3cross(V3 a, V3 b) { return v3(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x); }

static inline Q4 q4(float x, float y, float z, float w) { Q4 q = { x, y, z, w }; return q; }
static inline Q4 qid(void) { return q4(0, 0, 0, 1); }
static inline Q4 qconj(Q4 q) { return q4(-q.x, -q.y, -q.z, q.w); }
static inline Q4 qmul(Q4 a, Q4 b) {
    return q4(a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
              a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
              a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
              a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z);
}
static inline V3 qrot(Q4 q, V3 v) {
    V3 u = v3(q.x, q.y, q.z);
    V3 t = v3mul(v3cross(u, v), 2.0f);
    return v3add(v, v3add(v3mul(t, q.w), v3cross(u, t)));
}
// Rotation about +y by `a` radians (in the engine's left-handed space: positive turns right).
static inline Q4 qyaw(float a) { return q4(0, sinf(a * 0.5f), 0, cosf(a * 0.5f)); }
// The heading of q in the engine's space (0 = +z, positive to the right).
static inline float qheading(Q4 q) { V3 f = qrot(q, v3(0, 0, 1)); return atan2f(f.x, f.z); }

static inline M4 m4id(void) { M4 r; memset(&r, 0, sizeof(r)); r.m[0] = r.m[5] = r.m[10] = r.m[15] = 1; return r; }
static inline M4 m4mul(M4 a, M4 b) {
    M4 r;
    for (int c = 0; c < 4; c++)
        for (int row = 0; row < 4; row++)
            r.m[c * 4 + row] = a.m[row] * b.m[c * 4] + a.m[4 + row] * b.m[c * 4 + 1] + a.m[8 + row] * b.m[c * 4 + 2] + a.m[12 + row] * b.m[c * 4 + 3];
    return r;
}
// Rotation q then translation p.
static inline M4 m4pose(V3 p, Q4 q) {
    M4 r = m4id();
    V3 x = qrot(q, v3(1, 0, 0)), y = qrot(q, v3(0, 1, 0)), z = qrot(q, v3(0, 0, 1));
    r.m[0] = x.x; r.m[1] = x.y; r.m[2] = x.z;
    r.m[4] = y.x; r.m[5] = y.y; r.m[6] = y.z;
    r.m[8] = z.x; r.m[9] = z.y; r.m[10] = z.z;
    r.m[12] = p.x; r.m[13] = p.y; r.m[14] = p.z;
    return r;
}
// The view transform of an eye at pose (p, q): world -> eye.
static inline M4 m4view(V3 p, Q4 q) { Q4 c = qconj(q); return m4pose(qrot(c, v3mul(p, -1.0f)), c); }
// Asymmetric projection for a left-handed view space looking down +z, GL depth [-1, 1].
// tl, td are the tangents of the left and down edges (negative), tr, tu of the right and up edges.
static inline M4 m4proj(float tl, float tr, float tu, float td, float n, float f) {
    M4 r; memset(&r, 0, sizeof(r));
    r.m[0] = 2.0f / (tr - tl);
    r.m[5] = 2.0f / (tu - td);
    r.m[8] = -(tr + tl) / (tr - tl);
    r.m[9] = -(tu + td) / (tu - td);
    r.m[10] = (f + n) / (f - n);
    r.m[11] = 1.0f;
    r.m[14] = -2.0f * f * n / (f - n);
    return r;
}
