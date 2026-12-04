# ffs shell integration for PowerShell (OSC 133 and 7).

if ($global:FfsShell) { return }
$global:FfsShell = @{ Prompt = $function:prompt; ReadLine = $function:PSConsoleHostReadLine; Ran = $false }

function global:prompt {
    # Must be read first.
    $ok = $?
    $code = $global:LASTEXITCODE
    $ffs = $global:FfsShell
    $marks = ''
    if ($ffs.Ran) {
        $exit = if ($ok) { 0 } elseif ($code) { $code } else { 1 }
        $marks = "$([char]27)]133;D;$exit$([char]7)"
        $ffs.Ran = $false
    }
    $folder = $ExecutionContext.SessionState.Path.CurrentFileSystemLocation.ProviderPath
    $folder = [uri]::EscapeDataString($folder.Replace('\', '/').TrimStart('/')).Replace('%2F', '/').Replace('%3A', ':')
    [Console]::Write("$marks$([char]27)]7;file:///$folder$([char]7)$([char]27)]133;A$([char]7)")

    $global:LASTEXITCODE = $code
    if (-not $ok) { Write-Error 'ffs' -ErrorAction Ignore }
    $text = (& $ffs.Prompt) -join ''
    $global:LASTEXITCODE = $code
    if (-not $text) { $text = 'PS>' }
    $ffs.Lines = $text.Split("`n").Count - 1
    "$text$([char]27)]133;B$([char]7)"
}

# PowerShell does not wait for GUI programs unless their output is piped.
if ($env:FFS_EXE) {
    function global:ffs { & $env:FFS_EXE @args 2>&1 | Out-Host }
}

# aniterm draws its own effects, ffs already does that.
if (Test-Path Function:\Invoke-AnitermRun) {
    function global:Invoke-AnitermRun([string]$Kind, [scriptblock]$Action) { & $Action }
    function global:Invoke-AnitermCursor([string]$Function, $Key, $Arg) { [Microsoft.PowerShell.PSConsoleReadLine]::$Function($Key, $Arg) }
    function global:Test-AnitermParticles { $false }
    function global:Show-AnitermHint { }
}

# Moves the spare shell to another folder.
if ($env:FFS_GO) {
    $global:FfsShell.Go = $env:FFS_GO
    Remove-Item Env:\FFS_GO
    Set-PSReadLineKeyHandler -Chord F20 -BriefDescription FfsGo -ScriptBlock {
        $ffs = $global:FfsShell
        if (-not [IO.File]::Exists($ffs.Go)) { return }
        Set-Location -LiteralPath ([IO.File]::ReadAllText($ffs.Go))
        [IO.File]::Delete($ffs.Go)
        $top = [Math]::Max(0, [Console]::CursorTop - $ffs.Lines)
        [Console]::SetCursorPosition(0, $top)
        [Console]::Write("$([char]27)[J")
        [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt($null, $top)
    }
}

if ($global:FfsShell.ReadLine) {
    function global:PSConsoleHostReadLine {
        $line = & $global:FfsShell.ReadLine
        if ("$line".Trim()) {
            $text = if ($line.Length -lt 8000) { ';cmdline_url=' + [uri]::EscapeDataString($line) }
            [Console]::Write("$([char]27)]133;C$text$([char]7)")
            $global:FfsShell.Ran = $true
        }
        $line
    }
}
