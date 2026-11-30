# Builds the libobs import library from an installed OBS.
#
# OBS ships obs.dll but not obs.lib, and the C toolchain on this machine cannot
# compile the sources, so the import library is generated from the DLL's export
# table. That also pins the plugin to the exact runtime that will load it.
#
#   ./scripts/make-obs-lib.ps1
#   ./scripts/make-obs-lib.ps1 -ObsDir "D:\OBS" -OutDir "target\obs-sdk"
param(
    [string]$ObsDir = "C:\Program Files\obs-studio",
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
if (-not $OutDir) { $OutDir = Join-Path $root "target\obs-sdk" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$obsDll = Join-Path $ObsDir "bin\64bit\obs.dll"
if (-not (Test-Path $obsDll)) { throw "obs.dll not found at $obsDll" }

function Find-Tool($name) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $path = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find "VC\Tools\MSVC\*\bin\Hostx64\x64\$name" | Select-Object -First 1
        if ($path) { return $path }
    }
    $candidate = Get-ChildItem "C:\Program Files\Microsoft Visual Studio\*\*\VC\Tools\MSVC\*\bin\Hostx64\x64\$name" -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($candidate) { return $candidate.FullName }
    throw "$name not found; install the MSVC build tools"
}

$dumpbin = Find-Tool "dumpbin.exe"
$libexe = Find-Tool "lib.exe"

& $dumpbin /exports $obsDll > (Join-Path $OutDir "exports.txt")
$names = Get-Content (Join-Path $OutDir "exports.txt") | ForEach-Object {
    if ($_ -match '^\s+\d+\s+[0-9A-F]+\s+[0-9A-F]+\s+(\S+)') { $matches[1] }
} | Sort-Object -Unique

if ($names.Count -lt 100) { throw "only $($names.Count) exports parsed, something is wrong" }

$def = @("LIBRARY obs.dll", "EXPORTS") + ($names | ForEach-Object { "    $_" })
Set-Content (Join-Path $OutDir "obs.def") ($def -join "`r`n") -Encoding ascii
$defPath = Join-Path $OutDir "obs.def"
$libPath = Join-Path $OutDir "obs.lib"
& $libexe "/def:$defPath" "/machine:x64" "/out:$libPath" | Out-Null

$lib = $libPath
if (-not (Test-Path $lib)) { throw "lib.exe did not produce $lib" }
Write-Host "wrote $lib from $($names.Count) exports of $obsDll"
