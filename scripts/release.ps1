# Builds the two distributable archives.
#
#   ./scripts/release.ps1                 # version from the workspace manifest
#   ./scripts/release.ps1 -Version 0.2.0
#
# The overlay zip holds the DLL, its import library and the C header. The OBS
# zip holds the plugin twice: in the layout OBS 33 expects and in the legacy one
# that older versions read. OBS loads the new location first and skips the legacy
# copy, so carrying both is safe and keeps one archive working everywhere.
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
    # OBS looks for <plugin-folder>\<plugin-folder>.dll, so the folder has to be
    # named after the module.
    New-Item -ItemType Directory -Force -Path "$obs\plugins\lyric_obs" | Out-Null
    New-Item -ItemType Directory -Force -Path "$obs\obs-plugins\64bit" | Out-Null

    Copy-Item "target\release\lyric_overlay.dll" "$overlay\" -Force
    Copy-Item "target\release\lyric_overlay.dll.lib" "$overlay\lyric_overlay.lib" -Force
    Copy-Item "crates\lyr-abi\include\lyric_overlay.h" "$overlay\include\" -Force
    Copy-Item "README.md", "CHANGELOG.md", "LICENSE-MIT", "LICENSE-APACHE" $overlay -Force

    # OBS 33 and later: one folder per plugin, the module beside its data.
    Copy-Item "target\release\lyric_obs.dll" "$obs\plugins\lyric_obs\" -Force
    # OBS 32 and earlier, still honoured until 34.
    Copy-Item "target\release\lyric_obs.dll" "$obs\obs-plugins\64bit\" -Force

    # Locale files travel with the plugin: the new layout reads them from the
    # plugin folder, the legacy one from data\obs-plugins\<module>\locale.
    New-Item -ItemType Directory -Force -Path "$obs\plugins\lyric_obs\data\locale" | Out-Null
    Copy-Item "crates\lyr-obs\data\locale\*.ini" "$obs\plugins\lyric_obs\data\locale\" -Force
    # Style packages travel with the plugin too: the source's Style list reads
    # them from data\styles, and the legacy layout from data\obs-plugins.
    New-Item -ItemType Directory -Force -Path "$obs\plugins\lyric_obs\data\styles" | Out-Null
    Copy-Item "styles\*" "$obs\plugins\lyric_obs\data\styles\" -Recurse -Force
    New-Item -ItemType Directory -Force -Path "$obs\data\obs-plugins\lyric_obs\styles" | Out-Null
    Copy-Item "styles\*" "$obs\data\obs-plugins\lyric_obs\styles\" -Recurse -Force
    New-Item -ItemType Directory -Force -Path "$obs\data\obs-plugins\lyric_obs\locale" | Out-Null
    Copy-Item "crates\lyr-obs\data\locale\*.ini" "$obs\data\obs-plugins\lyric_obs\locale\" -Force
    Copy-Item "README.md", "CHANGELOG.md", "LICENSE-MIT", "LICENSE-APACHE" $obs -Force

    $overlayZip = Join-Path $dist "lyric-overlay-$Version.zip"
    $obsZip = Join-Path $dist "lyric-obs-$Version.zip"
    Remove-Item $overlayZip, $obsZip -ErrorAction SilentlyContinue
    Compress-Archive -Path "$overlay\*" -DestinationPath $overlayZip
    # Both folders must sit at the archive root.
    Compress-Archive -Path "$obs\plugins", "$obs\obs-plugins", "$obs\data" -DestinationPath $obsZip
    Compress-Archive -Path "$obs\README.md", "$obs\CHANGELOG.md", "$obs\LICENSE-MIT", "$obs\LICENSE-APACHE" -DestinationPath $obsZip -Update

    Get-ChildItem $dist -Filter "*.zip" | Select-Object Name, Length | Format-Table -AutoSize
} finally {
    Pop-Location
}
