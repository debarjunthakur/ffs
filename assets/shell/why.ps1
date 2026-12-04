# Times each statement of the profiles, for `ffs why-slow`.
$global:FfsTimes = [Collections.Generic.List[object]]::new()
$FfsTick = 1000 / [Diagnostics.Stopwatch]::Frequency
$FfsFiles = $PROFILE.AllUsersAllHosts, $PROFILE.AllUsersCurrentHost, $PROFILE.CurrentUserAllHosts, $PROFILE.CurrentUserCurrentHost
foreach ($FfsFile in $FfsFiles) {
    if (-not (Test-Path -LiteralPath $FfsFile)) { continue }
    $FfsText = [IO.File]::ReadAllText($FfsFile)
    $FfsAst = [Management.Automation.Language.Parser]::ParseInput($FfsText, $FfsFile, [ref]$null, [ref]$null)
    $FfsParts = @($FfsAst.EndBlock.Statements)
    for ($FfsI = $FfsParts.Count - 1; $FfsI -ge 0; $FfsI--) {
        $FfsText = $FfsText.Insert($FfsParts[$FfsI].Extent.StartOffset, "`$global:FfsTimes.Add(@($FfsI, [Diagnostics.Stopwatch]::GetTimestamp()));")
    }
    $global:FfsTimes.Clear()
    $FfsAst = [Management.Automation.Language.Parser]::ParseInput($FfsText, $FfsFile, [ref]$null, [ref]$null)
    . $FfsAst.GetScriptBlock() | Out-Null
    $global:FfsTimes.Add(@(-1, [Diagnostics.Stopwatch]::GetTimestamp()))
    for ($FfsI = 0; $FfsI -lt $global:FfsTimes.Count - 1; $FfsI++) {
        $FfsPart = $FfsParts[$global:FfsTimes[$FfsI][0]]
        $FfsMs = ($global:FfsTimes[$FfsI + 1][1] - $global:FfsTimes[$FfsI][1]) * $FfsTick
        $FfsFirst = $FfsPart.Extent.Text.Split("`n")[0].Trim()
        [Console]::WriteLine([string]::Format([cultureinfo]::InvariantCulture, "ffs-time`t{0}`t{1}`t{2:0.0}`t{3}", $FfsFile, $FfsPart.Extent.StartLineNumber, $FfsMs, $FfsFirst))
    }
}
$FfsWatch = [Diagnostics.Stopwatch]::StartNew()
prompt | Out-Null
[Console]::WriteLine([string]::Format([cultureinfo]::InvariantCulture, "ffs-time`t`t0`t{0:0.0}`tthe first prompt", $FfsWatch.Elapsed.TotalMilliseconds))
