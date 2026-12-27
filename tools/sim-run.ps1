# Runs the VR simulator with a script (text, see host/sim/main_sim.c) and lists its shots.
#   tools\sim-run.ps1 -Script "100 shot`n120 quit" [-Boot "testwarp"] [-Name run1]
param([string]$Script, [string]$Boot = '', [string]$Name = 'sim', [int]$Timeout = 300, [int]$Eye = 720, [int]$Msaa = 1)
$root = Split-Path $PSScriptRoot
$out = "$root\run\sim-$Name"
if (-not (Test-Path $out)) { New-Item -ItemType Directory $out | Out-Null }
Get-ChildItem "$out\shot_*.png" -ErrorAction SilentlyContinue | ForEach-Object { Remove-Item -LiteralPath $_.FullName }
[IO.File]::WriteAllText("$out\script.txt", $Script)
$a = @("$root\run", '-script', "$out\script.txt", '-out', $out, '-eye', $Eye, '-msaa', $Msaa)
if ($Boot) { $a += @('-boot', "`"$Boot`"") }
$p = Start-Process "$root\build-sim\tatsim.exe" -ArgumentList $a -PassThru -NoNewWindow -RedirectStandardError "$out\log.txt" -RedirectStandardOutput "$out\stdout.txt"
if (-not $p.WaitForExit($Timeout * 1000)) { $p.Kill(); "TIMEOUT after $Timeout s" }
"exit $($p.ExitCode)"
Get-Content "$out\log.txt" | Where-Object { $_ -match 'ERROR|fail|shot|ms per frame|renderer|LoadScene|panick' } | Select-Object -Last 45
