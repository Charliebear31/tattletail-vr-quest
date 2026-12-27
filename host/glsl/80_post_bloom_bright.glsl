// @id 80
// @const POST_BLOOM_BRIGHT
// @unity Hidden/Port/BloomBright
// @vs post
// @state opaque cull=off zwrite=0 queue=5000 ztest=always
// @param _Curve 0
// @param _Texel 1
// @tex _MainTex 0
// Post-processing stack v1 bloom prefilter: the frame (gamma) to linear, soft-knee threshold, 4-tap downsample.
// _Curve = (threshold - knee, 2 knee, 0.25 / knee, threshold), linear; _Texel.xy = source texel size.
void main() {
    vec4 o = vec4(-1.0, -1.0, 1.0, 1.0) * _Texel.xyxy;
    vec3 c = pow(max(texture(_MainTex, v_uv + o.xy).rgb, 0.0), vec3(2.2))
           + pow(max(texture(_MainTex, v_uv + o.zy).rgb, 0.0), vec3(2.2))
           + pow(max(texture(_MainTex, v_uv + o.xw).rgb, 0.0), vec3(2.2))
           + pow(max(texture(_MainTex, v_uv + o.zw).rgb, 0.0), vec3(2.2));
    c *= 0.25;
    float br = max(c.r, max(c.g, c.b));
    float rq = clamp(br - _Curve.x, 0.0, _Curve.y);
    rq = _Curve.z * rq * rq;
    o_color = vec4(c * (max(rq, br - _Curve.w) / max(br, 0.00001)), 1.0);
}
