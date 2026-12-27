// Replaces main() of the translated shader 84 (postVHSPro first pass, VHS_JITTER_V_ON: the kaleidoscope
// levels). The same operations written plainly: the instruction-by-instruction translation comes out of the
// Wii U shader compiler with the picture in blocks of rows (Cemu); adding any statement to it hid the fault.
// Applied by tools\translate-vhs.ps1.
float jg_hash(float d) {
    float x = d * 0.318471;
    float f = fract(abs(x));
    return fract(sin((x >= 0.0 ? f : -f) * 3.14) * 43758.546875);
}
void main() {
    float t = u_params[6].x * u_params[6].y;   // jitterVSpeed * time_
    float lines = u_params[2].x == 0.0 ? u_params[15].y : u_params[2].x;
    float y = -floor(lines * -v_uv.y) / lines;
    vec2 k = vec2(12.9898, 78.233);
    float amount = u_params[5].w * 0.0001;     // jitterVAmount
    float base = sin(jg_hash(dot(vec2(t * 0.2, y), k))) * amount;
    float off_i = jg_hash(dot(vec2(t * 0.03, y * 0.42), k)) * 0.001 + base;
    float off_q = jg_hash(dot(vec2(t * 0.004, y * 0.002), k)) * 0.004 + amount * sin(t * 9.0);
    vec3 si = texture(u_tex0, vec2(v_uv.x + off_i, y)).rgb;
    vec3 sq = texture(u_tex0, vec2(v_uv.x + off_q, y)).rgb;
    vec3 sy = texture(u_tex0, vec2(v_uv.x, y)).rgb;
    float ci = dot(si, vec3(0.2989, 0.5959, 0.2115));
    float cq = sq.r * 0.587 - sq.g * 0.2744 - sq.b * 0.5229;
    float cy = sy.r * 0.114 - sy.g * 0.3216 + sy.b * 0.3114;
    o_color = vec4(cy + cq + ci, ci * 0.956 - cq * 0.272 - cy * 1.106, ci * 0.621 - cq * 0.6474 + cy * 1.7046, 1.0);
}
