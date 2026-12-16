# Collects the files a GitHub Release publishes.
#
#   ./scripts/collect-release.ps1
#   ./scripts/collect-release.ps1 -ReleaseDir target\trial-assets
#
# release.ps1 builds the zips, installer, and the two DLLs under target\release.
# This script copies the deliverables into one clean folder and writes a
# SHA256SUMS.txt covering every asset in it. GitHub Actions uploads the folder
# as a workflow artifact and attaches it to the release for a version tag.
param(
    [string]$Version = "",
    [string]$Dist = "dist",
    [string]$ReleaseDir = "target\release-assets"
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent

if (-not $Version) {
    $manifest = Get-Content -LiteralPath (Join-Path $root "Cargo.toml") -Raw
    if ($manifest -match 'version\s*=\s*"([^"]+)"') {
        $Version = $matches[1]
    } else {
        throw "cannot read the version from Cargo.toml"
    }
}

$distPath = [IO.Path]::GetFullPath([IO.Path]::Combine($root, $Dist))
$releasePath = [IO.Path]::GetFullPath([IO.Path]::Combine($root, $ReleaseDir))
$release = Join-Path $root "target\release"
$inputs = [ordered]@{
    "lyra_overlay.dll" = Join-Path $release "lyra_overlay.dll"
    "lyra_obs.dll" = Join-Path $release "lyra_obs.dll"
    "lyra-$Version.zip" = Join-Path $distPath "lyra-$Version.zip"
    "lyra-obs-$Version-obs33.zip" = Join-Path $distPath "lyra-obs-$Version-obs33.zip"
    "lyra-obs-$Version-obs32.zip" = Join-Path $distPath "lyra-obs-$Version-obs32.zip"
    "Lyra-OBS-Setup-$Version.exe" = Join-Path $distPath "Lyra-OBS-Setup-$Version.exe"
}

foreach ($source in $inputs.Values) {
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "missing release file '$source'; run scripts\release.ps1 first"
    }
}

if (Test-Path -LiteralPath $releasePath) {
    Remove-Item -LiteralPath $releasePath -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $releasePath | Out-Null

foreach ($name in $inputs.Keys) {
    Copy-Item -LiteralPath $inputs[$name] -Destination (Join-Path $releasePath $name) -Force
}

$lines = Get-ChildItem -LiteralPath $releasePath -File |
    Sort-Object Name |
    ForEach-Object {
        $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $($_.Name)"
    }
Set-Content -LiteralPath (Join-Path $releasePath "SHA256SUMS.txt") -Value $lines -Encoding ascii

Get-ChildItem -LiteralPath $releasePath -File |
    Sort-Object Name |
    Select-Object Name, Length |
    Format-Table -AutoSize
