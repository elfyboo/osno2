param(
    [string]$BinaryPath
)

$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
    throw "LOCALAPPDATA is not set; install osno2 from a normal Windows user session."
}

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if ([string]::IsNullOrWhiteSpace($BinaryPath)) {
    $manifestPath = Join-Path $repoRoot "Cargo.toml"
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "Cargo was not found. Install Rust, or pass -BinaryPath to a built osno2.exe."
    }

    Write-Host "Building osno2 in release mode..."
    & cargo build --release --manifest-path $manifestPath
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE."
    }

    $BinaryPath = Join-Path $repoRoot "target\release\osno2.exe"
} else {
    $BinaryPath = (Resolve-Path -LiteralPath $BinaryPath).Path
}

if (-not (Test-Path -LiteralPath $BinaryPath -PathType Leaf)) {
    throw "osno2 executable not found: $BinaryPath"
}

$installDirectory = Join-Path $env:LOCALAPPDATA "Programs\osno2"
$installedExecutable = Join-Path $installDirectory "osno2.exe"
New-Item -ItemType Directory -Path $installDirectory -Force | Out-Null
Copy-Item -LiteralPath $BinaryPath -Destination $installedExecutable -Force

$normalizedInstallDirectory = [IO.Path]::GetFullPath($installDirectory).TrimEnd([char[]]@([char]92, [char]47))
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$pathEntries = @()
if (-not [string]::IsNullOrWhiteSpace($userPath)) {
    $pathEntries = @($userPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
}

$alreadyOnPath = $false
foreach ($entry in $pathEntries) {
    $normalizedEntry = $entry.Trim().Trim('"').TrimEnd([char[]]@([char]92, [char]47))
    if ($normalizedEntry -ieq $normalizedInstallDirectory) {
        $alreadyOnPath = $true
        break
    }
}

if (-not $alreadyOnPath) {
    $newPath = (@($pathEntries) + $installDirectory) -join ';'
    [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
}

if (-not ("Osno2EnvironmentNotifier" -as [type])) {
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Osno2EnvironmentNotifier {
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr SendMessageTimeout(
        IntPtr hWnd, uint msg, IntPtr wParam, string lParam,
        uint flags, uint timeout, out IntPtr result);

    public static void Refresh() {
        IntPtr result;
        SendMessageTimeout(new IntPtr(0xffff), 0x001A, IntPtr.Zero,
            "Environment", 0x0002, 5000, out result);
    }
}
'@
}
[Osno2EnvironmentNotifier]::Refresh()

Write-Host "Installed osno2 at $installedExecutable"
if ($alreadyOnPath) {
    Write-Host "The install directory was already on your user PATH."
} else {
    Write-Host "Added the install directory to your user PATH."
}
Write-Host "Open a new terminal window before running osno2."
