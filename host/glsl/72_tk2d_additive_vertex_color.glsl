// @id 72
// @const TK2D_ADDITIVE_VERTEX_COLOR
// @unity tk2d/AdditiveVertexColor
// @state add cull=off zwrite=0 queue=3000
// @tex _MainTex 0
// BTB: ported from the GLES program in BTB3's data (assets/bin/Data/69823f6f..., LZ4 blob decoded):
// col = _MainTex(uv) * vertex colour. Pass: Blend SrcAlpha One, ZTest LEqual, ZWrite Off, Cull Off.
void main() { o_color = texture(_MainTex, v_uv) * v_color; }
