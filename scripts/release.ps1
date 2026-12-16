# Builds the distributable archives.
#
#   ./scripts/release.ps1                 # version from the workspace manifest
#   ./scripts/release.ps1 -Version 0.2.0
#   ./scripts/release.ps1 -Output target/trial   # somewhere else than dist
#
# The overlay zip holds the DLL, its import library and the C header. The two OBS
# zips hold the same plugin, each in a single layout:
#   -obs33  for OBS 33 and later: plugins\lyra_obs\ with data beside the module
#   -obs32  for OBS 32 and earlier: obs-plugins\64bit\ and data\obs-plugins\lyra_obs\
#
# Every archive carries THIRD-PARTY-NOTICES.md for the ported code, and the
# licences of the crates its DLL links.
#
# The staged OBS trees also feed build-installer.ps1, which writes the
# Lyra-OBS-Setup-<version>.exe installer beside the archives.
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
    $obs33 = Join-Path $dist "lyra-obs-$Version-obs33"
    $obs32 = Join-Path $dist "lyra-obs-$Version-obs32"
    # The staging folder of the old combined archive.
    $combined = Join-Path $dist "lyra-obs-$Version"
    Remove-Item -Recurse -Force $overlay, $obs33, $obs32, $combined -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path "$overlay\include" | Out-Null

    Copy-Item "target\release\lyra_overlay.dll" "$overlay\" -Force
    Copy-Item "target\release\lyra_overlay.dll.lib" "$overlay\lyra_overlay.lib" -Force
    Copy-Item "crates\lyra-abi\include\lyra_overlay.h" "$overlay\include\" -Force
    Copy-Item $documents $overlay -Force
    Copy-Licence "lyra-abi" $overlay

    # OBS 33 and later: one folder per plugin, with the module and all its data
    # beside each other. OBS looks for <plugin-folder>\<plugin-folder>.dll, so
    # the folder has to be named after the module.
    $obs33Plugin = Join-Path $obs33 "plugins\lyra_obs"
    New-Item -ItemType Directory -Force -Path "$obs33Plugin\data\locale", "$obs33Plugin\data\styles" | Out-Null
    Copy-Item "target\release\lyra_obs.dll" "$obs33Plugin\" -Force
    Copy-Item "crates\lyra-obs\data\locale\*.ini" "$obs33Plugin\data\locale\" -Force
    Copy-Item "styles\*" "$obs33Plugin\data\styles\" -Recurse -Force

    # OBS 32 and earlier: the module under obs-plugins\64bit and its data under
    # data\obs-plugins\<module>. Neither archive carries the other's layout.
    $obs32Plugin = Join-Path $obs32 "data\obs-plugins\lyra_obs"
    New-Item -ItemType Directory -Force -Path "$obs32\obs-plugins\64bit", "$obs32Plugin\locale", "$obs32Plugin\styles" | Out-Null
    Copy-Item "target\release\lyra_obs.dll" "$obs32\obs-plugins\64bit\" -Force
    Copy-Item "crates\lyra-obs\data\locale\*.ini" "$obs32Plugin\locale\" -Force
    Copy-Item "styles\*" "$obs32Plugin\styles\" -Recurse -Force

    foreach ($obs in $obs33, $obs32) {
        Copy-Item $documents $obs -Force
        Copy-Licence "lyra-obs" $obs
    }

    $overlayZip = Join-Path $dist "lyra-$Version.zip"
    $obs33Zip = Join-Path $dist "lyra-obs-$Version-obs33.zip"
    $obs32Zip = Join-Path $dist "lyra-obs-$Version-obs32.zip"
    # Remove the old combined archive as well, so only the split ones remain.
    $combinedZip = Join-Path $dist "lyra-obs-$Version.zip"
    Remove-Item $overlayZip, $obs33Zip, $obs32Zip, $combinedZip -ErrorAction SilentlyContinue
    Compress-Archive -Path "$overlay\*" -DestinationPath $overlayZip
    # The folders must sit at the archive root.
    Compress-Archive -Path "$obs33\*" -DestinationPath $obs33Zip
    Compress-Archive -Path "$obs32\*" -DestinationPath $obs32Zip

    & (Join-Path $PSScriptRoot "build-installer.ps1") -Version $Version -Dist $dist
    Get-ChildItem $dist -File |
        Where-Object { $_.Name -like "lyra-*.zip" -or $_.Name -like "Lyra-OBS-Setup-*.exe" } |
        Sort-Object Name | Select-Object Name, Length | Format-Table -AutoSize
} finally {
    Pop-Location
}
