# Every level in the VR simulator: starts it as Level Select does, gives both items, turns, walks, and takes two
# pictures. Result: run\sweep.png (left eye, brightened) and one line per level.
param([string[]]$Only, [int]$Eye = 720)
$root = Split-Path $PSScriptRoot
# The 19 levels the game can reach; the _K_* names of its level list have no scene in the PC game either.
$levels = '_1_ANightToRemember', '_2_MinorMischief', '_3_MamasBoy', '_4_FunnyGames', '_5_VideoHorrorSystem', '_6_TheParty', '_7_ThereSheIs', '_8_Christmas',
    '_Memory_01_Christmas', '_Memory_02_TeaParty', '_Memory_03_EggThief', '_Memory_04_EggTragedy', '_Memory_05_MamasGift', '_Memory_06_OpeningTheKaleidoscope',
    '_Memory_07_Kaleidoscope', '_Memory_08_AlternateCommercial', '_Memory_09_FakeDay', '_Memory_10_EscapeTheKaleidoscope', '_Memory_11_ChristmasAgain'
if ($Only) { $levels = $levels | Where-Object { $_ -in $Only } }
$s = @'
100 point 0.17 0.8
110 trigger r 1
116 trigger r 0
300 hand r 0.14 -0.14 0.34 -8 3
300 hand l -0.2 -0.2 0.32 0 0
1800 shot
1810 dev give
1840 stick l 0 1
1940 stick l 0 0
1950 stick r 1 0
1955 stick r 0 0
2100 shot
2110 quit
'@
Add-Type -AssemblyName System.Drawing
$w = 400; $h = 440; $cols = 8
$rows = [Math]::Ceiling($levels.Count * 2 / $cols)
$sheet = New-Object Drawing.Bitmap ($w * $cols), ($h * $rows)
$g = [Drawing.Graphics]::FromImage($sheet)
$at = New-Object Drawing.Imaging.ImageAttributes; $at.SetGamma(0.6)
$font = New-Object Drawing.Font 'Consolas', 12
$i = 0
foreach ($l in $levels) {
    $null = & "$PSScriptRoot\sim-run.ps1" -Script $s -Boot "testwarp;level $l" -Name sweep -Eye $Eye -Timeout 240
    $log = Get-Content "$root\run\sim-sweep\log.txt"
    $err = @($log | Where-Object { $_ -match '\[ERROR\]|panick|died|warn.*GL' })
    $ms = ($log | Where-Object { $_ -match 'sim frame 2\d+: ([\d.]+) ms' } | ForEach-Object { $_ -replace '.*: ([\d.]+) ms.*', '$1' }) -join '/'
    $pics = @(Get-ChildItem "$root\run\sim-sweep\shot_*.png" | Sort-Object Name)
    "{0,-32} pictures {1}  ms {2}  errors {3} {4}" -f $l, $pics.Count, $ms, $err.Count, (($err | Select-Object -First 2) -join " | ")
    foreach ($p in $pics) {
        $b = [Drawing.Bitmap]::FromFile($p.FullName)
        $dst = New-Object Drawing.Rectangle (($i % $cols) * $w), ([Math]::Floor($i / $cols) * $h), $w, $h
        $g.DrawImage($b, $dst, 0, 0, [int]($b.Width / 2), $b.Height, 'Pixel', $at)
        $g.DrawString($l, $font, [Drawing.Brushes]::Yellow, $dst.X + 4, $dst.Y + 4)
        $b.Dispose(); $i++
    }
}
$sheet.Save("$root\run\sweep.png")
$g.Dispose(); $sheet.Dispose()
