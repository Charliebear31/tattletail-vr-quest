# Makes the "Tattletail" folder for the headset from your own PC copy of the game.
# Run "Convert my game.bat", or drag your game folder onto it.
param([string]$Game, [string]$Out = $PSScriptRoot)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$url = 'https://github.com/AssetRipper/AssetRipper/releases/download/2.0.0/AssetRipper_win_x64.zip'
$sha = '9A7EF0E7C5C3EA5B90B4E6D855E2D98D5F7EC8C3F9E26FCCBC194C6A7B01BAF7'

if (-not $Game) {
    Add-Type -AssemblyName System.Windows.Forms
    $d = New-Object System.Windows.Forms.FolderBrowserDialog
    $d.Description = 'Pick your Tattletail game folder (the one holding tattletailWindows.exe)'
    if ($d.ShowDialog() -ne 'OK') { throw 'no folder picked' }
    $Game = $d.SelectedPath
}
$data = if ($Game -like '*_Data') { $Game } else { (Get-ChildItem -LiteralPath $Game -Directory -Filter 'tattletail*_Data' | Select-Object -First 1).FullName }
if (-not $data) { throw "no Tattletail data folder in $Game" }
if (-not (Test-Path -LiteralPath "$PSScriptRoot\tatconv.exe")) { throw 'tatconv.exe is missing: unpack the whole zip first' }

# AssetRipper (GPL-3.0, github.com/AssetRipper/AssetRipper) reads the game's Unity files.
$zip = "$PSScriptRoot\AssetRipper_win_x64.zip"
if (-not (Test-Path -LiteralPath $zip)) {
    Write-Host 'Downloading AssetRipper 2.0.0 (42 MB) from its official GitHub page...'
    [Net.ServicePointManager]::SecurityProtocol = 'Tls12'
    Invoke-WebRequest -UseBasicParsing $url -OutFile $zip
}
if ((Get-FileHash -LiteralPath $zip).Hash -ne $sha) { throw "the AssetRipper download is damaged: delete $zip and run this again" }
$ar = "$PSScriptRoot\assetripper"
if (-not (Test-Path -LiteralPath "$ar\AssetRipper.GUI.Free.exe")) { Expand-Archive -LiteralPath $zip $ar -Force }

$work = Join-Path $env:TEMP "tattletail-convert-$PID"
New-Item -ItemType Directory $work | Out-Null
$listener = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback), 0
$listener.Start(); $port = $listener.LocalEndpoint.Port; $listener.Stop()
$p = Start-Process "$ar\AssetRipper.GUI.Free.exe" -ArgumentList '--headless', '--port', $port, '--log-path', "`"$work\assetripper.log`"" -PassThru -WorkingDirectory $work -WindowStyle Hidden
try {
    $base = "http://127.0.0.1:$port"
    $up = $false
    foreach ($i in 1..120) {
        try { Invoke-WebRequest -UseBasicParsing "$base/" -TimeoutSec 2 | Out-Null; $up = $true; break } catch { Start-Sleep -Milliseconds 500 }
    }
    if (-not $up) { throw 'AssetRipper did not start' }
    Write-Host 'Reading the game...'
    Invoke-WebRequest -UseBasicParsing "$base/LoadFolder" -Method Post -Body @{ path = $data } -TimeoutSec 1800 | Out-Null
    Write-Host 'Unpacking it...'
    Invoke-WebRequest -UseBasicParsing "$base/Export/UnityProject" -Method Post -Body @{ path = "$work\export" } -TimeoutSec 3600 | Out-Null
} finally {
    Stop-Process -Id $p.Id -ErrorAction SilentlyContinue
}

Write-Host 'Packing it for the headset (a few minutes)...'
$dest = Join-Path $Out 'Tattletail\data'
New-Item -ItemType Directory -Force "$dest\fonts" | Out-Null
& "$PSScriptRoot\tatconv.exe" --project "$work\export\ExportedProject" --out $dest --pak tat.pak --max-tex 2048 | Out-Null
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath "$dest\tat.pak")) { throw 'packing failed' }
Remove-Item -LiteralPath "$work\export" -Recurse -Force
Remove-Item -LiteralPath "$dest\pack_report.txt" -ErrorAction SilentlyContinue

# The brightness this PC copy is set to, so the headset starts out looking the same.
$key = Get-Item HKCU:\Software\*\Tattletail -ErrorAction SilentlyContinue | Select-Object -First 1
$name = if ($key) { $key.GetValueNames() | Where-Object { $_ -match '^BRIGHTNESS_h' } | Select-Object -First 1 }
if ($name) {
    $v = [BitConverter]::Int64BitsToDouble([long]$key.GetValue($name))
    [IO.File]::WriteAllText("$dest\brightness.txt", $v.ToString([Globalization.CultureInfo]::InvariantCulture))
}
Write-Host ''
Write-Host "Done. Plug in the headset, allow file access, and drag the folder"
Write-Host "    $(Join-Path $Out 'Tattletail')"
Write-Host "onto the headset's main storage."
