// @id 78
// @const KALEIDOSCOPE_SHARD
// @unity Herotwin/KaleidoscopeShard
// @state alpha cull=back zwrite=1 queue=2900
// @param _DebugVisible 0.y
// @tex Refraction 0
// A slightly shifted copy of the picture behind it, dithered away near the camera.
// @vertex
void main() {
    jg_vs_out(a_pos, a_normal);
    v_extra = gl_Position;
}
// @fragment
void main() {
    mat4 bayer = mat4(vec4(1.0, 9.0, 3.0, 11.0), vec4(13.0, 5.0, 15.0, 7.0), vec4(4.0, 12.0, 2.0, 10.0), vec4(16.0, 8.0, 14.0, 6.0));
    float d = bayer[int(mod(gl_FragCoord.x, 4.0))][int(mod(gl_FragCoord.y, 4.0))] / 17.0;
    float fade = max(v_extra.w - 0.3, 0.0) - 1.4;
    if (floor(d + fade + 0.5) < 0.0) discard;
    vec2 s = v_extra.xy / v_extra.w * 0.5 + 0.5;
    o_color = vec4(texture(Refraction, s + vec2(-0.0106, 0.0106)).rgb * (1.0 - _DebugVisible), 1.0);
}