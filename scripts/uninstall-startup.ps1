<#
.SYNOPSIS
    Stops Auto File Organizer from starting at sign-in and stops the running copy.
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$Name = 'Auto File Organizer'

$lnk = Join-Path ([Environment]::GetFolderPath('Startup')) "$Name.lnk"
if (Test-Path $lnk) {
    Remove-Item $lnk
    Write-Host "Removed startup shortcut: $lnk"
}

if (Get-ScheduledTask -TaskName $Name -ErrorAction SilentlyContinue) {
    Unregister-ScheduledTask -TaskName $Name -Confirm:$false
    Write-Host "Removed scheduled task '$Name'."
}

$running = Get-Process -Name 'auto-file-organizer-silent' -ErrorAction SilentlyContinue
if ($running) {
    $running | Stop-Process
    Write-Host 'Stopped the running organizer.'
}
Write-Host 'Done. Your config and undo history were left in place.'
