# Scripted PC run (hidden window): fresh save, the game's frame shots joined into run\sheet.png, the log
# summarised. Usage: tools\pc-test.ps1 -Script "210 press down`n...`n900 quit" [-Boot "menu"] [-KeepSave]
param([Parameter(Mandatory)][string]$Script, [string]$Boot = "", [switch]$KeepSave)
$ErrorActionPreference = 'Continue'
$tat = Split-Path -Parent $PSScriptRoot
Set-Content -Encoding ascii "$tat\tests\menu.txt" $Script
New-Item -ItemType Directory -Force "$tat\run\out" | Out-Null
Get-ChildItem -LiteralPath "$tat\run\out" -Filter *.png | Remove-Item
if (-not $KeepSave -and (Test-Path -LiteralPath "$tat\run\save")) { Get-ChildItem -LiteralPath "$tat\run\save" -File | Remove-Item }
$a = @("$tat\run", '-script', "$tat\tests\menu.txt", '-out', "$tat\run\out", '-hide')
if ($Boot) { $a += @('-boot', $Boot) }
& "$tat\build-pc\tattletail.exe" @a *>&1 | ForEach-Object { "$_" } | Out-File "$tat\run\pc.log"
"exit $LASTEXITCODE"
Add-Type -AssemblyName System.Drawing
$files = @(Get-ChildItem "$tat\run\out\*.png")
if ($files.Count) {
    $rows = [math]::Ceiling($files.Count / 2)
    $b = New-Object Drawing.Bitmap 1280, (360 * $rows)
    $g = [Drawing.Graphics]::FromImage($b)
    $g.Clear([Drawing.Color]::Black)
    for ($i = 0; $i -lt $files.Count; $i++) {
        $im = [Drawing.Image]::FromFile($files[$i].FullName)
        $x = ($i % 2) * 640; $y = [math]::Floor($i / 2) * 360
        $g.DrawImage($im, $x, $y, 640, 360)
        $g.DrawRectangle([Drawing.Pens]::Red, $x, $y, 639, 359)
        $im.Dispose()
    }
    $b.Save("$tat\run\sheet.png"); $g.Dispose(); $b.Dispose()
}
Get-Content "$tat\run\pc.log" | Select-String 'error|panic|todo|LoadScene|trap|Exception|Null' |
    ForEach-Object { $_.Line.Substring(0, [Math]::Min(220, $_.Line.Length)) } | Group-Object |
    ForEach-Object { "$($_.Count)x $($_.Name)" } | Select-Object -First 30
