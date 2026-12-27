// @id 75
// @const STAINED_GLASS
// @unity FX/Glass/Stained BumpDistort
// @state mul cull=back zwrite=0 queue=3000
// @param _MainTex_ST 0
// @tex _MainTex 0
// @default _MainTex_ST 1 1 0 0
// Unity's stained glass tints what is behind it by _MainTex. PORT: the normal-map ripple (screen grab) is left
// out, since the story levels draw straight to the screen.
// @fragment
void main() { o_color = texture(_MainTex, v_uv * _MainTex_ST.xy + _MainTex_ST.zw); }