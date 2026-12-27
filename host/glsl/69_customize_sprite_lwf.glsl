// @id 69
// @const CUSTOMIZE_SPRITE_LWF
// @unity CustomizeSpriteShaderLWF
// @state alpha cull=off zwrite=0 queue=3000
// @param _MainTex2_ST 0
// @param _MainTex3_ST 1
// @param _UseGradient 2.x
// @tex _MainTex 0
// @tex _MainTex2 1
// @tex _MainTex3 2
// @default _MainTex2_ST 1 1 0 0
// @default _MainTex3_ST 1 1 0 0
// BTB: ported from the GLES program in BTB3's data (assets/bin/Data/0fd1ab6c..., LZ4 blob decoded):
// _MainTex = the LWF atlas, _MainTex2 = the weapon's paint mask (LWF_gradient), _MainTex3 = the skin. Both the
// atlas and the mask use the _MainTex2_ST uv; the skin uses (uv * _MainTex3_ST).yx (the game's own swap).
// Where _UseGradient is off or the mask alpha < 0.25 the atlas shows as is; elsewhere rgb = mask * skin with
// the atlas alpha. Pass: Blend SrcAlpha OneMinusSrcAlpha, ZTest LEqual, ZWrite Off, Cull Off. No vertex colour.
void main() {
    vec2 uv = v_uv * _MainTex2_ST.xy + _MainTex2_ST.zw;
    vec2 uv3 = (v_uv * _MainTex3_ST.xy + _MainTex3_ST.zw).yx;
    vec4 col;
    if (_UseGradient < 0.5) {
        col = texture(_MainTex, uv);
    } else {
        vec4 g = texture(_MainTex2, uv);
        if (g.w < 0.25) {
            col = texture(_MainTex, uv);
        } else {
            col.xyz = (g * texture(_MainTex3, uv3)).xyz;
            col.w = texture(_MainTex, uv).w;
        }
    }
    o_color = col;
}
