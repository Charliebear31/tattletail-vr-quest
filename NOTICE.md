# What the MIT licence does not cover

## From the games (belongs to their owners, no licence is granted here)

- `core/src/game/`: a Rust translation of Tattletail's C# game logic, including parts that come from third-party
  Unity packages the game uses (for example Audio Toolkit, Super Text Mesh, VHS Pro and Unity Standard Assets).
  The port's own additions in it (`vr_player.rs`, `vr_hand_mesh.rs`, `compat_*.rs`) are MIT.
- `host/glsl/` and `host/shaders_game.h`: shaders translated from compiled Unity shaders of Tattletail and of other
  games the engine was first written for.
- `docs/banner.png`: uses Tattletail's title artwork.

If you own rights in any of this and want it removed, open an issue.

## Third-party code in this repository

- `host/third_party/stb_vorbis.c`, by Sean Barrett: MIT or public domain (see the end of the file).
- `host/wasm-rt/`: from WABT, Copyright WebAssembly Community Group participants, Apache License 2.0
  (`licenses/Apache-2.0.txt`).

## Downloaded when you build

Rust crates listed in `core/Cargo.toml` and `converter/Cargo.toml` (among them glam, rapier, lewton, symphonia,
miniz_oxide, gltf, regex), and the Khronos OpenXR loader (Apache 2.0), which ends up inside the APK. Each keeps its
own licence.

## Hand model

The hand shape in `core/src/game/vr_hand_model.rs` comes from a third-party low-poly hand model (`hand_Lowpoly.blend`) whose author and license are not yet recorded here. It is not this project's work and is not covered by the MIT license. If it is yours, open an issue to have it credited or removed.
