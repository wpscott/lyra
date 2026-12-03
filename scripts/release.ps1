# Builds the two distributable archives.
#
#   ./scripts/release.ps1                 # version from the workspace manifest
#   ./scripts/release.ps1 -Version 0.2.0
#   ./scripts/release.ps1 -Output target/trial   # somewhere else than dist
#
# The overlay zip holds the DLL, its import library and the C header. The OBS
# zip holds the plugin twice: in the layout OBS 33 expects and in the legacy one
# that older versions read. OBS loads the new location first and skips the legacy
# copy, so carrying both is safe and keeps one archive working everywhere.
#
# Both carry THIRD-PARTY-NOTICES.md for the ported code, and the licences of the
# crates their DLL links.
param(
    [string]$Version = "",
    [string]$Output = "dist"
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$documents = "README.md", "README.zh-CN.md", "CHANGELOG.md", "LICENSE-MIT", "LICENSE-APACHE",
    "THIRD-PARTY-NOTICES.md"

# Copy the licence files of every crate that $Package links, and of the standard
# library, to a `licenses` folder inside $Folder. A crate without any is an error:
# nothing may be shipped without its notice.
function Copy-Licence([string]$Package, [string]$Folder) {
    $licences = New-Item -ItemType Directory -Force -Path "$Folder\licenses"
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
    $tree = & cargo tree --locked --package $Package --edges "normal,no-proc-macro" `
        --target x86_64-pc-windows-msvc --prefix none --format "{p}"
    if ($LASTEXITCODE -ne 0) { throw "cargo tree failed" }

    $sources = @{ "rust" = "$(& rustc --print sysroot)\share\doc\rust" }
    foreach ($line in $tree) {
        # Crates of this workspace have their folder behind the version.
        if ($line -match '^(\S+) v(\S+)( \(\*\))?$') {
            $name = "$($matches[1])-$($matches[2])"
            $sources[$name] = "$cargoHome\registry\src\*\$name"
        }
    }
    foreach ($name in $sources.Keys) {
        $files = Get-ChildItem -Path "$($sources[$name])\*" -File |
            Where-Object { $_.Name -match '^(licen[cs]e|copying|copyright|notice|unlicense)' }
        if (-not $files) { throw "no licence file for $name in $($sources[$name])" }
        New-Item -ItemType Directory -Force -Path "$licences\$name" | Out-Null
        # A zip cannot hold the 1970 some crates date their files with.
        $files | Copy-Item -Destination "$licences\$name" -Force -PassThru |
            ForEach-Object { $_.LastWriteTime = Get-Date }
    }
}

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

    $dist = [IO.Path]::Combine($root, $Output)
    $overlay = Join-Path $dist "lyra-$Version"
    $obs = Join-Path $dist "lyra-obs-$Version"
    Remove-Item -Recurse -Force $overlay, $obs -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path "$overlay\include" | Out-Null
    # OBS looks for <plugin-folder>\<plugin-folder>.dll, so the folder has to be
    # named after the module.
    New-Item -ItemType Directory -Force -Path "$obs\plugins\lyra_obs" | Out-Null
    New-Item -ItemType Directory -Force -Path "$obs\obs-plugins\64bit" | Out-Null

    Copy-Item "target\release\lyra_overlay.dll" "$overlay\" -Force
    Copy-Item "target\release\lyra_overlay.dll.lib" "$overlay\lyra_overlay.lib" -Force
    Copy-Item "crates\lyra-abi\include\lyra_overlay.h" "$overlay\include\" -Force
    Copy-Item $documents $overlay -Force
    Copy-Licence "lyra-abi" $overlay

    # OBS 33 and later: one folder per plugin, the module beside its data.
    Copy-Item "target\release\lyra_obs.dll" "$obs\plugins\lyra_obs\" -Force
    # OBS 32 and earlier, still honoured until 34.
    Copy-Item "target\release\lyra_obs.dll" "$obs\obs-plugins\64bit\" -Force

    # Locale files travel with the plugin: the new layout reads them from the
    # plugin folder, the legacy one from data\obs-plugins\<module>\locale.
    New-Item -ItemType Directory -Force -Path "$obs\plugins\lyra_obs\data\locale" | Out-Null
    Copy-Item "crates\lyra-obs\data\locale\*.ini" "$obs\plugins\lyra_obs\data\locale\" -Force
    # Style packages travel with the plugin too: the source's Style list reads
    # them from data\styles, and the legacy layout from data\obs-plugins.
    New-Item -ItemType Directory -Force -Path "$obs\plugins\lyra_obs\data\styles" | Out-Null
    Copy-Item "styles\*" "$obs\plugins\lyra_obs\data\styles\" -Recurse -Force
    New-Item -ItemType Directory -Force -Path "$obs\data\obs-plugins\lyra_obs\styles" | Out-Null
    Copy-Item "styles\*" "$obs\data\obs-plugins\lyra_obs\styles\" -Recurse -Force
    New-Item -ItemType Directory -Force -Path "$obs\data\obs-plugins\lyra_obs\locale" | Out-Null
    Copy-Item "crates\lyra-obs\data\locale\*.ini" "$obs\data\obs-plugins\lyra_obs\locale\" -Force
    Copy-Item $documents $obs -Force
    Copy-Licence "lyra-obs" $obs

    $overlayZip = Join-Path $dist "lyra-$Version.zip"
    $obsZip = Join-Path $dist "lyra-obs-$Version.zip"
    Remove-Item $overlayZip, $obsZip -ErrorAction SilentlyContinue
    Compress-Archive -Path "$overlay\*" -DestinationPath $overlayZip
    # The folders must sit at the archive root.
    Compress-Archive -Path "$obs\*" -DestinationPath $obsZip

    Get-ChildItem $dist -Filter "*.zip" | Select-Object Name, Length | Format-Table -AutoSize
} finally {
    Pop-Location
}
