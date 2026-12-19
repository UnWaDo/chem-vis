# Builds build/android/molviz.apk without Gradle: the one Java class is compiled with javac and d8.
# Needs ANDROID_HOME, ANDROID_NDK_HOME, a JDK and rustup target add aarch64-linux-android.
param(
    [switch]$Debug,
    [switch]$Release,
    [string]$BuildTools,
    [string]$PlatformJar,
    [string]$Modules,
    [switch]$Install
)
$ErrorActionPreference = 'Stop'
if ($Debug -and $Release) { throw 'Choose either -Debug or -Release.' }

$root = Split-Path $PSScriptRoot
$out = Join-Path $root 'build\android'
if ($Release) { $out = Join-Path $root 'build\android-release' }
$abi = 'arm64-v8a'
if (-not $BuildTools) { $BuildTools = Join-Path $env:ANDROID_HOME 'build-tools\35.0.0' }
if (-not $PlatformJar) { $PlatformJar = Join-Path $env:ANDROID_HOME 'platforms\android-35\android.jar' }
$platform = (Resolve-Path -LiteralPath $PlatformJar).Path
$buildTools = (Resolve-Path -LiteralPath $BuildTools).Path
New-Item -ItemType Directory -Force $out | Out-Null

function Invoke-Tool {
    & $args[0] @($args | Select-Object -Skip 1)
    if ($LASTEXITCODE -ne 0) { throw "$($args[0]) failed with exit code $LASTEXITCODE" }
}
function Find-JdkTool($name) {
    if ($env:JAVA_HOME -and (Test-Path (Join-Path $env:JAVA_HOME "bin\$name.exe"))) {
        return Join-Path $env:JAVA_HOME "bin\$name.exe"
    }
    return $name
}

$target = 'aarch64-linux-android'
$cargoArgs = @('build', '--target', $target, '--locked', '-p', 'molviz-android')
if ($PSBoundParameters.ContainsKey('Modules')) {
    $cargoArgs += '--no-default-features'
    if ($Modules) { $cargoArgs += @('--features', $Modules) }
}
if (-not $Debug) { $cargoArgs += '--release' }
$profileName = if ($Debug) { 'debug' } else { 'release' }
$ndkBin = Join-Path $env:ANDROID_NDK_HOME 'toolchains\llvm\prebuilt\windows-x86_64\bin'
$cc = Join-Path $ndkBin 'aarch64-linux-android26-clang.cmd'
if (-not (Test-Path -LiteralPath $cc)) { throw 'Install the Android NDK and set ANDROID_NDK_HOME.' }
$originalPath = $env:PATH
$originalCc = $env:CC_aarch64_linux_android
$originalAr = $env:AR_aarch64_linux_android
$originalLinker = $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER
Push-Location $root
try {
    $env:PATH = "$ndkBin;" + $env:PATH
    $env:CC_aarch64_linux_android = $cc
    $env:AR_aarch64_linux_android = Join-Path $ndkBin 'llvm-ar.exe'
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $cc
    Invoke-Tool cargo @cargoArgs
    $targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
    $lib = Join-Path $out "lib\$abi"
    New-Item -ItemType Directory -Force $lib | Out-Null
    Copy-Item -LiteralPath (Join-Path $targetRoot "$target\$profileName\libmolviz_android.so") -Destination $lib
} finally {
    Pop-Location
    $env:PATH = $originalPath
    $env:CC_aarch64_linux_android = $originalCc
    $env:AR_aarch64_linux_android = $originalAr
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $originalLinker
}

# The activity class, as classes.dex.
$classes = Join-Path $out 'classes'
$dex = Join-Path $out 'dex'
New-Item -ItemType Directory -Force $classes, $dex | Out-Null
Get-ChildItem $classes -Recurse -File | ForEach-Object { $_.Delete() }
$sources = @(Get-ChildItem (Join-Path $root 'shells\android\java') -Recurse -Filter *.java | ForEach-Object FullName)
Invoke-Tool (Find-JdkTool 'javac') --release 11 -classpath $platform -d $classes @sources
$classFiles = @(Get-ChildItem $classes -Recurse -Filter *.class | ForEach-Object FullName)
Invoke-Tool (Join-Path $buildTools 'd8.bat') --min-api 26 --lib $platform --output $dex @classFiles

$unsigned = Join-Path $out 'unsigned.apk'
$aligned = Join-Path $out 'aligned.apk'
$apk = Join-Path $out 'molviz.apk'
Invoke-Tool (Join-Path $buildTools 'aapt2.exe') link -o $unsigned -I $platform `
    --manifest (Join-Path $root 'shells\android\AndroidManifest.xml')

Push-Location $out
try {
    Invoke-Tool (Join-Path $buildTools 'aapt.exe') add -f $unsigned "lib/$abi/libmolviz_android.so"
} finally { Pop-Location }
Push-Location $dex
try {
    Invoke-Tool (Join-Path $buildTools 'aapt.exe') add -f $unsigned 'classes.dex'
} finally { Pop-Location }
Invoke-Tool (Join-Path $buildTools 'zipalign.exe') -f 4 $unsigned $aligned

$signer = Join-Path $buildTools 'apksigner.bat'
if ($Release) {
    $signing = Join-Path $env:LOCALAPPDATA 'Molviz\signing'
    $keystore = Join-Path $signing 'molviz-release.p12'
    $password = Join-Path $signing 'molviz-password.dpapi'
    if (-not (Test-Path -LiteralPath $keystore) -or -not (Test-Path -LiteralPath $password)) {
        throw 'Release credentials not found. Restore the original key, or run new-android-key.ps1 only for a new app.'
    }
    $secret = ConvertTo-SecureString -String ([IO.File]::ReadAllText($password))
    try {
        $env:MOLVIZ_APK_PASS = [Net.NetworkCredential]::new('', $secret).Password
        Invoke-Tool $signer sign --ks $keystore --ks-key-alias molviz-release --ks-pass env:MOLVIZ_APK_PASS --key-pass env:MOLVIZ_APK_PASS --out $apk $aligned
    } finally {
        $env:MOLVIZ_APK_PASS = $null
        $secret.Dispose()
    }
} else {
    $keystore = Join-Path $out 'debug.keystore'
    if (-not (Test-Path -LiteralPath $keystore)) {
        Invoke-Tool (Find-JdkTool 'keytool') -genkeypair -keystore $keystore -storepass android `
            -keypass android -alias debug -keyalg RSA -keysize 2048 -validity 10000 `
            -dname 'CN=Android Debug,O=Android,C=US'
    }
    Invoke-Tool $signer sign --ks $keystore --ks-pass pass:android --key-pass pass:android --out $apk $aligned
}
Invoke-Tool $signer verify --verbose --print-certs $apk
Invoke-Tool (Join-Path $buildTools 'zipalign.exe') -c 4 $apk
Remove-Item -LiteralPath $unsigned, $aligned

Write-Host "Built $apk ($([math]::Round((Get-Item $apk).Length / 1MB, 1)) MB)"
if ($Install) {
    Invoke-Tool (Join-Path $env:ANDROID_HOME 'platform-tools\adb.exe') install -r $apk
}
