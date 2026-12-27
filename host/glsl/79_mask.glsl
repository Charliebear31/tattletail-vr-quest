// @id 79
// @const UI_MASK
// @unity Custom/Mask
// @state premul cull=off zwrite=0 queue=3000
// @param _Color 0
// @tex _MainTex 0
// @default _Color 1 1 1 1
// Sprite with premultiplied output (the last memory's kaleidoscope mask).
// @fragment
void main() {
    vec4 c = texture(_MainTex, v_uv) * v_color * _Color;
    if (c.a < 0.1) discard;
    o_color = vec4(c.rgb * c.a, c.a);
}
