# Makes ffs the default terminal and starts a console program, with ffs running and without. Changes the machine, for CI.
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
$console = 'PackagedCom\ClassIndex\{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}'
if (-not (Test-Path "Registry::HKEY_CLASSES_ROOT\$console")) { '::warning::no Windows Terminal here, nothing was tested'; exit 0 }

$said = & $Exe default-terminal on | Out-String
if ((& $Exe default-terminal | Out-String) -notlike '*is the default*') { throw "ffs said: $said" }
# Programs with administrator rights, like everything in CI, only see classes of the machine.
$class = (Get-ChildItem HKCU:\Software\Classes\CLSID | Where-Object { "$((Get-Item "$($_.PSPath)\LocalServer32" -ErrorAction Ignore).GetValue(''))" -like '*ffs*' }).PSChildName
New-Item -Force "HKLM:\Software\Classes\CLSID\$class\LocalServer32" -Value "`"$Exe`"" | Out-Null

$folder = New-Item -ItemType Directory "$([IO.Path]::GetTempPath())ffs-handoff-$PID"
$env:FFS_CONFIG = "$folder\ffs.toml"; $env:FFS_TRACE = 1; $env:FFS_INSTANCE = 'handoff'
'background = false' | Set-Content $env:FFS_CONFIG
$log = "$folder\log"
$ffs = Start-Process $Exe -RedirectStandardError $log -PassThru
function Wait-For([string]$What, [scriptblock]$Done) {
    foreach ($i in 1..60) { if (& $Done) { return }; Start-Sleep -Milliseconds 500 }
    Get-Content $log
    throw "waited for $What"
}
Wait-For 'a window' { Select-String $log -Pattern 'ffs: prompt' -Quiet }
$guest = Start-Process cmd -ArgumentList '/c', 'mode con > "%TEMP%\ffs-size.txt" & ping -n 4 127.0.0.1' -PassThru
Wait-For 'the program' { Select-String $log -Pattern 'took a program' -Quiet }
$guest.WaitForExit()
Get-Content "$env:TEMP\ffs-size.txt"
& $Exe quit | Out-Null
$ffs.WaitForExit(10000) | Out-Null
if (Select-String $log -Pattern 'panicked' -Quiet) { Get-Content $log; throw 'it crashed' }

$env:FFS_INSTANCE = $null
Start-Process cmd -ArgumentList '/c', 'ping -n 8 127.0.0.1'
Wait-For 'ffs to be started by Windows' { Get-CimInstance Win32_Process -Filter "Name='ffs.exe'" | Where-Object CommandLine -like '*Embedding*' }

& $Exe quit | Out-Null
& $Exe default-terminal off | Out-Null
Remove-Item -Recurse "HKLM:\Software\Classes\CLSID\$class"
if ((& $Exe default-terminal | Out-String) -like '*is the default*') { throw 'it is still the default' }
'programs open in ffs'
