# Removes Open Omen Hub. Settings in %APPDATA%\OpenOmenHub are kept.
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    Start-Process powershell -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    return
}
$target = Join-Path $env:ProgramFiles 'OpenOmenHub'
$running = Get-Process OpenOmenHub -ErrorAction SilentlyContinue
if ($running) {
    $running | Stop-Process -Force
    $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
}
# A killed process cannot return the fans to the firmware; do it here.
$ctl = Join-Path $target 'openomenhubctl.exe'
if (Test-Path $ctl) { & $ctl fan auto }
Unregister-ScheduledTask -TaskName OpenOmenHub -Confirm:$false -ErrorAction SilentlyContinue
Remove-Item (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Open Omen Hub.lnk') -ErrorAction SilentlyContinue
Remove-Item 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OpenOmenHub' -Recurse -ErrorAction SilentlyContinue
Set-Location $env:TEMP
Remove-Item $target -Recurse -Force
