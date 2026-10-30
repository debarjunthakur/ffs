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
    "$text$([char]27)]133;B$([char]7)"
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
