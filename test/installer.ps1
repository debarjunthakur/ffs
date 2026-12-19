# Installs ffs silently, checks that `ffs` works from a new shell, and uninstalls it again. For CI.
param([Parameter(Mandatory)][string]$Setup)
$ErrorActionPreference = 'Stop'
$before = [Environment]::GetEnvironmentVariable('Path', 'User')
Start-Process $Setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait
$folder = "$env:LOCALAPPDATA\Programs\ffs"
$path = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($path -notlike "*$folder*") { throw "not on PATH: $path" }

$env:Path = "$([Environment]::GetEnvironmentVariable('Path', 'Machine'));$path"
if ((Get-Command ffs).Source -ne "$folder\ffs.com") { throw "ffs is $((Get-Command ffs).Source)" }
$env:FFS_CONFIG = "$env:RUNNER_TEMP\installer\ffs.toml"
$said = ffs theme nord
if ($LASTEXITCODE -or $said -notlike '*nord*') { throw "ffs theme said: $said" }
ffs theme nope 2>$null
if ($LASTEXITCODE -ne 1) { throw "wrong exit code: $LASTEXITCODE" }
$env:FFS_CONFIG = $null
$menu = (Get-ItemProperty 'HKCU:\Software\Classes\Directory\shell\ffs\command').'(default)'
if ($menu -ne "`"$folder\ffs.exe`" `"%V\.`"") { throw "the menu entry runs $menu" }
bash test/smoke.sh "$folder/ffs.exe"
if ($LASTEXITCODE) { throw 'the window test failed' }

Start-Process "$folder\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES' -Wait
Start-Sleep 3
if (Test-Path "$folder\ffs.exe") { throw 'ffs.exe is still there' }
if (Test-Path 'HKCU:\Software\Classes\Directory\shell\ffs') { throw 'the menu entry is still there' }
$after = [Environment]::GetEnvironmentVariable('Path', 'User')
if ("$after".TrimEnd(';') -ne "$before".TrimEnd(';')) { throw "PATH was '$before' and is '$after'" }
'installed, ran and uninstalled'
