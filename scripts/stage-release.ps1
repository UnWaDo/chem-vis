# Publish one new version via the GitHub Actions release workflow.
# Only the already signed APK is added to the temporary branch.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$apk = Join-Path $root 'build\android-release\molviz.apk'
if (-not (Test-Path -LiteralPath $apk -PathType Leaf)) { throw 'Build the release APK first.' }

function Invoke-ReleaseGit {
    & git @args
    if ($LASTEXITCODE -ne 0) { throw "Git $($args[0]) failed ($LASTEXITCODE)" }
}

Push-Location $root
$previousIndex = $env:GIT_INDEX_FILE
$tempIndex = Join-Path $root ("build\release-index-" + [Guid]::NewGuid().ToString('N'))
try {
    $source = Invoke-ReleaseGit rev-parse HEAD
    $main = Invoke-ReleaseGit ls-remote origin refs/heads/main
    if (-not $main -or $source -ne ($main -split '\s+')[0]) { throw 'Push the source commit to main first.' }
    $manifest = [xml](Invoke-ReleaseGit show HEAD:shells/android/AndroidManifest.xml | Out-String)
    $version = $manifest.manifest.GetAttribute('versionName', 'http://schemas.android.com/apk/res/android')
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Unexpected release version.' }
    $tag = "v$version"
    $branch = "refs/heads/release/$tag"
    if (Invoke-ReleaseGit ls-remote origin "refs/tags/$tag" $branch) {
        throw 'A release tag or staging branch for this version already exists.'
    }

    $env:GIT_INDEX_FILE = $tempIndex
    Invoke-ReleaseGit read-tree $source
    $blob = Invoke-ReleaseGit hash-object -w --no-filters -- $apk
    Invoke-ReleaseGit update-index --add --cacheinfo "100644,$blob,release-input/molviz.apk"
    $tree = Invoke-ReleaseGit write-tree
    $stage = Invoke-ReleaseGit commit-tree $tree -p $source -m "Stage signed Android APK for $tag"
    $changes = @(Invoke-ReleaseGit diff --name-only $source $stage)
    if ($changes.Count -ne 1 -or $changes[0] -ne 'release-input/molviz.apk') {
        throw 'Unexpected changes in temporary release branch.'
    }
    Invoke-ReleaseGit push origin ("{0}:{1}" -f $stage, $branch)
    Write-Output "Staged $tag at $stage for source $source"
} finally {
    $env:GIT_INDEX_FILE = $previousIndex
    if (Test-Path -LiteralPath $tempIndex) { Remove-Item -LiteralPath $tempIndex }
    Pop-Location
}
