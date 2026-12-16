$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
    throw "LOCALAPPDATA is not set; run uninstall from a normal Windows user session."
}

$installDirectory = Join-Path $env:LOCALAPPDATA "Programs\osno2"
$installedExecutable = Join-Path $installDirectory "osno2.exe"
$normalizedInstallDirectory = [IO.Path]::GetFullPath($installDirectory).TrimEnd([char[]]@([char]92, [char]47))

$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$pathEntries = @()
if (-not [string]::IsNullOrWhiteSpace($userPath)) {
    $pathEntries = @($userPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
}

$filteredPath = @(
    foreach ($entry in $pathEntries) {
        $normalizedEntry = $entry.Trim().Trim('"').TrimEnd([char[]]@([char]92, [char]47))
        if ($normalizedEntry -ine $normalizedInstallDirectory) {
            $entry
        }
    }
) -join ';'

if ($filteredPath -ne $userPath) {
    [Environment]::SetEnvironmentVariable("Path", $filteredPath, "User")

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
}

if (Test-Path -LiteralPath $installedExecutable -PathType Leaf) {
    Remove-Item -LiteralPath $installedExecutable -Force
}
if ((Test-Path -LiteralPath $installDirectory -PathType Container) -and
    -not (Get-ChildItem -LiteralPath $installDirectory -Force | Select-Object -First 1)) {
    Remove-Item -LiteralPath $installDirectory -Force
}

Write-Host "Removed osno2 executable and its user PATH entry."
Write-Host "osno2 configuration, library, and playlist data were left untouched."
