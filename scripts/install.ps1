# Installs Open Omen Hub to Program Files, where only administrators can change it.
# Open Omen Hub starts elevated at logon, so it must not live in a user-writable folder.
$ErrorActionPreference = 'Stop'
trap { Write-Host $_ -ForegroundColor Red; Read-Host 'Press Enter to close'; exit 1 }
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    return
}

# Next to the script in a release archive, or in the build folder of a clone.
$source = @($PSScriptRoot, (Join-Path $PSScriptRoot '..\target\release')) |
    Where-Object { Test-Path (Join-Path $_ 'OpenOmenHub.exe') } | Select-Object -First 1
if (-not $source) { throw 'OpenOmenHub.exe not found. Build it first: cargo build --release' }

$target = Join-Path $env:ProgramFiles 'OpenOmenHub'
$running = Get-Process OpenOmenHub -ErrorAction SilentlyContinue
if ($running) {
    $running | Stop-Process -Force
    $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
}
New-Item -ItemType Directory -Force $target | Out-Null
Write-Host "Copying from $source"
Copy-Item (Join-Path $source 'OpenOmenHub.exe'), (Join-Path $source 'openomenhubctl.exe') $target -Force
Copy-Item (Join-Path $PSScriptRoot 'uninstall.ps1') $target -Force

$link = (New-Object -ComObject WScript.Shell).CreateShortcut(
    (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Open Omen Hub.lnk'))
$link.TargetPath = Join-Path $target 'OpenOmenHub.exe'
$link.WorkingDirectory = $target
$link.Save()

$key = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OpenOmenHub'
New-Item $key -Force | Out-Null
$values = @{
    DisplayName     = 'Open Omen Hub'
    DisplayVersion  = (Get-Item (Join-Path $target 'OpenOmenHub.exe')).VersionInfo.ProductVersion
    DisplayIcon     = Join-Path $target 'OpenOmenHub.exe'
    InstallLocation = $target
    UninstallString = "powershell -NoProfile -ExecutionPolicy Bypass -File `"$target\uninstall.ps1`""
}
foreach ($v in $values.GetEnumerator()) { Set-ItemProperty $key $v.Key $v.Value }

Write-Host "Open Omen Hub installed to $target"

# The signed driver behind most sensors. Open Omen Hub also runs without it, so this
# comes last and may not hold up the installation.
if (-not (Test-Path (Join-Path $env:ProgramFiles 'PawnIO'))) {
    Write-Host 'Installing the PawnIO sensor driver (up to 3 minutes)...'
    $wingetArgs = 'install --id namazso.PawnIO -e --silent --source winget --accept-package-agreements --accept-source-agreements --disable-interactivity'
    $w = Start-Process winget -ArgumentList $wingetArgs -PassThru -NoNewWindow -ErrorAction SilentlyContinue
    if ($w -and -not $w.WaitForExit(180000)) {
        $w | Stop-Process -Force
        Write-Warning 'PawnIO took too long. Install it later from Open Omen Hub: Settings, Sensor driver.'
    } elseif (-not $w -or $w.ExitCode) {
        Write-Warning 'PawnIO was not installed. Install it later from Open Omen Hub: Settings, Sensor driver.'
    }
}

Start-Process (Join-Path $target 'OpenOmenHub.exe')
Write-Host 'Done. This window closes in 5 seconds.'
Start-Sleep 5
