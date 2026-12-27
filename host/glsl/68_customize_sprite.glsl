// @id 68
// @const CUSTOMIZE_SPRITE
// @unity CustomizeSpriteShader
// @state alpha cull=off zwrite=0 queue=3000
// @param _Color 0
// @param _MainTex_ST 1
// @param _MainTex2_ST 2
// @tex _MainTex 0
// @tex _MainTex2 1
// @default _Color 1 1 1 1
// @default _MainTex_ST 1 1 0 0
// @default _MainTex2_ST 1 1 0 0
// BTB: ported from the GLES program in BTB3's data (assets/bin/Data/207e8383..., LZ4 blob decoded):
// tex2D(_MainTex, uv * _MainTex_ST) * tex2D(_MainTex2, (uv * _MainTex2_ST).yx) * _Color (the .yx swap is
// the game's own), Blend SrcAlpha OneMinusSrcAlpha, ZWrite Off, Cull Off, Queue Transparent. No vertex colour.
void main() {
    vec2 uv2 = (v_uv * _MainTex2_ST.xy + _MainTex2_ST.zw).yx;
    o_color = (texture(_MainTex, v_uv * _MainTex_ST.xy + _MainTex_ST.zw) * texture(_MainTex2, uv2)) * _Color;
}
