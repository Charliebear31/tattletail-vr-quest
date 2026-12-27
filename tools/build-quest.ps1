# Builds the Quest APK: gen\*.c (the game, from tools\build-core.ps1) + the hosts, arm64 -> dist\tattletail-quest.apk.
# The APK holds no game files; see tools\make-data.ps1 for the folder to copy to the headset.
#   tools\build-quest.ps1 [-Core]    -Core: rebuild the Rust core and gen\ first
param([switch]$Core)
$ErrorActionPreference = 'Stop'
if ($Core) { & "$PSScriptRoot\build-core.ps1" }
. "$PSScriptRoot\env.ps1"
$ErrorActionPreference = 'Stop'
$root = $BTB
$sdk = "$bt\android-sdk"
$ndk = "$sdk\ndk\30.0.16248370"
$tools = "$sdk\build-tools\36.1.0"
$oxr = "$sdk\openxr\1.1.65"
$jdk = "$bt\jdk"
$dir = "$root\build-quest"
$lib = "$dir\apk\lib\arm64-v8a"
New-Item -ItemType Directory -Force "$dir\obj", $lib, "$root\dist" | Out-Null
$cc = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe"
$glue = "$ndk\sources\android\native_app_glue"

$base = @('--target=aarch64-linux-android29', '-c', '-fPIC', '-O2', '-mcpu=cortex-a77', '-ffunction-sections', '-fdata-sections', '-fno-math-errno',
    "-I$root\host", "-I$root\host\wasm-rt", "-I$root\gen", "-I$glue", "-I$oxr\prefab\modules\headers\include",
    '-DWASM_RT_USE_MMAP=0', '-DWASM_RT_MEMCHECK_BOUNDS_CHECK=1', '-DRW_UNCHECKED_MEMORY=1', '-DWASM_RT_MAX_CALL_STACK_DEPTH=20000', '-DNDEBUG')
$src = @(Get-ChildItem "$root\gen\tat_*.c" | ForEach-Object FullName) + @(
    "$root\host\wasm-rt\wasm-rt-impl.c", "$root\host\wasm-rt\wasm-rt-mem-impl.c", "$root\host\wasm-rt\wasm-rt-exceptions-impl.c",
    "$root\host\jg_core.c", "$root\host\vr\gfx_vr.c", "$root\host\vr\vr_app.c", "$root\host\quest\main_quest.c", "$glue\android_native_app_glue.c")

