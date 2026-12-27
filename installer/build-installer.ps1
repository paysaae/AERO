$ErrorActionPreference = "Stop"

$installerDir = $PSScriptRoot
$repoRoot     = Split-Path -Parent $installerDir
$distDir      = Join-Path $installerDir "dist"
$nsiFile      = Join-Path $installerDir "aero-setup.nsi"
$vsixScript   = Join-Path $repoRoot "aero-studio\package-vsix.ps1"

Write-Host "=== AERO Windows Installer Builder (NSIS) ==="

# 1. Verify release compiler & runtime exist
$aeroExe = Join-Path $repoRoot "target\release\aero.exe"
$aeroRt  = Join-Path $repoRoot "target\release\aero_runtime.lib"
if (-not (Test-Path $aeroExe) -or -not (Test-Path $aeroRt)) {
    throw "Missing release binaries ($aeroExe / $aeroRt). Run 'cargo build --release --workspace' first."
}

# 2. Rebuild AERO Studio .vsix package
Write-Host "[1/3] Packaging AERO Studio VSIX..."
& powershell -NoProfile -ExecutionPolicy Bypass -File $vsixScript

# 3. Locate makensis.exe
Write-Host "[2/3] Locating NSIS (makensis.exe)..."
$makensis = (Get-Command makensis -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue)
if (-not $makensis) {
    foreach ($cand in @(
        "C:\Program Files (x86)\NSIS\makensis.exe",
        "C:\Program Files\NSIS\makensis.exe"
    )) {
        if (Test-Path $cand) {
            $makensis = $cand
            break
        }
    }
}
if (-not $makensis) {
    throw "NSIS (makensis.exe) not found! Install NSIS 3.x (https://nsis.sourceforge.io/) or run: winget install NSIS.NSIS"
}
Write-Host "Using NSIS: $makensis"

# 4. Compile NSIS installer
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
Write-Host "[3/3] Compiling $nsiFile ..."
& $makensis /INPUTCHARSET UTF8 /V3 $nsiFile
if ($LASTEXITCODE -ne 0) {
    throw "makensis failed with exit code $LASTEXITCODE"
}

$setupExe = Join-Path $distDir "AERO-0.5.0-Setup-x64.exe"
if (-not (Test-Path $setupExe)) {
    throw "Expected output not found: $setupExe"
}

$info = Get-Item $setupExe
Write-Host ""
Write-Host "SUCCESS! Built Windows NSIS Installer:"
Write-Host "  Path: $($info.FullName)"
Write-Host "  Size: $($info.Length) bytes ($([Math]::Round($info.Length / 1MB, 2)) MB)"
