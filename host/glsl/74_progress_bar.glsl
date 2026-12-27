// @id 74
// @const UI_PROGRESS
// @unity Herotwin/UIProgressBar
// @state alpha cull=off zwrite=0 queue=3000
// @param _TopColor 0
// @param _BottomColor 1
// @param _Cutoff 2.x
// @param _Opacity 2.y
// @default _TopColor 0.309 0.914 1 1
// @default _BottomColor 0 0.338 1 1
// @default _Cutoff 1 0 0 0
// @default _Opacity 1 0 0 0
// The hold-to-interact bar: cut off at _Cutoff along u, gradient from top to bottom colour.
// @fragment
void main() {
    if (_Cutoff - v_uv.x < 0.0) discard;
    o_color = vec4(mix(_TopColor.rgb, _BottomColor.rgb, v_uv.x), _Opacity);
}