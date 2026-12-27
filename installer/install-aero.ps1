param(
    [string]$InstallDir = "$env:LOCALAPPDATA\AERO",
    [switch]$InstallExtension,
    [switch]$RegisterFileAssociations
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$aeroExe = Join-Path $repoRoot "target\release\aero.exe"
$aeroRt  = Join-Path $repoRoot "target\release\aero_runtime.lib"

if (-not (Test-Path $aeroExe)) {
    throw "aero.exe not found at $aeroExe. Run 'cargo build --release --workspace' first."
}

Write-Host "Installing AERO v0.5.0 to $InstallDir ..."
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Copy-Item $aeroExe (Join-Path $InstallDir "aero.exe") -Force
if (Test-Path $aeroRt) {
    Copy-Item $aeroRt (Join-Path $InstallDir "aero_runtime.lib") -Force
}

# Add to User PATH if not already present
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($userPath -notlike "*$InstallDir*") {
    $newPath = if ([string]::IsNullOrWhiteSpace($userPath)) { $InstallDir } else { "$userPath;$InstallDir" }
    [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
    Write-Host "Added $InstallDir to User PATH."
}

# Optional VS Code Extension setup (never blocks installation if VS Code is missing)
if ($InstallExtension) {
    $vscodeExtRoot = Join-Path $env:USERPROFILE ".vscode\extensions\aero-lang.aero-studio-0.5.1"
    if (Test-Path (Join-Path $env:USERPROFILE ".vscode")) {
        $srcExt = Join-Path $repoRoot "aero-studio"
        Get-ChildItem (Join-Path $env:USERPROFILE ".vscode\extensions") -Directory -Filter "aero-lang.aero-studio-*" -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force
        New-Item -ItemType Directory -Force -Path $vscodeExtRoot | Out-Null
        Copy-Item "$srcExt\*" $vscodeExtRoot -Recurse -Force
        Write-Host "Installed AERO Studio extension to $vscodeExtRoot"
    } else {
        Write-Warning "VS Code not detected; skipping AERO Studio extension installation."
    }
}

# Optional .ar and .arc file association (user-scope HKCU)
if ($RegisterFileAssociations) {
    New-Item -Path "HKCU:\Software\Classes\.ar" -Force | Out-Null
    Set-ItemProperty -Path "HKCU:\Software\Classes\.ar" -Name "(default)" -Value "AERO.SourceFile"
    New-Item -Path "HKCU:\Software\Classes\.arc" -Force | Out-Null
    Set-ItemProperty -Path "HKCU:\Software\Classes\.arc" -Name "(default)" -Value "AERO.BuildConfig"
    Write-Host "Registered .ar and .arc file types in HKCU."
}

Write-Host "AERO installation complete! Open a new terminal and run: aero version"
