# Builds the two distributable archives.
#
#   ./scripts/release.ps1                 # version from the workspace manifest
#   ./scripts/release.ps1 -Version 0.2.0
#
# The overlay zip holds the DLL, its import library and the C header. The OBS
# zip holds the plugin in the folder layout OBS expects.
param(
    [string]$Version = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    if (-not $Version) {
        $manifest = Get-Content "Cargo.toml" -Raw
        if ($manifest -match 'version\s*=\s*"([^"]+)"') {
            $Version = $matches[1]
        } else {
            throw "cannot read the version from Cargo.toml"
        }
    }

    if (-not (Test-Path "target\obs-sdk\obs.lib")) {
        throw "obs.lib missing; run scripts\make-obs-lib.ps1 first"
    }

    & cargo build --release --workspace
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

    $dist = Join-Path $root "dist"
    $overlay = Join-Path $dist "lyric-overlay-$Version"
    $obs = Join-Path $dist "lyric-obs-$Version"
    Remove-Item -Recurse -Force $overlay, $obs -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path "$overlay\include" | Out-Null
    New-Item -ItemType Directory -Force -Path "$obs\obs-plugins\64bit" | Out-Null

    Copy-Item "target\release\lyric_overlay.dll" "$overlay\" -Force
    Copy-Item "target\release\lyric_overlay.dll.lib" "$overlay\lyric_overlay.lib" -Force
    Copy-Item "crates\lyr-abi\include\lyric_overlay.h" "$overlay\include\" -Force
    Copy-Item "README.md", "LICENSE-MIT", "LICENSE-APACHE" $overlay -Force

    Copy-Item "target\release\lyric_obs.dll" "$obs\obs-plugins\64bit\" -Force
    Copy-Item "README.md", "LICENSE-MIT", "LICENSE-APACHE" $obs -Force

    $overlayZip = Join-Path $dist "lyric-overlay-$Version.zip"
    $obsZip = Join-Path $dist "lyric-obs-$Version.zip"
    Remove-Item $overlayZip, $obsZip -ErrorAction SilentlyContinue
    Compress-Archive -Path "$overlay\*" -DestinationPath $overlayZip
    # The plugin archive must keep the obs-plugins folder at its root.
    Compress-Archive -Path "$obs\obs-plugins" -DestinationPath $obsZip
    Compress-Archive -Path "$obs\README.md", "$obs\LICENSE-MIT", "$obs\LICENSE-APACHE" -DestinationPath $obsZip -Update

    Get-ChildItem $dist -Filter "*.zip" | Select-Object Name, Length | Format-Table -AutoSize
} finally {
    Pop-Location
}
