# Run once under the Windows account that will sign Android releases.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Windows DPAPI is required.' }
$signing = Join-Path $env:LOCALAPPDATA 'Molviz\signing'
$key = Join-Path $signing 'molviz-release.p12'
$password = Join-Path $signing 'molviz-password.dpapi'
$keytool = if ($env:JAVA_HOME) { Join-Path $env:JAVA_HOME 'bin\keytool.exe' } else { 'keytool.exe' }
$null = Get-Command $keytool -ErrorAction Stop
if ((Test-Path -LiteralPath $key) -or (Test-Path -LiteralPath $password)) {
    throw 'Signing files already exist. Reuse them for updates. No files have been replaced.'
}

# Restrict the newly created signing directory before writing the credentials.
if (Test-Path -LiteralPath $signing) {
    $dir = Get-Item -LiteralPath $signing
    if (($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-ChildItem -LiteralPath $signing -Force)) {
        throw 'Expected an empty, local signing directory.'
    }
} else {
    $null = New-Item -ItemType Directory -Path $signing -Force
}
$owner = [Security.Principal.WindowsIdentity]::GetCurrent().User
$access = New-Object Security.AccessControl.DirectorySecurity
$access.SetAccessRuleProtection($true, $false)
$access.SetOwner($owner)
$rule = [Security.AccessControl.FileSystemAccessRule]::new(
    $owner, 'FullControl', 'ContainerInherit, ObjectInherit', 'None', 'Allow')
$access.AddAccessRule($rule)
Set-Acl -LiteralPath $signing -AclObject $access

$random = [Security.Cryptography.RandomNumberGenerator]::Create()
$bytes = New-Object byte[] 32
try {
    $random.GetBytes($bytes)
    $env:MOLVIZ_NEW_KEY_PASS = [BitConverter]::ToString($bytes).Replace('-', '')
    $secret = ConvertTo-SecureString -String $env:MOLVIZ_NEW_KEY_PASS -AsPlainText -Force
    $sealed = ConvertFrom-SecureString -SecureString $secret
    $file = [IO.File]::Open($password, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write)
    try {
        $data = [Text.Encoding]::ASCII.GetBytes($sealed)
        $file.Write($data, 0, $data.Length)
    } finally { $file.Dispose() }
    & $keytool -genkeypair -noprompt -storetype PKCS12 -keystore $key -alias molviz-release -keyalg RSA -keysize 3072 -validity 10000 -dname 'CN=Molviz Release' -storepass:env MOLVIZ_NEW_KEY_PASS -keypass:env MOLVIZ_NEW_KEY_PASS
    if ($LASTEXITCODE -ne 0) { throw "keytool failed ($LASTEXITCODE)" }
    & $keytool -list -keystore $key -alias molviz-release -storepass:env MOLVIZ_NEW_KEY_PASS
    if ($LASTEXITCODE -ne 0) { throw 'Cannot verify the signing certificate.' }
    Write-Output "Signing files created in $signing"
} finally {
    $env:MOLVIZ_NEW_KEY_PASS = $null
    [Array]::Clear($bytes, 0, $bytes.Length)
    $random.Dispose()
    if ($secret) { $secret.Dispose() }
}