# Compile what changed (any header newer than an object rebuilds it), several at a time.
$hdr = (Get-ChildItem "$root\host", "$root\gen" -Recurse -Filter *.h | Sort-Object LastWriteTime | Select-Object -Last 1).LastWriteTime
$queue = New-Object Collections.Queue
$objs = @()
foreach ($s in $src) {
    $o = "$dir\obj\" + [IO.Path]::GetFileNameWithoutExtension($s) + '.o'
    $objs += $o
    if ((Test-Path $o) -and (Get-Item $o).LastWriteTime -gt (Get-Item $s).LastWriteTime -and (Get-Item $o).LastWriteTime -gt $hdr) { continue }
    $queue.Enqueue(@($s, $o))
}
$run = @(); $bad = $false
while ($queue.Count -or $run.Count) {
    while ($queue.Count -and $run.Count -lt [Environment]::ProcessorCount) {
        $s, $o = $queue.Dequeue()
        $w = if ($s -like '*\host\*') { '-Wall', '-Wno-unused-function' } else { , '-w' }
        $log = "$o.log"
        $p = Start-Process $cc -ArgumentList ($base + $w + @("`"$s`"", '-o', "`"$o`"")) -PassThru -NoNewWindow -RedirectStandardError $log
        $null = $p.Handle # keeps ExitCode readable
        $run += [pscustomobject]@{ P = $p; Log = $log; S = $s; O = $o }
    }
    Start-Sleep -Milliseconds 150
    foreach ($r in @($run | Where-Object { $_.P.HasExited })) {
        $t = Get-Content $r.Log -Raw
        if ($t) { $t }
        if ($r.P.ExitCode -ne 0) { $bad = $true; "FAILED $($r.S)" }
        $run = @($run | Where-Object { $_ -ne $r })
    }
}
if ($bad) { throw 'compile failed' }
"compiled"
$so = "$lib\libtattletail.so"
[IO.File]::WriteAllLines("$dir\link.rsp", @($objs | ForEach-Object { '"' + ($_ -replace '\\', '/') + '"' }))
Copy-Item "$oxr\jni\arm64-v8a\libopenxr_loader.so" $lib -Force
& $cc --target=aarch64-linux-android29 -shared -o $so "@$dir\link.rsp" -u ANativeActivity_onCreate "-L$lib" -lopenxr_loader -landroid -llog -lEGL -lGLESv3 -laaudio -lm -ldl `
    '-Wl,--gc-sections' '-Wl,--no-undefined' '-Wl,-z,max-page-size=16384' -s
if ($LASTEXITCODE -ne 0) { throw 'link failed' }

$man = "$dir\AndroidManifest.xml"
[IO.File]::WriteAllText($man, @'
<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="com.tatport.tattletail" android:versionCode="1" android:versionName="0.1">
  <uses-sdk android:minSdkVersion="29" android:targetSdkVersion="32" />
  <uses-feature android:glEsVersion="0x00030002" android:required="true" />
  <uses-feature android:name="android.hardware.vr.headtracking" android:required="true" android:version="1" />
  <uses-permission android:name="android.permission.MANAGE_EXTERNAL_STORAGE" />
  <uses-permission android:name="android.permission.VIBRATE" />
  <uses-permission android:name="org.khronos.openxr.permission.OPENXR" />
  <uses-permission android:name="org.khronos.openxr.permission.OPENXR_SYSTEM" />
  <queries>
    <provider android:authorities="org.khronos.openxr.runtime_broker;org.khronos.openxr.system_runtime_broker" />
    <intent><action android:name="org.khronos.openxr.OpenXRRuntimeService" /></intent>
    <intent><action android:name="org.khronos.openxr.OpenXRApiLayerService" /></intent>
  </queries>
  <application android:label="Tattletail VR" android:icon="@mipmap/ic_launcher" android:hasCode="false" android:extractNativeLibs="true" android:allowBackup="true">
    <meta-data android:name="com.oculus.supportedDevices" android:value="quest2|questpro|quest3|quest3s" />
    <meta-data android:name="com.oculus.ossplash" android:value="true" />
    <meta-data android:name="com.oculus.ossplash.background" android:value="black" />
    <profileable android:shell="true" />
    <activity android:name="android.app.NativeActivity" android:exported="true" android:launchMode="singleTask"
        android:screenOrientation="landscape" android:configChanges="orientation|screenSize|keyboard|keyboardHidden|navigation|uiMode|density">
      <meta-data android:name="android.app.lib_name" android:value="tattletail" />
      <intent-filter>
        <action android:name="android.intent.action.MAIN" />
        <category android:name="android.intent.category.LAUNCHER" />
        <category android:name="com.oculus.intent.category.VR" />
        <category android:name="org.khronos.openxr.intent.category.IMMERSIVE_HMD" />
      </intent-filter>
    </activity>
  </application>
</manifest>
'@)
$unsigned = "$dir\unsigned.apk"; $aligned = "$dir\aligned.apk"; $apk = "$root\dist\tattletail-quest.apk"
foreach ($p in $unsigned, $aligned) { if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p } }
# The logo and app icon are drawn from your own export of the game.
if (-not (Test-Path "$root\art\res")) { & "$PSScriptRoot\make-logo.ps1" }

# The headset's own loading screen: the port's logo (tools\make-logo.ps1, made with the title art from the user's
# own copy; an APK built with it is for that user only) on black. Without it the headset shows its plain "..." screen.
$splash = "$dir\apk\assets\vr_splash.png"
if (Test-Path -LiteralPath $splash) { Remove-Item -LiteralPath $splash }
$logo = "$root\art\tattletail-vr-logo.png"
if (Test-Path -LiteralPath $logo) {
    Add-Type -AssemblyName System.Drawing
    New-Item -ItemType Directory -Force "$dir\apk\assets" | Out-Null
    $in = New-Object Drawing.Bitmap $logo
    # The headset sizes the picture by its shape, so the empty border is cut off to show the logo largest.
    $x0 = $in.Width; $y0 = $in.Height; $x1 = 0; $y1 = 0
    for ($y = 0; $y -lt $in.Height; $y += 4) { for ($x = 0; $x -lt $in.Width; $x += 4) { if ($in.GetPixel($x, $y).A -gt 8) {
        if ($x -lt $x0) { $x0 = $x }; if ($x -gt $x1) { $x1 = $x }; if ($y -lt $y0) { $y0 = $y }; if ($y -gt $y1) { $y1 = $y } } } }
    $x0 = [Math]::Max(0, $x0 - 8); $y0 = [Math]::Max(0, $y0 - 8); $x1 = [Math]::Min($in.Width, $x1 + 8); $y1 = [Math]::Min($in.Height, $y1 + 8)
    $out = New-Object Drawing.Bitmap ($x1 - $x0), ($y1 - $y0)
    $g = [Drawing.Graphics]::FromImage($out)
    $g.Clear([Drawing.Color]::Black)
    $g.DrawImage($in, (New-Object Drawing.Rectangle 0, 0, $out.Width, $out.Height), (New-Object Drawing.Rectangle $x0, $y0, $out.Width, $out.Height), [Drawing.GraphicsUnit]::Pixel)
    $out.Save($splash)
    $g.Dispose(); $out.Dispose(); $in.Dispose()
}
# The app icon (art\res; it uses the game's title art from the user's own copy, like the splash below).
& "$tools\aapt2.exe" compile --dir "$root\art\res" -o "$dir\res.zip"
if ($LASTEXITCODE -ne 0) { throw 'aapt2 compile failed' }
& "$tools\aapt2.exe" link -o $unsigned --manifest $man -I "$sdk\platforms\android-34\android.jar" "$dir\res.zip"
if ($LASTEXITCODE -ne 0) { throw 'aapt2 link failed' }
Push-Location "$dir\apk"
& "$jdk\bin\jar.exe" uf $unsigned lib/arm64-v8a/libtattletail.so lib/arm64-v8a/libopenxr_loader.so
$ok = $LASTEXITCODE -eq 0
if ($ok -and (Test-Path assets\vr_splash.png)) { & "$jdk\bin\jar.exe" uf $unsigned assets/vr_splash.png; $ok = $LASTEXITCODE -eq 0 }
Pop-Location
if (-not $ok) { throw 'adding the libraries failed' }
& "$tools\zipalign.exe" -f -p 4 $unsigned $aligned
if ($LASTEXITCODE -ne 0) { throw 'zipalign failed' }
$ks = "$root\debug.keystore" # made once; keep it, or updates will not install over the old app
if (-not (Test-Path $ks)) {
    $ErrorActionPreference = 'Continue'
    & "$jdk\bin\keytool.exe" -genkeypair -keystore $ks -storepass android -keypass android -alias tat -keyalg RSA -keysize 2048 -validity 10000 -dname 'CN=tattletail port debug' 2>&1 | Out-Null
    $ErrorActionPreference = 'Stop'
}
$env:JAVA_HOME = $jdk
& "$tools\apksigner.bat" sign --ks $ks --ks-pass pass:android --key-pass pass:android --out $apk $aligned
if ($LASTEXITCODE -ne 0) { throw 'apksigner failed' }
& "$tools\apksigner.bat" verify $apk
if ($LASTEXITCODE -ne 0) { throw 'signature check failed' }
"built $apk ($([Math]::Round((Get-Item $apk).Length / 1MB, 1)) MB)"
