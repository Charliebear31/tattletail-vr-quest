// @id 76
// @const KALEIDOSCOPE_DUST
// @unity Herotwin/KaleidoscopeDust
// @state alpha cull=off zwrite=0 queue=3000
// @param _TintColor 0
// @param _MainTex_ST 1
// @tex _MainTex 0
// @default _TintColor 0.5 0.5 0.5 1
// @default _MainTex_ST 1 1 0 0
// Lit from both sides, twice the light. PORT: no soft-particle fade (no camera depth texture).
// @fragment
void main() {
    vec4 a = texture(_MainTex, v_uv * _MainTex_ST.xy + _MainTex_ST.zw) * v_color * _TintColor;
    vec3 c = jg_lambert(a.rgb * 2.0, v_normal, v_world) + jg_lambert(a.rgb * 2.0, -v_normal, v_world);
    o_color = vec4(jg_final(c, v_world), a.a);
}