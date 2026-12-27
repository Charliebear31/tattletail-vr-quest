// @id 70
// @const TK2D_BLEND_VERTEX_ALPHA_COLOR
// @unity tk2d/BlendVertexAlphaColor
// @state alpha cull=off zwrite=0 queue=2000
// @param _Color 0
// @tex _MainTex 0
// @default _Color 1 1 1 1
// BTB: ported from the GLES program in BTB3's data (assets/bin/Data/fee7aa52..., LZ4 blob decoded): the scratch
// card pads (ScratchPad.mat). col = _MainTex(uv) * vertex colour * _Color (ScratcherScript.FadePad fades
// _Color.a). Pass: Blend SrcAlpha OneMinusSrcAlpha, ZTest LEqual, ZWrite Off, Cull Off; RenderType Opaque, no
// Queue tag (2000).
void main() { o_color = texture(_MainTex, v_uv) * v_color * _Color; }
