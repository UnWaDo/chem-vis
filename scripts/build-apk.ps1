# Builds build/android/molviz.apk. NativeActivity needs no Java code, so no Gradle either.
# Needs ANDROID_HOME, ANDROID_NDK_HOME, JDK and: cargo install cargo-ndk
param(
    [switch]$Debug,
    [switch]$Install
)
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$out = Join-Path $root 'build\android'
$abi = 'arm64-v8a'
$buildTools = Join-Path $env:ANDROID_HOME 'build-tools\35.0.0'
$platform = Join-Path $env:ANDROID_HOME 'platforms\android-35\android.jar'
New-Item -ItemType Directory -Force $out | Out-Null

function Invoke-Tool {
    & $args[0] @($args | Select-Object -Skip 1)
    if ($LASTEXITCODE -ne 0) { throw "$($args[0]) failed with exit code $LASTEXITCODE" }
}

$cargoArgs = @('ndk', '-t', $abi, '-P', '26', '-o', (Join-Path $out 'lib'), 'build', '-p', 'molviz-android')
if (-not $Debug) { $cargoArgs += '--release' }
Push-Location $root
try { Invoke-Tool cargo @cargoArgs } finally { Pop-Location }

$unsigned = Join-Path $out 'unsigned.apk'
$aligned = Join-Path $out 'aligned.apk'
$apk = Join-Path $out 'molviz.apk'
Invoke-Tool (Join-Path $buildTools 'aapt2.exe') link -o $unsigned -I $platform `
    --manifest (Join-Path $root 'shells\android\AndroidManifest.xml')

Push-Location $out
try {
    Invoke-Tool (Join-Path $buildTools 'aapt.exe') add -f $unsigned "lib/$abi/libmolviz_android.so"
} finally { Pop-Location }
Invoke-Tool (Join-Path $buildTools 'zipalign.exe') -f 4 $unsigned $aligned

# The conventional debug key: it only lets the APK be installed for testing.
$keystore = Join-Path $out 'debug.keystore'
if (-not (Test-Path $keystore)) {
    Invoke-Tool keytool -genkeypair -keystore $keystore -storepass android -keypass android `
        -alias debug -keyalg RSA -keysize 2048 -validity 10000 -dname 'CN=Android Debug,O=Android,C=US'
}
Invoke-Tool (Join-Path $buildTools 'apksigner.bat') sign --ks $keystore --ks-pass pass:android `
    --key-pass pass:android --out $apk $aligned
Remove-Item $unsigned, $aligned

Write-Host "Built $apk ($([math]::Round((Get-Item $apk).Length / 1MB, 1)) MB)"
if ($Install) {
    Invoke-Tool (Join-Path $env:ANDROID_HOME 'platform-tools\adb.exe') install -r $apk
}
