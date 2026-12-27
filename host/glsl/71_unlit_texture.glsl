// @id 71
// @const UNLIT_TEXTURE
// @unity Unlit/Texture
// @unity Mobile/Unlit (Supports Lightmap)
// @state opaque cull=back zwrite=1 queue=2000
// @param _MainTex_ST 0
// @tex _MainTex 0
// @default _MainTex_ST 1 1 0 0
// BTB: ported from the GLES programs in BTB3's built-in copy (assets/bin/Data/0000000000000000f000000000000000,
// LZ4 blobs decoded). Unlit/Texture: rgb = _MainTex(uv * ST), a = 1. Mobile/Unlit (Supports Lightmap) without
// LIGHTMAP_ON is the same program (BTB3 bakes no lightmaps; its one user is the sniper scope's render texture).
void main() {
    o_color = vec4(texture(_MainTex, v_uv * _MainTex_ST.xy + _MainTex_ST.zw).xyz, 1.0);
}
