[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Message = "",
    [string]$Proxy = "",
    [switch]$SkipPush
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Write-Utf8NoBom([string]$Path, [string]$Text) {
    $enc = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Text, $enc)
}

$versionFile = Join-Path $root "VERSION"
$cargoFile = Join-Path $root "Cargo.toml"
$lockFile = Join-Path $root "Cargo.lock"

if (-not (Test-Path $versionFile)) {
    throw "VERSION file not found: $versionFile"
}

$raw = (Get-Content $versionFile -Raw).Trim().TrimStart("v")
if ($raw -notmatch '^(\d+)\.(\d+)\.(\d+)$') {
    throw "Invalid VERSION format (expected x.y.zz): $raw"
}
$major = [int]$Matches[1]
$minor = [int]$Matches[2]
$patch = [int]$Matches[3]

$nextPatch = $patch + 1
if ($nextPatch -ge 100) {
    $minor += 1
    $nextPatch = 0
}
$displayVersion = "{0}.{1}.{2:D2}" -f $major, $minor, $nextPatch
$semverVersion = "{0}.{1}.{2}" -f $major, $minor, $nextPatch
$tag = "v$displayVersion"

$existingTag = & git tag --list $tag
if ($LASTEXITCODE -ne 0) {
    throw "Could not check existing tags"
}
if (-not [string]::IsNullOrWhiteSpace($existingTag)) {
    throw "Tag already exists: $tag"
}

$origVersionText = [System.IO.File]::ReadAllText($versionFile)
$origCargoText = [System.IO.File]::ReadAllText($cargoFile)
$origLockText = $null
if (Test-Path $lockFile) {
    $origLockText = [System.IO.File]::ReadAllText($lockFile)
}

$cargoRegex = [regex]::new('(?m)^version\s*=\s*"[^"]+"')
if (-not $cargoRegex.IsMatch($origCargoText)) {
    throw "Could not find package version in Cargo.toml"
}
$newCargoText = $cargoRegex.Replace($origCargoText, ('version = "{0}"' -f $semverVersion), 1)

$buildOk = $false
try {
    Write-Utf8NoBom $versionFile ("{0}`n" -f $displayVersion)
    Write-Utf8NoBom $cargoFile $newCargoText
    Write-Host ("Bumping version: v{0} -> {1}" -f $raw, $tag)

    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    $env:PATH = "$cargoBin;" + $env:PATH

    $mingwBin = Join-Path $env:USERPROFILE ".opencode-migrator-tools\mingw64\bin"
    if (Test-Path (Join-Path $mingwBin "gcc.exe")) {
        $env:PATH = "$mingwBin;" + $env:PATH
    } elseif (-not (Get-Command gcc.exe -ErrorAction SilentlyContinue)) {
        throw "MinGW gcc.exe not found. Install MinGW-w64 GCC or place it in $mingwBin"
    }
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = "rust-lld"

    & cargo build --release
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }

    $metaJson = & cargo metadata --format-version 1 --no-deps
    if ($LASTEXITCODE -ne 0) {
        throw "cargo metadata failed"
    }
    $targetDir = ($metaJson | ConvertFrom-Json).target_directory
    $builtExe = Join-Path $targetDir "release\opencode-migrator.exe"
    if (-not (Test-Path $builtExe)) {
        throw "Built executable not found: $builtExe"
    }

    $distDir = Join-Path $root "dist"
    if (-not (Test-Path $distDir)) {
        New-Item -ItemType Directory -Path $distDir | Out-Null
    }
    $distExe = Join-Path $distDir "opencode-migrator.exe"
    Copy-Item $builtExe $distExe -Force

    $buildOk = $true
} finally {
    if (-not $buildOk) {
        Write-Utf8NoBom $versionFile $origVersionText
        Write-Utf8NoBom $cargoFile $origCargoText
        if ($null -ne $origLockText) {
            Write-Utf8NoBom $lockFile $origLockText
        }
        Write-Host "Build failed; restored VERSION/Cargo.toml/Cargo.lock." -ForegroundColor Red
    }
}

if ([string]::IsNullOrWhiteSpace($Message)) {
    $Message = "chore(release): $tag"
}

& git add -A
if ($LASTEXITCODE -ne 0) { throw "git add failed" }

& git commit -m $Message
if ($LASTEXITCODE -ne 0) { throw "git commit failed" }

& git tag -a $tag -m $tag
if ($LASTEXITCODE -ne 0) { throw "git tag failed" }

if ($SkipPush) {
    Write-Host ("Committed and tagged {0} (push skipped)." -f $tag)
    return
}

if (-not [string]::IsNullOrWhiteSpace($Proxy)) {
    $env:HTTPS_PROXY = $Proxy
    $env:HTTP_PROXY = $Proxy
}

& git push origin main
if ($LASTEXITCODE -ne 0) { throw "git push main failed" }

& git push origin $tag
if ($LASTEXITCODE -ne 0) { throw "git push tag failed" }

Write-Host ("Released {0} ({1}) and pushed to origin." -f $tag, $Message) -ForegroundColor Green
