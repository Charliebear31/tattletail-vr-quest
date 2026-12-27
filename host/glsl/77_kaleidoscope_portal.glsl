// @id 77
// @const KALEIDOSCOPE_PORTAL
// @unity Herotwin/KaleidoscopePortal
// @state alpha cull=back zwrite=1 queue=2900
// @param _Distortion 0.x
// @param _DebugVisible 0.y
// @tex Refraction 0
// Shows the picture behind it (grabbed before the see-through objects), shifted by its own uv.
// @vertex
void main() {
    jg_vs_out(a_pos, a_normal);
    v_extra = gl_Position;
}
// @fragment
void main() {
    vec2 s = v_extra.xy / v_extra.w * 0.5 + 0.5;
    o_color = vec4(texture(Refraction, s + v_uv * _Distortion).rgb * (1.0 - _DebugVisible), 1.0);
}