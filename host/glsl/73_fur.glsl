// @id 73
// @const FUR
// @unity Custom/FurShaderV1
// @state opaque cull=back zwrite=1 queue=2000
// @param _Color 0
// @param _FurColor 1
// @param _MainTex_ST 2
// @param _FurLength 3.x
// @param _CutOff 3.y
// @param _Layer 3.z
// @param _FurShadow 3.w
// @param _FurBlend 4.x
// @param _Gravity 4.y
// @param _Wind 5
// @tex _MainTex 0
// @tex _FurTex 1
// @tex _FurMat 2
// The Tattletails' shell fur, from the game's compiled shader: each layer is the mesh pushed out along its
// normals (droop and wind grow with the layer squared), holes cut by the fur texture, matte lighting.
// @vertex
void main() {
    vec3 droop = (u_model[1].xyz * _Gravity + _Wind.xyz) * (_Layer * _Layer);
    jg_vs_out(a_pos + a_normal * _FurLength + droop, a_normal);
    v_uv = a_uv * _MainTex_ST.xy + _MainTex_ST.zw;
}
// @fragment
void main() {
    vec4 f = texture(_FurTex, v_uv);
    if ((f.r + f.g + f.b) * 0.333333 * f.a - _CutOff < 0.0) discard;
    vec3 albedo;
    if (_Layer < _FurBlend) albedo = texture(_MainTex, v_uv).rgb * _Color.rgb;
    else albedo = texture(_FurMat, v_uv).rgb * _FurColor.rgb * (_Layer > 0.0 ? pow(_Layer, _FurShadow) : 0.0);
    o_color = vec4(jg_final(jg_lambert(albedo, v_normal, v_world), v_world), 1.0);
}
