// @id 82
// @const POST_UBER
// @unity Hidden/Post FX/Uber Shader
// @vs post
// @state opaque cull=off zwrite=0 queue=5000 ztest=always
// @param _Exposure 0.x
// @param _Tonemap 0.y
// @param _Chroma 0.z
// @param _BloomIntensity 0.w
// @param _Vignette 1
// @param _VignetteColor 2
// @param _GrainLum 3.x
// @param _GrainIntensity 3.y
// @param _GrainTime 3.z
// @param _DirtIntensity 3.w
// @param _Aspect 4.x
// @tex _MainTex 0
// @tex _BloomTex 1
// @tex _DirtTex 2
// The post-processing stack v1 "uber" pass for a linear colour space project, on the gamma frame this port
// renders: chromatic aberration, bloom + lens dirt, vignette, post exposure, neutral tonemap, grain.
vec3 jg_curve(vec3 x) {
    // Neutral curve with the profile's black/white points (in 0.02 / 10, out 0 / 10).
    const float a = 0.2, b = 0.29, c = 0.24, d = 0.272, e = 0.02, f = 0.3;
    return ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f;
}
vec3 jg_lin(vec3 c) { return pow(max(c, vec3(0.0)), vec3(2.2)); }
float jg_hash(vec2 p) {
    vec3 q = fract(vec3(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}
void main() {
    vec2 coords = 2.0 * v_uv - 1.0;
    vec2 diff = -coords * dot(coords, coords) * _Chroma;
    vec3 c = jg_lin(vec3(texture(_MainTex, v_uv).r,
                         texture(_MainTex, v_uv + diff * 0.5).g,
                         texture(_MainTex, v_uv + diff).b));
    vec3 bloom = texture(_BloomTex, v_uv).rgb * _BloomIntensity;
    c += bloom;
    c += jg_lin(texture(_DirtTex, v_uv).rgb) * _DirtIntensity * bloom;
    vec2 d = abs(v_uv - 0.5) * _Vignette.x;
    d.x *= mix(1.0, _Aspect, _Vignette.w);
    d = pow(clamp(d, 0.0, 1.0), vec2(max(_Vignette.z, 0.001)));
    float vf = pow(clamp(1.0 - dot(d, d), 0.0, 1.0), _Vignette.y);
    c *= mix(_VignetteColor.rgb, vec3(1.0), vf);
    c *= _Exposure;
    if (_Tonemap > 0.5) {
        vec3 ws = vec3(1.0) / jg_curve(vec3(5.3));
        c = jg_curve(c * ws) * ws;
    }
    c = clamp(c, 0.0, 1.0);
    if (_GrainIntensity > 0.0) {
        vec2 px = floor(v_uv * vec2(1280.0, 720.0));
        float t = fract(_GrainTime);
        vec3 g = vec3(jg_hash(px + t * 431.0), jg_hash(px + t * 977.0 + 19.0), jg_hash(px + t * 1553.0 + 47.0)) - 0.5;
        float lum = mix(1.0, 1.0 - sqrt(clamp(dot(c, vec3(0.2126, 0.7152, 0.0722)), 0.0, 1.0)), _GrainLum);
        c += c * g * (0.15 * _GrainIntensity) * lum;
    }
    o_color = vec4(pow(max(c, vec3(0.0)), vec3(0.4545455)), 1.0);
}
