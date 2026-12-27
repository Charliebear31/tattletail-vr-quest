<p align="center"><img src="docs/banner.png" alt="Tattletail VR" width="720"></p>

# Tattletail VR for Meta Quest (unofficial fan port)

A standalone VR port of **Tattletail** for Quest 2, Quest 3 and Quest 3S, built with a lot of AI help.

**You need your own copy of Tattletail on PC.** Nothing here holds the game's models, textures, sounds or levels.
The APK runs the game; you convert your own copy into the files it loads.

## Play it

Download the zip from [Releases](https://github.com/Charliebear31/tattletail-vr-quest/releases/latest) and unzip it.

1. Drag your Tattletail game folder onto `Convert my game.bat`. It downloads AssetRipper the first time and makes a
   `Tattletail` folder from your copy.
2. Install `tattletail-quest.apk` on a headset in developer mode (SideQuest, or `adb install -r tattletail-quest.apk`).
3. Drag the `Tattletail` folder onto the headset's main storage over USB.
4. Start it from Unknown Sources and allow "all files access" when it asks.

It is a debug-signed test build, so expect rough edges. The APK cannot read the PC game's files without step 1.

This project is not made by, affiliated with or endorsed by the makers of Tattletail. Tattletail and its artwork
belong to their owners. If you like the game, buy it.

## What works

- Stereo 3D, ghost hands, 3D audio direction cues, in-world menus, smooth or snap turning.
- The game's screen effects per level, flashlight and sun shadows, room reflections, fur.

## What is not finished

- House levels run below the headset's 72 Hz.
- Every level loads, but only the first levels have been played through by the automated test.
- Lighting and brightness are judged by eye, not matched to the PC game.
- An error the PC game would log and ignore can stop this port.

## Building (Windows)

Only needed to convert your game files (steps 1 and 2) or to build the APK yourself.

The scripts look for a `buildtools\` folder in this folder or any folder above it, holding:

| Folder | What |
|---|---|
| `cargo\`, `rustup\` | Rust (host `x86_64-pc-windows-gnullvm`) with the `wasm32-wasip1` target |
| `llvm-mingw-20261006-ucrt-x86_64\` | llvm-mingw |
| `wabt-build\wasm2c.exe` | [WABT](https://github.com/WebAssembly/wabt) |
| `android-sdk\` | NDK 30.0.16248370, build-tools 36.1.0, platform android-34, platform-tools |
| `android-sdk\openxr\1.1.65\` | the Khronos OpenXR loader for Android (unpacked AAR) |
| `jdk\` | a JDK |

Versions are set at the top of `tools\env.ps1` and `tools\build-quest.ps1`; change them there if yours differ.

1. Export your copy of the game with [AssetRipper](https://github.com/AssetRipper/AssetRipper) to
   `work\export\ExportedProject`.
2. Build the converter and convert the game:

   ```powershell
   . .\tools\env.ps1; cargo build --release --manifest-path converter\Cargo.toml
   ```

   ```powershell
   .\converter\target\release\tatconv.exe --project work\export\ExportedProject --out run\data --pak tat.pak --max-tex 2048
   ```

3. Build the APK and install it (headset in developer mode, plugged in):

   ```powershell
   .\tools\build-quest.ps1 -Core
   ```

   ```powershell
   adb install -r dist\tattletail-quest.apk
   ```

4. Copy the converted game to the headset:

   ```powershell
   .\tools\make-data.ps1 -Push
   ```

On first launch the app says where it looks for the files if it cannot find them.

## Licence

The port's own code is under the [MIT licence](LICENSE). Parts that come from the game or from others are **not**
covered by it; read [NOTICE.md](NOTICE.md). Using the project is also subject to the [terms and legal notices](TERMS.md).
