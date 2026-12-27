// @id 67
// @const TK2D_DEPTH_MASK
// @unity tk2d/Depth Mask
// @state alpha cull=back zwrite=1 queue=3000
// BTB: ported from the GLES program in BTB3's data (assets/bin/Data/7553caa2..., LZ4 blob decoded): the
// fragment writes the vertex colour, but the pass state is Blend One Zero with ColorMask 0, ZWrite On,
// ZTest LEqual, Cull Back, Queue Transparent, so only depth is written (EZ GUI scroll list clipping).
// PORT: the host has no colour mask; alpha blending a zero-alpha colour leaves the target unchanged, the same
// as ColorMask 0, and depth is still written.
void main() { o_color = vec4(0.0); }
