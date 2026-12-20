<#
.SYNOPSIS
    Starts Auto File Organizer in watch mode every time you sign in to Windows.

.DESCRIPTION
    Two methods are supported:

      Startup (default)  A shortcut in your Startup folder. No admin rights needed.
      Task               A Task Scheduler task that starts at logon and is restarted
                         automatically if it ever stops.

    Both run the windowless "auto-file-organizer-silent.exe", so no console window
    appears. Output goes to %LOCALAPPDATA%\auto-file-organizer\organizer.log.

.PARAMETER ExePath
    Path to auto-file-organizer-silent.exe. Defaults to the file next to this
    script, then to target\release\ in the project folder.

.PARAMETER Folder
    Folder to watch. Defaults to your Downloads folder.

.PARAMETER Method
    "Startup" (default) or "Task".

.EXAMPLE
    .\install-startup.ps1

.EXAMPLE
    .\install-startup.ps1 -Method Task -Folder "D:\Downloads"
#>
[CmdletBinding()]
param(
    [string]$ExePath,
    [string]$Folder,
    [ValidateSet('Startup', 'Task')]
    [string]$Method = 'Startup'
)

$ErrorActionPreference = 'Stop'
$Name = 'Auto File Organizer'

if (-not $ExePath) {
    $candidates = @(
        (Join-Path $PSScriptRoot 'auto-file-organizer-silent.exe'),
        (Join-Path $PSScriptRoot '..\target\release\auto-file-organizer-silent.exe')
    )
    $ExePath = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $ExePath) {
        throw "auto-file-organizer-silent.exe not found. Build it with 'cargo build --release' or pass -ExePath."
    }
}
$exe = (Resolve-Path $ExePath).Path

$arguments = '--watch'
if ($Folder) {
    $folderPath = (Resolve-Path $Folder).Path.TrimEnd('\')
    $arguments += " `"$folderPath`""
}

if ($Method -eq 'Startup') {
    $startup = [Environment]::GetFolderPath('Startup')
    $lnk = Join-Path $startup "$Name.lnk"
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($lnk)
    $shortcut.TargetPath = $exe
    $shortcut.Arguments = $arguments
    $shortcut.WorkingDirectory = Split-Path $exe
    $shortcut.Description = 'Sorts new downloads into folders automatically'
    $shortcut.Save()
    Write-Host "Created startup shortcut: $lnk"
}
else {
    $user = "$env:USERDOMAIN\$env:USERNAME"
    $action = New-ScheduledTaskAction -Execute $exe -Argument $arguments -WorkingDirectory (Split-Path $exe)
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
    $settings = New-ScheduledTaskSettingsSet `
        -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
        -ExecutionTimeLimit ([TimeSpan]::Zero) `
        -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) `
        -MultipleInstances IgnoreNew
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName $Name -Action $action -Trigger $trigger `
        -Settings $settings -Principal $principal -Force `
        -Description 'Sorts new downloads into folders automatically' | Out-Null
    Write-Host "Registered scheduled task '$Name' (runs at logon)."
}

# Start it right away so you don't have to sign out and back in.
$running = Get-Process -Name 'auto-file-organizer-silent' -ErrorAction SilentlyContinue
if (-not $running) {
    Start-Process -FilePath $exe -ArgumentList $arguments -WorkingDirectory (Split-Path $exe)
    Write-Host 'Started the organizer in the background.'
}
Write-Host "Log file: $env:LOCALAPPDATA\auto-file-organizer\organizer.log"
