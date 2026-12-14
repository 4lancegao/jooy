# Jooy standalone CLI installer for Windows (`M5-T05`).
# Usage:
#   irm https://raw.githubusercontent.com/4lancegao/jooy/main/scripts/install.ps1 | iex

param(
    [string]$Version = $(if ($env:JOOY_VERSION) { $env:JOOY_VERSION } else { "latest" }),
    [string]$InstallDir = $(if ($env:JOOY_INSTALL_DIR) { $env:JOOY_INSTALL_DIR } else { Join-Path $HOME ".jooy\bin" }),
    [string]$Repo = $(if ($env:JOOY_GITHUB_REPO) { $env:JOOY_GITHUB_REPO } else { "4lancegao/jooy" }),
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

$archRaw = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
switch ($archRaw) {
    "x64"   { $target = "x86_64-pc-windows-msvc" }
    "arm64" { $target = "aarch64-pc-windows-msvc" }
    default { throw "Unsupported Windows architecture: $archRaw" }
}

$archive = "jooy-$target.zip"
if ($Version -eq "latest") {
    $baseUrl = "https://github.com/$Repo/releases/latest/download"
} else {
    $baseUrl = "https://github.com/$Repo/releases/download/$Version"
}

$archiveUrl = "$baseUrl/$archive"
$sumsUrl = "$baseUrl/SHA256SUMS.txt"

if ($DryRun -or $env:JOOY_INSTALL_DRY_RUN -eq "1") {
    Write-Output "target=$target"
    Write-Output "archive_url=$archiveUrl"
    Write-Output "install_dir=$InstallDir"
    exit 0
}

$tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("jooy-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null

try {
    $zipPath = Join-Path $tmpDir $archive
    $sumsPath = Join-Path $tmpDir "SHA256SUMS.txt"

    Write-Host "Downloading Jooy CLI ($target) from $archiveUrl..."
    Invoke-WebRequest -Uri $archiveUrl -OutFile $zipPath -UseBasicParsing
    Invoke-WebRequest -Uri $sumsUrl -OutFile $sumsPath -UseBasicParsing

    $expectedLine = Get-Content $sumsPath | Where-Object { $_ -match "\s$([regex]::Escape($archive))$" } | Select-Object -First 1
    if (-not $expectedLine) {
        throw "Checksum entry for $archive not found in SHA256SUMS.txt"
    }
    $expectedHash = ($expectedLine -split '\s+')[0].ToLowerInvariant()
    $actualHash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualHash -ne $expectedHash) {
        throw "SHA-256 mismatch for ${archive}: expected $expectedHash, got $actualHash"
    }

    Expand-Archive -Path $zipPath -DestinationPath $tmpDir -Force
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    Copy-Item -Path (Join-Path $tmpDir "jooy.exe") -Destination (Join-Path $InstallDir "jooy.exe") -Force

    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $userPath) { $userPath = "" }
    $parts = $userPath -split ";" | Where-Object { $_ -ne "" }
    if ($parts -notcontains $InstallDir) {
        $newPath = (($parts + $InstallDir) -join ";")
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        Write-Host "Added $InstallDir to User PATH."
    }

    Write-Host "Installed jooy.exe -> $(Join-Path $InstallDir 'jooy.exe')"
} finally {
    Remove-Item -Recurse -Force $tmpDir -ErrorAction SilentlyContinue
}
