# Rust core -> wasm2c C -> PC VR simulator tatquest\build-sim\tatsim.exe.
$ErrorActionPreference = 'Stop'
& "$PSScriptRoot\build-core.ps1"
. "$PSScriptRoot\env.ps1"
$build = "$BTB\build-sim"
$sdl = ("$bt\sdl2-mingw\SDL2-2.32.10\x86_64-w64-mingw32" | Resolve-Path).Path -replace '\\', '/'
$ErrorActionPreference = 'Continue'
cmake -S "$BTB\host\sim" -B $build -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=clang "-DSDL2_DIR=$sdl" | Out-Null
cmake --build $build 2>&1 | ForEach-Object { "$_" } | Where-Object { $_ -match 'error|warning: implicit|FAILED|Linking|note:' }
if ($LASTEXITCODE -ne 0) { throw "C build failed" }
Copy-Item "$sdl\bin\SDL2.dll" $build -Force
"built $build\tatsim.exe"
