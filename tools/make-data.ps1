# Makes dist\Tattletail, the folder that goes on the headset: the game's files converted from the user's own PC copy
# (run\data: tat.pak and the fonts, made by the Wii U port's converter\). -Push copies it to the connected headset.
#   tools\make-data.ps1 [-Push]
param([switch]$Push)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$src = "$root\run\data"
if (-not (Test-Path -LiteralPath "$src\tat.pak")) { throw "no $src\tat.pak: convert the game first" }
$out = "$root\dist\Tattletail\data"
New-Item -ItemType Directory -Force "$out\fonts" | Out-Null
Copy-Item -LiteralPath "$src\tat.pak" "$out\tat.pak" -Force
Copy-Item "$src\fonts\*.jgf" "$out\fonts" -Force
# The brightness this PC copy is set to, so the headset starts out looking the same.
$key = Get-Item HKCU:\Software\*\Tattletail -ErrorAction SilentlyContinue | Select-Object -First 1
$name = if ($key) { $key.GetValueNames() | Where-Object { $_ -match '^BRIGHTNESS_h' } | Select-Object -First 1 }
if ($name) {
    # Unity keeps a float in the registry as the bits of a double.
    $v = [BitConverter]::Int64BitsToDouble([long]$key.GetValue($name))
    [IO.File]::WriteAllText("$out\brightness.txt", $v.ToString([Globalization.CultureInfo]::InvariantCulture))
    "brightness of the PC copy: $v"
}
"made $root\dist\Tattletail"
if ($Push) {
    . "$PSScriptRoot\env.ps1"
    $adb = "$bt\android-sdk\platform-tools\adb.exe"
    & $adb shell mkdir -p /sdcard/Tattletail/data
    & $adb push "$out\fonts" /sdcard/Tattletail/data/
    & $adb push "$out\tat.pak" /sdcard/Tattletail/data/tat.pak
    if (Test-Path -LiteralPath "$out\brightness.txt") { & $adb push "$out\brightness.txt" /sdcard/Tattletail/data/brightness.txt }
    if ($LASTEXITCODE -ne 0) { throw 'copying to the headset failed' }
    "copied to the headset"
}
