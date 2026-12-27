// @id 81
// @const POST_BLUR
// @unity Hidden/Port/Blur
// @vs post
// @state opaque cull=off zwrite=0 queue=5000 ztest=always
// @param _Step 0
// @tex _MainTex 0
// One direction of a 9-texel gaussian (5 bilinear taps); _Step.xy = the offset of one texel along it.
void main() {
    vec3 c = texture(_MainTex, v_uv).rgb * 0.227027;
    c += (texture(_MainTex, v_uv + _Step.xy * 1.384615).rgb + texture(_MainTex, v_uv - _Step.xy * 1.384615).rgb) * 0.316216;
    c += (texture(_MainTex, v_uv + _Step.xy * 3.230769).rgb + texture(_MainTex, v_uv - _Step.xy * 3.230769).rgb) * 0.070270;
    o_color = vec4(c, 1.0);
}
