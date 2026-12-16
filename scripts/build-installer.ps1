# Builds Lyra-OBS-Setup-<version>.exe with Inno Setup 7.
#
#   ./scripts/build-installer.ps1                 # after release.ps1 staged dist
#   ./scripts/build-installer.ps1 -Dist target/trial
#   ./scripts/build-installer.ps1 -Iscc "C:\Program Files\Inno Setup 7\ISCC.exe"
#
# The installer is one executable for both layouts. It reads the OBS version
# from the chosen OBS folder and copies the matching staged files; release.ps1
# calls this script after it has built and staged them.
param(
    [string]$Version = "",
    [string]$Dist = "dist",
    [string]$Iscc = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent

if (-not $Version) {
    $manifest = Get-Content (Join-Path $root "Cargo.toml") -Raw
    if ($manifest -match 'version\s*=\s*"([^"]+)"') {
        $Version = $matches[1]
    } else {
        throw "cannot read the version from Cargo.toml"
    }
}

$distPath = [IO.Path]::GetFullPath([IO.Path]::Combine($root, $Dist))
$stage33 = Join-Path $distPath "lyra-obs-$Version-obs33"
$stage32 = Join-Path $distPath "lyra-obs-$Version-obs32"
$required = @(
    "$stage33\plugins\lyra_obs\lyra_obs.dll",
    "$stage33\plugins\lyra_obs\data\locale",
    "$stage33\plugins\lyra_obs\data\styles",
    "$stage33\licenses",
    "$stage32\obs-plugins\64bit\lyra_obs.dll",
    "$stage32\data\obs-plugins\lyra_obs\locale",
    "$stage32\data\obs-plugins\lyra_obs\styles",
    "$stage32\licenses"
)
foreach ($item in $required) {
    if (-not (Test-Path -LiteralPath $item)) {
        throw "missing installer payload '$item'; run scripts\release.ps1 first"
    }
}

$compiler = $Iscc
if (-not $compiler) {
    $candidates = @(
        "${env:ProgramFiles}\Inno Setup 7\ISCC.exe"
        "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe"
        "$env:LOCALAPPDATA\Programs\Inno Setup 7\ISCC.exe"
    )
    $compiler = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $compiler) {
        $command = Get-Command iscc.exe -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($command) { $compiler = $command.Source }
    }
}
if (-not $compiler -or -not (Test-Path -LiteralPath $compiler)) {
    throw "ISCC.exe not found; install Inno Setup 7 or pass -Iscc <path>"
}

# --no-ide-signtools keeps a release reproducible on machines with signing
# profiles configured in the Inno IDE. Pass a SignTool explicitly when a
# certificate is available.
$script = Join-Path $PSScriptRoot "installer.iss"
& $compiler --quiet "--define=Version=$Version" "--output-dir=$distPath" "--no-ide-signtools" $script
if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed (exit $LASTEXITCODE)" }

$output = Join-Path $distPath "Lyra-OBS-Setup-$Version.exe"
if (-not (Test-Path -LiteralPath $output)) { throw "expected installer was not produced: $output" }
Get-Item -LiteralPath $output | Select-Object Name, Length, LastWriteTime
