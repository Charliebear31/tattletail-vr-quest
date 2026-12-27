# Draws art\tattletail-vr-logo*.png and the app icon: the game's title art (from the user's own export) with a
# hand-drawn "VR" in the same style under it.
$root = Split-Path $PSScriptRoot
Add-Type -AssemblyName System.Drawing
New-Item -ItemType Directory -Force "$root\art" | Out-Null
$title = New-Object System.Drawing.Bitmap ([IO.Path]::GetFullPath("$root\work\export\ExportedProject\Assets\Texture2D\logo.png"))
$yellow = [System.Drawing.Color]::FromArgb(255, 254, 232, 29)
$pink = [System.Drawing.Color]::FromArgb(255, 191, 10, 134)
$night = [System.Drawing.Color]::FromArgb(255, 12, 6, 22)
# Each stroke: width, then Bezier points (start, then two controls and an end per segment).
$strokes = @(
    @(30, 72,100, 30,112, 14,58, 58,36),
    @(52, 58,36, 118,12, 130,110, 142,246),
    @(36, 142,246, 196,206, 250,120, 244,44),
    @(52, 326,54, 316,120, 302,190, 290,248),
    @(34, 290,248, 284,272, 262,270, 262,254),
    @(36, 272,72, 330,22, 444,34, 424,100, 410,146, 358,160, 314,150),
    @(44, 338,154, 398,166, 366,250, 418,250, 440,250, 456,234, 464,218))

function Draw-VR($g, $x, $y, $k) {
    $st = $g.Save(); $g.TranslateTransform($x, $y); $g.ScaleTransform($k, $k)
    foreach ($pass in @(@($pink, 22), @($yellow, 0))) {
        foreach ($s in $strokes) {
            $pts = New-Object 'System.Drawing.PointF[]' (($s.Count - 1) / 2)
            for ($i = 0; $i -lt $pts.Length; $i++) { $pts[$i] = New-Object System.Drawing.PointF ([single]$s[1 + 2 * $i]), ([single]$s[2 + 2 * $i]) }
            $pen = New-Object System.Drawing.Pen -ArgumentList $pass[0], ([single]($s[0] + $pass[1]))
            $pen.StartCap = 'Round'; $pen.EndCap = 'Round'; $pen.LineJoin = 'Round'
            $g.DrawBeziers($pen, $pts); $pen.Dispose()
        }
    }
    $g.Restore($st)
}
function Start-Art($bm) { $g = [System.Drawing.Graphics]::FromImage($bm); $g.SmoothingMode = 'AntiAlias'; $g.InterpolationMode = 'HighQualityBicubic'; $g }

$bm = New-Object System.Drawing.Bitmap 1600, 900; $g = Start-Art $bm
$tw = 1440; $g.DrawImage($title, 80, 25, $tw, [int]($tw * $title.Height / $title.Width))
Draw-VR $g (800 - 240 * 1.38) 462 1.38
$g.Dispose(); $bm.Save("$root\art\tattletail-vr-logo.png")
$dk = New-Object System.Drawing.Bitmap 1600, 900; $g = Start-Art $dk
$g.Clear($night); $g.DrawImage($bm, 0, 0, 1600, 900); $g.Dispose()
$dk.Save("$root\art\tattletail-vr-logo-dark.png"); $dk.Dispose(); $bm.Dispose()

$bm = New-Object System.Drawing.Bitmap 512, 512; $g = Start-Art $bm
$grad = New-Object System.Drawing.Drawing2D.LinearGradientBrush -ArgumentList (New-Object System.Drawing.Point 0, 0), (New-Object System.Drawing.Point 0, 512), ([System.Drawing.Color]::FromArgb(255, 59, 18, 102)), $night
$g.FillRectangle($grad, 0, 0, 512, 512)
$tw = 488; $g.DrawImage($title, 12, 70, $tw, [int]($tw * $title.Height / $title.Width))
Draw-VR $g (256 - 240 * 0.9) 232 0.9
$g.Dispose(); $bm.Save("$root\art\app-icon-512.png")
New-Item -ItemType Directory -Force "$root\art\res\mipmap-xxxhdpi" | Out-Null
$bm.Save("$root\art\res\mipmap-xxxhdpi\ic_launcher.png"); $bm.Dispose(); $title.Dispose()
